// SPDX-License-Identifier: AGPL-3.0-or-later
//! Turns printer events into history, alerts, timelapses, failure checks and heater warnings.
use crate::{alerts::{self, Kind}, shop, app::{App, Event, Printer, TEMP_STEP}, model::*, video::{Recorder, pics_path}};
use parking_lot::Mutex;
use rusqlite::{OptionalExtension, params};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, atomic::Ordering}, time::{Duration, Instant}};
use tokio::sync::mpsc;

struct Run {
    file: String,
    row: Option<i64>,
    began: i64,
    lapse: Option<Arc<Mutex<Option<Lapse>>>>,
    risk: f64,
    hits: u32,
    warned: Option<Instant>,
    facts: shop::Facts,
    checked: Instant,
    shot: Instant,
}
struct Lapse { rec: Recorder, tmp: PathBuf }

pub async fn run(app: Arc<App>, mut rx: mpsc::UnboundedReceiver<Event>) {
    let runs: Arc<Mutex<HashMap<String, Run>>> = Default::default();
    let mut tick = tokio::time::interval(Duration::from_secs(TEMP_STEP));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tick.tick() => { runs.lock().retain(|id, _| app.printer(id).is_some()); for p in app.list() {
                p.sample_temps();
                heat(&app, &p);
                note(&p, &runs);
                watch(&app, &p, &runs);
                if p.state.lock().status != Status::Offline && p.cam.newest_at().is_none_or(|t| now() - t > 300) { grab(&p) }
            } },
            Some(e) = rx.recv() => match e {
                Event::Status { printer, from, to } => if let Some(p) = app.printer(&printer) { status(&app, &p, from, to, &runs) },
                Event::Layer { printer } => if let Some(p) = app.printer(&printer) { shoot(&p, &runs, Duration::from_secs(1)) },
                Event::Problem { printer, text } => if let Some(p) = app.printer(&printer) {
                    let app = app.clone();
                    tokio::spawn(async move { alerts::send(&app, Kind::Problem, Some(&p), &format!("{}: {text}", p.name())).await });
                },
                Event::HistoryChanged { printer } => if let Some(p) = app.printer(&printer) {
                    let app = app.clone();
                    tokio::spawn(async move { import(&app, &p).await });
                },
            }
        }
    }
}

fn status(app: &Arc<App>, p: &Arc<Printer>, from: Status, to: Status, runs: &Arc<Mutex<HashMap<String, Run>>>) {
    if to == Status::Offline {
        if from.active() {
            let (app, p) = (app.clone(), p.clone());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(120)).await; // a short dropout is not news
                let s = p.state.lock().status;
                if s == Status::Offline && !p.cancel.is_cancelled() {
                    alerts::send(&app, Kind::Offline, None, &format!("{} went offline during a print", p.name())).await;
                }
            });
        }
        return;
    }
    if from == Status::Offline { grab(p) }
    let job = p.state.lock().job.clone();
    if to.active() {
        let mut r = runs.lock();
        let same = r.get(&p.id).is_some_and(|x| x.file == job.file || x.file.is_empty());
        if !same {
            let row = open_row(app, p, &job.file);
            r.insert(p.id.clone(), Run { file: job.file.clone(), row, began: now(), lapse: None, risk: 0.0, hits: 0, warned: None, facts: Default::default(), checked: Instant::now(), shot: Instant::now() - Duration::from_secs(60) });
        }
        drop(r);
        if to == Status::Paused && from == Status::Printing {
            let (app, p) = (app.clone(), p.clone());
            tokio::spawn(async move {
                let why = p.state.lock().message.clone();
                let why = if why.is_empty() { String::new() } else { format!(" ({why})") };
                alerts::send(&app, Kind::Paused, Some(&p), &format!("{} paused at {}%{why}", p.name(), (job.progress * 100.0).round())).await
            });
        }
        return;
    }
    let Some(run) = runs.lock().remove(&p.id) else {
        // It ended while nobody was looking.
        if from == Status::Offline { close_rows(app, p, None, if to == Status::Complete { &job.file } else { "" }) }
        return;
    };
    p.update(|s| s.risk = None);
    let end = match to { Status::Complete => "complete", Status::Error => "error", _ => "cancelled" };
    if let Some(id) = run.row {
        let _ = app.db.0.lock().execute("UPDATE history SET status=?1, ended=?2, print_s=?3, filament_mm=?4, weight_g=?5 WHERE id=?6",
            params![end, now(), if job.elapsed > 0.0 { job.elapsed } else { (now() - run.began) as f64 }, job.filament_mm, job.weight_g.unwrap_or(0.0) * if to == Status::Complete { 1.0 } else { job.progress }, id]);
        app.changed("history");
    }
    if to != Status::Error { crate::power::after_print(app, p) }
    let (app, p) = (app.clone(), p.clone());
    tokio::spawn(async move {
        // The picture first, before anything moves or cools.
        let snap = if to != Status::Complete && p.cam.present() { p.cam.snapshot(Duration::from_secs(5)).await.ok().map(|b| b.to_vec()) } else { None };
        let file = if run.file.is_empty() { job.file.clone() } else { run.file.clone() };
        let took = dur(if job.elapsed > 0.0 { job.elapsed as i64 } else { now() - run.began });
        let (k, t) = match to {
            Status::Complete => (Kind::Finished, format!("{} finished {file} in {took}", p.name())),
            Status::Error => {
                let why = p.state.lock().message.clone();
                (Kind::Failed, format!("{} stopped with an error during {file}. {why}", p.name()))
            }
            _ => (Kind::Failed, format!("{}: {file} was cancelled after {took}", p.name())),
        };
        alerts::send(&app, k, Some(&p), t.trim()).await;
        if let Some(l) = run.lapse { finish(&app, &p, l, &file).await }
        shop::settle(&app, &p, run.row, &file, to, run.facts, snap).await;
    });
}
fn dur(s: i64) -> String {
    let (h, m) = (s / 3600, s % 3600 / 60);
    if h > 0 { format!("{h} h {m} min") } else { format!("{} min", m.max(1)) }
}

/// End rows whose print is over, except `keep`. Only the file the printer says it finished counts as done.
fn close_rows(app: &App, p: &Printer, keep: Option<i64>, done: &str) {
    if p.cfg.read().kind == crate::config::Kind::Klipper { return }
    let n = app.db.0.lock().execute("UPDATE history SET ended=?1, status=CASE WHEN ?2!='' AND file=?2 THEN 'complete' ELSE 'interrupted' END WHERE printer=?3 AND ended IS NULL AND id!=?4", params![now(), done, p.id, keep.unwrap_or(-1)]);
    if n.is_ok_and(|n| n > 0) { app.changed("history") }
}
/// Printers without their own history get a row here. One left open by a restart is picked up again.
fn open_row(app: &App, p: &Printer, file: &str) -> Option<i64> {
    if p.cfg.read().kind == crate::config::Kind::Klipper { return None }
    let c = app.db.0.lock();
    if let Some(id) = c.query_row("SELECT id FROM history WHERE printer=?1 AND file=?2 AND ended IS NULL AND started>?3 ORDER BY id DESC", params![p.id, file, now() - 4 * 86400], |r| r.get(0)).optional().ok().flatten() {
        drop(c);
        close_rows(app, p, Some(id), "");
        return Some(id);
    }
    c.execute("INSERT INTO history(printer,ext,file,status,started) VALUES(?1,?2,?3,'printing',?4)", params![p.id, format!("pb-{}", crate::auth::random_token(8)), file, now()]).ok()?;
    let id = c.last_insert_rowid();
    drop(c);
    close_rows(app, p, Some(id), "");
    app.changed("history");
    Some(id)
}
async fn import(app: &Arc<App>, p: &Arc<Printer>) {
    let Some(Ok(l)) = p.driver.history().await else { return };
    let r = (|| -> rusqlite::Result<()> {
        let mut c = app.db.0.lock();
        let t = c.transaction()?;
        for j in &l {
            t.execute("INSERT INTO history(printer,ext,file,status,started,ended,print_s,filament_mm,weight_g,material) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                ON CONFLICT(printer,ext) DO UPDATE SET status=excluded.status, ended=excluded.ended, print_s=excluded.print_s, filament_mm=excluded.filament_mm, weight_g=excluded.weight_g, material=CASE WHEN excluded.material='' THEN material ELSE excluded.material END",
                params![p.id, j.ext, j.file, j.status, j.started, j.ended, j.print_s, j.filament_mm, j.weight_g, j.material])?;
        }
        t.commit()
    })();
    if let Err(e) = r { tracing::warn!("history: {e}") }
    app.changed("history");
}

/// Keep the latest facts of a running print: once it stops, the printer has already reset them.
fn note(p: &Printer, runs: &Mutex<HashMap<String, Run>>) {
    let s = p.state.lock();
    if s.status != Status::Printing { return }
    let mut r = runs.lock();
    let Some(x) = r.get_mut(&p.id) else { return };
    x.facts.progress = s.job.progress;
    if s.job.layer.is_some() { (x.facts.layer, x.facts.layers) = (s.job.layer, s.job.layers) }
    x.facts.temps = s.heaters.iter().filter(|h| h.target > 0.0).map(|h| format!("{} {:.0}/{:.0}°", h.name, h.temp, h.target)).collect::<Vec<_>>().join(", ");
}

/// Something is hot and nothing is printing.
fn heat(app: &Arc<App>, p: &Arc<Printer>) {
    let (hot, st) = {
        let s = p.state.lock();
        (s.heaters.iter().filter(|h| h.target > 0.0).map(|h| format!("{} at {:.0} °C", h.name.to_lowercase(), h.temp)).collect::<Vec<_>>(), s.status)
    };
    let mut since = p.hot_since.lock();
    if hot.is_empty() || st.active() || st == Status::Offline {
        *since = None;
        p.hot_alerted.store(false, Ordering::Relaxed);
        return;
    }
    let (mins, off) = { let c = p.cfg.read(); (c.idle_heat_minutes as i64, c.idle_heat_off) };
    let t = *since.get_or_insert(now());
    if mins == 0 || now() - t < mins * 60 || p.hot_alerted.swap(true, Ordering::Relaxed) { return }
    drop(since);
    let (app, p) = (app.clone(), p.clone());
    tokio::spawn(async move {
        let mut t = format!("{} has been hot for {mins} minutes with no print: {}.", p.name(), hot.join(", "));
        if off {
            let r = p.driver.command(&p, &Cmd::HeatersOff).await;
            app.db.audit("heater watchdog", "", &p.id, "heaters_off", r.is_ok());
            t += if r.is_ok() { " Heaters turned off." } else { " Turning the heaters off failed." };
        }
        alerts::send(&app, Kind::IdleHeat, None, &t).await;
    });
}

fn watch(app: &Arc<App>, p: &Arc<Printer>, runs: &Arc<Mutex<HashMap<String, Run>>>) {
    let (printing, layered) = { let s = p.state.lock(); (s.status == Status::Printing, s.job.layer.is_some()) };
    if !printing || !p.cam.present() { return }
    if !layered { shoot(p, runs, Duration::from_secs(20)) }
    let (on, pause, sens) = { let c = p.cfg.read(); (c.detect, c.detect_pause, c.detect_sensitivity) };
    if !on || !app.worker.on() { return }
    {
        let mut r = runs.lock();
        let Some(x) = r.get_mut(&p.id) else { return };
        if x.checked.elapsed() < Duration::from_secs(10) { return }
        x.checked = Instant::now();
    }
    let (app, p, runs) = (app.clone(), p.clone(), runs.clone());
    tokio::spawn(async move {
        let Ok(j) = p.cam.snapshot(Duration::from_secs(5)).await else { return };
        let score = match app.worker.detect(&app.http, j.to_vec()).await { Ok(s) => s, Err(e) => { tracing::debug!("detect: {e:#}"); return } };
        p.checked_ok.store(now(), Ordering::Relaxed);
        let limit = 0.9 - 0.5 * sens.clamp(0.0, 1.0);
        let (risk, fire) = {
            let mut r = runs.lock();
            let Some(x) = r.get_mut(&p.id) else { return };
            x.risk = x.risk * 0.7 + score * 0.3;
            x.hits = if x.risk > limit { x.hits + 1 } else { 0 };
            let fire = x.hits >= 3 && x.warned.is_none_or(|w| w.elapsed() > Duration::from_secs(900));
            if fire { x.warned = Some(Instant::now()) }
            (x.risk, fire)
        };
        p.update(|s| s.risk = Some(r2(risk)));
        if fire {
            let mut t = format!("{} looks like it may be failing ({}% sure). Check the picture.", p.name(), (risk * 100.0).round());
            if pause {
                let r = p.driver.command(&p, &Cmd::Pause).await;
                app.db.audit("failure detection", "", &p.id, "pause", r.is_ok());
                t += if r.is_ok() { " Print paused." } else { " Pausing failed." };
            }
            alerts::send(&app, Kind::Failed, Some(&p), &t).await;
        }
    });
}

/// Take a picture to keep, at once: with weak Wi-Fi the connection may last only seconds.
fn grab(p: &Arc<Printer>) {
    use std::sync::atomic::Ordering::AcqRel;
    if p.grabbing.swap(true, AcqRel) { return }
    let p = p.clone();
    tokio::spawn(async move {
        for _ in 0..5 {
            if p.cam.present() && p.cam.snapshot(Duration::from_secs(1)).await.is_ok() {
                // It may have dropped off again while the picture was on its way.
                if p.state.lock().status == Status::Offline { let at = p.cam.newest_at(); p.update(|s| s.last_shot = at) }
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        p.grabbing.store(false, std::sync::atomic::Ordering::Release);
    });
}

// ---- timelapse ----
fn shoot(p: &Arc<Printer>, runs: &Arc<Mutex<HashMap<String, Run>>>, gap: Duration) {
    if !p.cfg.read().timelapse || !p.cam.present() { return }
    let Some(app) = p.app() else { return };
    let (cell, row) = {
        let mut r = runs.lock();
        let Some(x) = r.get_mut(&p.id) else { return };
        if x.shot.elapsed() < gap { return }
        x.shot = Instant::now();
        (x.lapse.get_or_insert_with(|| Arc::new(Mutex::new(None))).clone(), x.row)
    };
    let p = p.clone();
    tokio::spawn(async move {
        let Ok(j) = p.cam.snapshot(Duration::from_millis(500)).await else { return };
        let (file, took) = { let s = p.state.lock(); (s.job.file.clone(), s.job.elapsed) };
        let tmp = lapse_path(&app, &p.id, &file);
        // Bambu printers do not say how long they have been printing; the history does.
        let began: Option<i64> = app.db.0.lock().query_row("SELECT started FROM history WHERE id=?1", params![row], |r| r.get(0)).ok();
        let took = began.map(|b| (now() - b) as f64).unwrap_or(0.0).max(took);
        let r = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
            let mut g = cell.lock();
            if g.is_none() { *g = Some(Lapse { rec: if same_print(&tmp, took) { Recorder::resume(&tmp)? } else { Recorder::new(&tmp)? }, tmp }) }
            g.as_mut().unwrap().rec.add(&j)
        }).await;
        if let Ok(Err(e)) = r { tracing::warn!("timelapse: {e:#}") }
    });
}
fn lapse_path(app: &App, printer: &str, file: &str) -> PathBuf {
    use sha2::Digest;
    app.env.data.join("tmp").join(format!("{printer}-{}.h264", format!("{:x}", sha2::Sha256::digest(file.as_bytes())).get(..12).unwrap_or("x")))
}
/// A recording left by a restart belongs to this print if it was last written while this print ran.
fn same_print(tmp: &std::path::Path, took: f64) -> bool {
    let age = |f: &std::path::Path| std::fs::metadata(f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map(|a| a.as_secs_f64());
    took > 60.0 && age(tmp).is_some_and(|a| age(&pics_path(tmp)).unwrap_or(a).min(a) < took)
}
async fn finish(app: &Arc<App>, p: &Arc<Printer>, cell: Arc<Mutex<Option<Lapse>>>, file: &str) {
    tokio::time::sleep(Duration::from_secs(3)).await; // let a last frame land
    let name = format!("{}.mp4", crate::auth::random_token(12));
    let out = app.env.data.join("timelapse").join(&name);
    let r = tokio::task::spawn_blocking(move || -> anyhow::Result<Option<(usize, u64)>> {
        let Some(l) = cell.lock().take() else { return Ok(None) };
        let n = l.rec.frames();
        let r = if n < 10 { Ok(None) } else { l.rec.finish(&l.tmp, &out).map(|s| Some((n, s))) };
        let _ = std::fs::remove_file(&l.tmp);
        let _ = std::fs::remove_file(pics_path(&l.tmp));
        r
    }).await;
    match r {
        Ok(Ok(Some((n, size)))) => {
            let _ = app.db.0.lock().execute("INSERT INTO timelapses(printer,title,path,created,frames,size) VALUES(?1,?2,?3,?4,?5,?6)", params![p.id, file, name, now(), n as i64, size as i64]);
            app.changed("timelapses");
        }
        Ok(Ok(None)) => {}
        e => tracing::warn!("timelapse: {e:?}"),
    }
}

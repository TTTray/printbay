// SPDX-License-Identifier: AGPL-3.0-or-later
//! Print queue. A job starts by itself only when its time has come and the bed was marked clear.
use crate::{app::{App, Printer}, library, model::*};
use anyhow::{Result, anyhow, bail};
use rusqlite::params;
use serde::Serialize;
use std::{sync::{Arc, atomic::Ordering::Relaxed}, time::Duration};

/// Queue for whichever printer is free and fits.
pub const ANY: &str = "*";

#[derive(Clone, Serialize)]
pub struct Item {
    pub id: i64, pub printer: String, pub file_id: i64, pub file: String, pub pos: i64, pub not_before: i64,
    pub copies: i64, pub opts: StartOpts, pub state: String, pub note: String, pub est_s: f64, pub g: f64, pub thumb: bool,
}
pub fn list(app: &App) -> Result<Vec<Item>> {
    let c = app.db.0.lock();
    let mut q = c.prepare("SELECT q.id,q.printer,q.file_id,f.name,q.pos,q.not_before,q.copies,q.opts,q.state,q.note,f.meta FROM queue q JOIN files f ON f.id=q.file_id ORDER BY q.printer,q.pos,q.id")?;
    Ok(q.query_map([], |r| {
        let m: library::Meta = serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default();
        Ok(Item { id: r.get(0)?, printer: r.get(1)?, file_id: r.get(2)?, file: r.get(3)?, pos: r.get(4)?, not_before: r.get(5)?, copies: r.get(6)?,
            opts: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(), state: r.get(8)?, note: r.get(9)?, est_s: m.est_s, g: m.g, thumb: m.thumb })
    })?.flatten().collect())
}
pub fn add(app: &App, printer: &str, file_id: i64, not_before: i64, copies: i64, opts: &StartOpts) -> Result<i64> {
    let f = library::get(app, file_id)?;
    if printer == ANY {
        if !app.list().iter().any(|p| check(p, &f).is_ok() && crate::shop::mismatch(&p.cfg.read().model, p.state.lock().nozzle, &f.meta).is_none()) { bail!("None of your printers fits this file.") }
    } else { check(&*app.printer(printer).ok_or_else(|| anyhow!("Pick a printer."))?, &f)?; }
    if !(1..=99).contains(&copies) { bail!("Copies must be between 1 and 99.") }
    let id = {
        let c = app.db.0.lock();
        c.execute("INSERT INTO queue(printer,file_id,pos,not_before,copies,opts) VALUES(?1,?2,(SELECT COALESCE(MAX(pos),0)+1 FROM queue WHERE printer=?1),?3,?4,?5)",
            params![printer, file_id, not_before.max(0), copies, serde_json::to_string(opts)?])?;
        c.last_insert_rowid()
    };
    app.changed("queue");
    app.queue_wake.notify_one();
    Ok(id)
}
pub fn check(p: &Printer, f: &library::FileRow) -> Result<()> {
    if f.meta.kind != "print" { bail!("{} has to be sliced first.", f.name) }
    if !p.driver.accepts(&f.name) { bail!("{} cannot print this type of file. Slice it for this printer.", p.name()) }
    Ok(())
}

/// Holds a printer while a file is sent to it.
struct Claim(Arc<Printer>);
impl Claim {
    fn take(p: &Arc<Printer>) -> Result<Self> {
        if p.sending.swap(true, Relaxed) { bail!("Another print is already being sent to {}.", p.name()) }
        Ok(Self(p.clone()))
    }
}
impl Drop for Claim { fn drop(&mut self) { self.0.sending.store(false, Relaxed) } }

/// Send and start one file. Claims the printer and its bed first so nothing else can start on it.
pub async fn launch(app: &Arc<App>, p: &Arc<Printer>, f: &library::FileRow, o: &StartOpts) -> Result<()> {
    check(p, f)?;
    crate::folder::steady(app, f)?;
    let _claim = Claim::take(p)?;
    {
        let s = p.state.lock();
        if !s.caps.start { bail!("{} is view only right now.", p.name()) }
        if !s.status.ready() { bail!("{} is not ready to print.", p.name()) }
    }
    p.off_soon.store(false, Relaxed);
    app.set_bed_clear(p, false);
    p.update(|s| s.cooling_off = false);
    crate::shop::plan(app, p, f, o);
    let r = p.driver.send_file(p, &library::path(app, f), &f.name, true, o).await;
    if r.is_ok() {
        let (g, n) = (f.meta.g, f.name.clone());
        p.update(|s| { if s.job.file.is_empty() || n.contains(&s.job.file) { s.job.weight_g = Some(g) } });
    }
    r
}

pub async fn run(app: Arc<App>) {
    let _ = app.db.0.lock().execute("UPDATE queue SET state='failed', note='The dashboard restarted while sending. Check the printer.' WHERE state='sending'", []);
    loop {
        let _ = tokio::time::timeout(Duration::from_secs(15), app.queue_wake.notified()).await;
        let Ok(items) = list(&app) else { continue };
        if items.is_empty() { continue }
        let mut taken: Vec<i64> = vec![];
        for p in app.list() {
            if p.sending.load(Relaxed) { continue }
            {
                let s = p.state.lock();
                if !(s.bed_clear && s.status.ready() && s.caps.start) { continue }
            }
            let mine: Vec<&Item> = items.iter().filter(|i| i.printer == p.id).collect();
            if mine.iter().any(|i| i.state == "sending") { continue }
            // Its own jobs first, then anything meant for whichever printer is free.
            let mut it = mine.into_iter().find(|i| i.state == "waiting" && i.not_before <= now()).cloned();
            if it.is_none() {
                it = items.iter().filter(|i| i.printer == ANY && i.state == "waiting" && i.not_before <= now() && !taken.contains(&i.id)).find_map(|i| {
                    let o = crate::shop::fit(&app, &p, &library::get(&app, i.file_id).ok()?, &i.opts)?;
                    Some(Item { opts: o, ..i.clone() })
                });
            }
            let Some(it) = it else { continue };
            taken.push(it.id);
            let app = app.clone();
            set(&app, it.id, "sending", "");
            app.set_bed_clear(&p, false);
            tokio::spawn(async move {
                let r = match library::get(&app, it.file_id) { Ok(f) => launch(&app, &p, &f, &it.opts).await, Err(e) => Err(e) };
                match r {
                    Ok(()) => {
                        if it.copies > 1 { app.queue_wake.notify_one() }
                        app.db.audit("schedule", "", &p.id, &format!("started {}", it.file), true);
                        let c = app.db.0.lock();
                        let _ = if it.copies > 1 { c.execute("UPDATE queue SET copies=copies-1, state='waiting', note='' WHERE id=?1", [it.id]) } else { c.execute("DELETE FROM queue WHERE id=?1", [it.id]) };
                    }
                    Err(e) => {
                        app.db.audit("schedule", "", &p.id, &format!("start {}: {}", it.file, crate::api::plain(&e)), false);
                        set(&app, it.id, "failed", &crate::api::plain(&e));
                        crate::alerts::send(&app, crate::alerts::Kind::Failed, Some(&p), &format!("{} could not start {}: {}", p.name(), it.file, crate::api::plain(&e))).await;
                    }
                }
                app.changed("queue");
            });
        }
    }
}
fn set(app: &App, id: i64, state: &str, note: &str) {
    let _ = app.db.0.lock().execute("UPDATE queue SET state=?1, note=?2 WHERE id=?3", params![state, note, id]);
    app.changed("queue");
}

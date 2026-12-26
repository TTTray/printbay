// SPDX-License-Identifier: AGPL-3.0-or-later
//! Looks at everything once a minute and says so when something needs a person, and again when it is fine.
use crate::{alerts::{self, Kind}, app::{App, Printer}, config::{self, AlertCfg, BambuRoute}, model::*, queue};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::{Arc, atomic::Ordering::Relaxed}, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level { Ok, Warn, Bad }
#[derive(Clone, Debug, Serialize)]
pub struct Check { pub id: String, pub name: String, pub level: Level, pub text: String }
impl Check {
    /// Small print: worth a line only when it is wrong.
    fn quiet(&self) -> bool { self.level == Level::Ok && (self.id.ends_with(":wifi") || self.id.ends_with(":state")) }
}
/// The list as people see it.
pub fn shown(mut l: Vec<Check>) -> Vec<Check> { l.retain(|c| !c.quiet()); l }

#[derive(Default)]
pub struct State {
    /// Heater -> since when it has been away from its target.
    drift: HashMap<String, i64>,
    db: Option<(i64, bool)>,
    /// Check -> how many rounds in a row it was wrong, and fine.
    runs: HashMap<String, (u32, u32)>,
}
/// Seconds in one round. Tests run faster.
fn tick() -> i64 { if cfg!(debug_assertions) { std::env::var("PB_HEALTH_TICK").ok().and_then(|v| v.parse().ok()).unwrap_or(60) } else { 60 } }
fn mins(n: i64) -> i64 { n * tick() }
fn span(s: i64) -> String { let m = (s / 60).max(1); if m < 60 { format!("{m} min") } else if m < 2880 { format!("{} h {} min", m / 60, m % 60) } else { format!("{} days", m / 1440) } }

pub async fn look(app: &Arc<App>) -> Vec<Check> {
    let mut l = vec![];
    for p in app.list() { if p.cfg.read().enabled { printer(app, &p, &mut l) } }
    let mut add = |id: &str, name: &str, level: Level, text: String| l.push(Check { id: id.into(), name: name.into(), level, text });
    if app.worker.on() {
        let r = tokio::time::timeout(Duration::from_secs(10), app.worker.json(&app.http, reqwest::Method::GET, "/status", None)).await;
        match r {
            Ok(Ok(v)) => {
                if v["detect"] == true { add("helper", "Helper", Level::Ok, "running".into()) } else { add("helper", "Helper", Level::Bad, "it cannot check prints for failures".into()) }
                let needs = app.list().iter().any(|p| { let c = p.cfg.read(); c.enabled && c.kind == config::Kind::Bambu && (c.route == BambuRoute::Cloud || (c.route == BambuRoute::Auto && c.secret.is_empty())) });
                if needs {
                    let b = &v["bambu"];
                    let ok = b["installed"] == true && b["account"].is_string();
                    add("account", "Bambu account", if ok { Level::Ok } else { Level::Bad }, if ok { "signed in".into() } else { "signed out. Sign in again under Settings, Bambu".into() });
                }
            }
            _ => add("helper", "Helper", Level::Bad, "not answering, so failure checks, slicing and the Bambu account are off".into()),
        }
    }
    if let Some((free, all)) = disk(&app.env.data) {
        let gb = free as f64 / 1e9;
        add("disk", "Storage", if gb < 2.0 { Level::Bad } else if gb < 10.0 { Level::Warn } else { Level::Ok }, format!("{gb:.0} GB free of {:.0} GB", all as f64 / 1e9));
    }
    if let Some(mb) = memory() { add("memory", "Memory", if mb > 150 { Level::Warn } else { Level::Ok }, format!("the dashboard uses {mb} MB")) }
    let known = app.health.lock().db;
    let good = match known {
        Some((at, ok)) if now() - at < if ok { 86400 } else { 600 } => ok,
        _ => {
            let ok = app.db.0.lock().query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)).is_ok_and(|s| s == "ok");
            app.health.lock().db = Some((now(), ok));
            ok
        }
    };
    add("db", "Database", if good { Level::Ok } else { Level::Bad }, if good { "no damage found".into() } else { "damaged. Restore it from a backup".into() });
    let tries: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM audit WHERE action='login failed' AND at>?1", [now() - 3600], |r| r.get(0)).unwrap_or(0);
    add("logins", "Sign-ins", if tries >= 5 { Level::Warn } else { Level::Ok }, if tries >= 5 { format!("{tries} failed in the last hour. Someone may be guessing. See Settings, Activity") } else { "nothing unusual".into() });
    if let Ok(q) = queue::list(app) {
        let f: Vec<_> = q.iter().filter(|i| i.state == "failed").map(|i| i.file.clone()).collect();
        if !q.is_empty() { add("queue", "Queue", if f.is_empty() { Level::Ok } else { Level::Warn }, if f.is_empty() { format!("{} waiting", q.len()) } else { format!("could not start {}", f.join(", ")) }) }
    }
    let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
    let bots = app.bots.lock().clone();
    for ch in c.channels.iter().filter(|c| c.on && c.commands) {
        let name = if ch.kind == "telegram" { "Telegram bot" } else { "Discord bot" };
        match bots.get(&ch.id) { Some(e) if !e.is_empty() => add(&format!("bot:{}", ch.id), name, Level::Warn, e.clone()), Some(_) => add(&format!("bot:{}", ch.id), name, Level::Ok, "listening".into()), None => {} }
    }
    l
}

fn printer(app: &App, p: &Printer, l: &mut Vec<Check>) {
    let (s, c, n, t) = (p.state.lock().clone(), p.cfg.read().clone(), p.name(), now());
    let mut add = |id: &str, name: String, level: Level, text: String| l.push(Check { id: format!("{}:{id}", p.id), name, level, text });
    let drops = { let mut d = p.drops.lock(); while d.front().is_some_and(|x| t - x > 3600) { d.pop_front(); } d.len() };
    if s.status == Status::Offline {
        // No time yet means Print Bay has only just started looking.
        let Some(since) = s.offline_since else { return };
        let gone = t - since;
        let was = if s.cut_print { ", and it was printing" } else { "" };
        add("link", n.clone(), if gone < mins(10) && !(s.cut_print && gone >= mins(3)) { Level::Ok } else if s.cut_print { Level::Bad } else { Level::Warn }, format!("offline for {}{was}", span(gone)));
    } else {
        add("link", n.clone(), Level::Ok, "connected".into());
        if s.status == Status::Error { add("state", n.clone(), Level::Bad, format!("stopped: {}", s.message)) } else { add("state", n.clone(), Level::Ok, "no fault reported".into()) }
    }
    add("wifi", format!("{n} connection"), if drops >= 5 { Level::Warn } else { Level::Ok }, if drops >= 5 { format!("dropped {drops} times in the last hour. Its Wi-Fi is weak") } else { "steady".into() });
    let mut h = app.health.lock();
    let printing = p.printing_since.load(Relaxed);
    let warm = s.status == Status::Printing;
    for x in s.heaters.iter().filter(|x| matches!(x.kind, "nozzle" | "bed")) {
        let k = format!("{}:{}", p.id, x.id);
        if !warm || x.target <= 0.0 || (x.temp - x.target).abs() <= 15.0 { h.drift.remove(&k); continue }
        let since = *h.drift.entry(k).or_insert(t);
        if t - since >= mins(10) { add(&format!("heat:{}", x.id), format!("{n} {}", x.name.to_lowercase()), Level::Bad, format!("{:.0}° for {}, and it should be {:.0}°", x.temp, span(t - since), x.target)) }
    }
    drop(h);
    if !warm || printing == 0 { return }
    let detect = c.detect && app.worker.on();
    if p.cam.present() && (detect || c.timelapse) {
        let last = p.cam.newest_at().unwrap_or(0).max(printing);
        let ok = t - last < mins(if detect { 3 } else { 20 });
        add("cam", format!("{n} camera"), if ok { Level::Ok } else { Level::Bad }, if ok { "sending pictures".into() } else { format!("no picture for {}, so nothing is watching this print", span(t - last)) });
        if detect && ok {
            let last = p.checked_ok.load(Relaxed).max(printing);
            let ok = t - last < mins(4);
            add("watch", format!("{n} failure checks"), if ok { Level::Ok } else { Level::Bad }, if ok { "running".into() } else { format!("none worked for {}", span(t - last)) });
        }
    }
}

fn disk(p: &std::path::Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut v = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: a valid C string, and the call fills the structure when it returns 0.
    let v = unsafe { if libc::statvfs(c.as_ptr(), v.as_mut_ptr()) != 0 { return None } v.assume_init() };
    Some((v.f_bavail as u64 * v.f_frsize as u64, v.f_blocks as u64 * v.f_frsize as u64))
}
fn memory() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    s.lines().find_map(|l| l.strip_prefix("RssAnon:"))?.trim().split(' ').next()?.parse::<u64>().ok().map(|k| k / 1024)
}

/// The whole list in words, worst first.
pub fn report(l: &[Check]) -> String {
    let wrong: Vec<_> = l.iter().filter(|c| c.level == Level::Bad).chain(l.iter().filter(|c| c.level == Level::Warn)).collect();
    let mut t = match wrong.len() { 0 => "Everything is fine.".to_owned(), 1 => "1 thing needs attention:".into(), n => format!("{n} things need attention:") };
    for c in &wrong { t += &format!("\nCHECK {}: {}", c.name, c.text) }
    let fine: Vec<_> = l.iter().filter(|c| c.level == Level::Ok && !c.quiet()).map(|c| format!("OK {}: {}", c.name, c.text)).collect();
    if !fine.is_empty() { t += &format!("\n\n{}", fine.join("\n")) }
    t
}
/// What people have already been told about.
fn told(app: &App) -> HashMap<String, String> { app.db.get("health").unwrap_or_default() }
pub fn open(app: &App) -> usize { told(app).len() }

/// Compare with last time. Returns what to say: new trouble, and what is fine again.
fn settle(l: &[Check], runs: &mut HashMap<String, (u32, u32)>, told: &mut HashMap<String, String>) -> (Vec<String>, Vec<String>) {
    let (mut new, mut fine) = (vec![], vec![]);
    runs.retain(|k, _| l.iter().any(|c| c.id == *k));
    // A check that no longer applies, such as one about a print that ended, is dropped without a word.
    told.retain(|k, _| l.iter().any(|c| c.id == *k));
    for c in l {
        let r = runs.entry(c.id.clone()).or_default();
        *r = if c.level == Level::Ok { (0, r.1 + 1) } else { (r.0 + 1, 0) };
        // Two rounds before crying wolf, five before calling it over.
        if r.0 >= 2 && !told.contains_key(&c.id) { told.insert(c.id.clone(), c.text.clone()); new.push(format!("{}: {}", c.name, c.text)) }
        if r.1 >= 5 && told.remove(&c.id).is_some() { fine.push(format!("{}: {}", c.name, c.text)) }
    }
    (new, fine)
}

pub async fn run(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(tick() as u64)).await;
        let l = look(&app).await;
        let mut t = told(&app);
        let was = t.clone();
        // Someone new is listening: tell them about trouble that is already there.
        let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
        let phones: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM push", [], |r| r.get(0)).unwrap_or(0);
        let mut to: Vec<String> = c.channels.iter().filter(|x| x.on).map(|x| x.id.clone()).collect();
        if phones > 0 { to.push(format!("phones {phones}")) }
        let had: Vec<String> = app.db.get("health_to").unwrap_or_default();
        if to != had {
            if to.iter().any(|x| !had.contains(x)) { t.clear() }
            let _ = app.db.set("health_to", &to);
        }
        let (new, fine) = settle(&l, &mut app.health.lock().runs, &mut t);
        if t != was { let _ = app.db.set("health", &t); app.changed("health") }
        if !new.is_empty() { alerts::send(&app, Kind::Health, None, &format!("Needs attention\n{}", new.join("\n"))).await }
        if !fine.is_empty() { alerts::send(&app, Kind::Fine, None, &format!("Fine again\n{}", fine.join("\n"))).await }
        // Once each morning, so that silence means something is wrong with Print Bay itself.
        let day: Option<(String, String)> = app.db.0.lock().query_row("SELECT strftime('%H','now','localtime'), date('now','localtime')", [], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        if let Some((h, d)) = day {
            if ("09".."12").contains(&h.as_str()) && app.db.get::<String>("health_day").as_ref() != Some(&d) {
                let _ = app.db.set("health_day", &d);
                alerts::send(&app, Kind::Daily, None, &format!("Good morning. {}", report(&l))).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(id: &str, level: Level) -> Check { Check { id: id.into(), name: id.to_uppercase(), level, text: "x".into() } }
    #[test]
    fn speaks_once_each_way() {
        let (mut runs, mut told) = (HashMap::new(), HashMap::new());
        let mut go = |l: &[Check]| { let (n, f) = settle(l, &mut runs, &mut told); (n.len(), f.len()) };
        assert_eq!(go(&[c("a", Level::Bad)]), (0, 0), "one bad round may be a blip");
        assert_eq!(go(&[c("a", Level::Bad)]), (1, 0));
        for _ in 0..9 { assert_eq!(go(&[c("a", Level::Warn)]), (0, 0), "said once") }
        for _ in 0..4 { assert_eq!(go(&[c("a", Level::Ok)]), (0, 0)) }
        assert_eq!(go(&[c("a", Level::Ok)]), (0, 1));
        assert_eq!(go(&[c("a", Level::Bad)]), (0, 0));
        assert_eq!(go(&[c("a", Level::Bad)]), (1, 0));
        assert_eq!(go(&[]), (0, 0), "gone, so forgotten quietly");
        assert_eq!(go(&[c("a", Level::Ok)]), (0, 0));
    }
    #[test]
    fn words() {
        assert!(report(&[c("a", Level::Ok)]).starts_with("Everything is fine."));
        let t = report(&[c("a", Level::Ok), c("b", Level::Warn), c("d", Level::Bad)]);
        assert!(t.starts_with("2 things need attention:\nCHECK D: x\nCHECK B: x\n\nOK A"), "{t}");
        assert_eq!((span(30), span(3720), span(259200)), ("1 min".into(), "1 h 2 min".into(), "3 days".into()));
        assert!(disk(std::path::Path::new("/tmp")).is_some_and(|d| d.1 >= d.0 && d.1 > 0) && memory().is_some());
    }
}

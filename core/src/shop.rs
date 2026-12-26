// SPDX-License-Identifier: AGPL-3.0-or-later
//! The workshop side: filament spools, costs, checks before a print, why prints failed, maintenance.
use crate::{alerts::{self, Kind}, app::{App, Printer}, config::Kind as PKind, library::{self, FileRow, Filament}, model::*};
use anyhow::{Result, anyhow, bail};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};

// ---- spools ----
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Spool {
    pub id: i64, pub name: String, pub material: String, pub color: String,
    /// What the full spool cost, and how much filament it held.
    pub price: f64, pub weight_g: f64, pub used_g: f64,
    /// Where it is loaded. Slot is the AMS position counted from 0, or empty.
    pub printer: String, pub slot: String, pub added: i64, pub archived: bool,
}
impl Spool {
    fn left(&self) -> f64 { (self.weight_g - self.used_g).max(0.0) }
    fn price_kg(&self) -> Option<f64> { (self.price > 0.0 && self.weight_g > 0.0).then(|| self.price / self.weight_g * 1000.0) }
}
pub fn spools(app: &App) -> Result<Vec<Spool>> {
    let c = app.db.0.lock();
    let mut q = c.prepare("SELECT id,name,material,color,price,weight_g,used_g,printer,slot,added,archived FROM spools ORDER BY archived, printer='', id DESC")?;
    Ok(q.query_map([], |r| Ok(Spool { id: r.get(0)?, name: r.get(1)?, material: r.get(2)?, color: r.get(3)?, price: r.get(4)?, weight_g: r.get(5)?, used_g: r.get(6)?, printer: r.get(7)?, slot: r.get(8)?, added: r.get(9)?, archived: r.get(10)? }))?.flatten().collect())
}
pub fn save_spool(app: &App, mut s: Spool) -> Result<i64> {
    let cut = |s: &str, n: usize| s.trim().chars().filter(|c| !c.is_control()).take(n).collect::<String>();
    (s.name, s.material) = (cut(&s.name, 60), cut(&s.material, 20).to_uppercase());
    if s.material.is_empty() { bail!("Choose the material.") }
    if !(s.color.is_empty() || s.color.len() == 7 && s.color.starts_with('#') && s.color[1..].chars().all(|c| c.is_ascii_hexdigit())) { bail!("That colour is not valid.") }
    if ![s.price, s.weight_g, s.used_g].iter().all(|v| v.is_finite() && (0.0..=100_000.0).contains(v)) || s.weight_g < 1.0 { bail!("Check the weight and price.") }
    if !s.printer.is_empty() && app.printer(&s.printer).is_none() { bail!("That printer no longer exists.") }
    if s.archived || s.printer.is_empty() { s.printer.clear(); s.slot.clear() }
    let c = app.db.0.lock();
    // One spool per place: loading this one takes the other out.
    if !s.printer.is_empty() { c.execute("UPDATE spools SET printer='', slot='' WHERE printer=?1 AND slot=?2 AND id!=?3", params![s.printer, s.slot, s.id])?; }
    let id = if s.id == 0 {
        c.execute("INSERT INTO spools(name,material,color,price,weight_g,used_g,printer,slot,added,archived) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,0)", params![s.name, s.material, s.color, s.price, s.weight_g, s.used_g, s.printer, s.slot, now()])?;
        c.last_insert_rowid()
    } else {
        if c.execute("UPDATE spools SET name=?1,material=?2,color=?3,price=?4,weight_g=?5,used_g=?6,printer=?7,slot=?8,archived=?9 WHERE id=?10", params![s.name, s.material, s.color, s.price, s.weight_g, s.used_g, s.printer, s.slot, s.archived, s.id])? == 0 { bail!("That spool no longer exists.") }
        s.id
    };
    drop(c);
    app.changed("spools");
    Ok(id)
}

// ---- checks before a print ----
#[derive(Serialize, Debug, PartialEq)]
pub struct Check { pub bad: bool, pub text: String }

/// "PLA Basic" and "PLA+" are PLA; "PETG-CF" is not "PET-CF".
fn stuff(m: &str) -> String { m.trim().to_uppercase().split([' ', '+', '@']).next().unwrap_or("").to_owned() }
fn model_key(m: &str) -> String {
    let m = match m { "N7" => "P2S", "C12" => "P1S", "C11" => "P1P", "BL-P001" => "X1 Carbon", "BL-P002" => "X1", "C13" => "X1E", "N1" => "A1 mini", "N2S" => "A1", "O1D" => "H2D", "O1S" => "H2S", x => x }.to_lowercase();
    let m = ["creality ", "bambu lab ", "bambulab ", "elegoo ", "anycubic ", "prusa "].iter().fold(m, |m, b| m.replace(b, ""));
    m.chars().filter(|c| c.is_alphanumeric()).collect()
}
/// Why this file was not made for this printer.
pub fn mismatch(model: &str, nozzle: Option<f64>, m: &library::Meta) -> Option<String> {
    let (a, b) = (model_key(model), model_key(&m.printer));
    if !a.is_empty() && !b.is_empty() && a != b { return Some(format!("This was sliced for a {}, not a {model}.", if m.printer == "N7" { "P2S" } else { &m.printer })) }
    match nozzle { Some(n) if m.nozzle > 0.0 && (n - m.nozzle).abs() > 0.01 => Some(format!("This was sliced for a {} mm nozzle, and the printer has {n} mm.", m.nozzle)), _ => None }
}
fn needs(f: &FileRow, plate: u32) -> Vec<Filament> { f.meta.plates.iter().find(|p| p.n == plate).map(|p| p.filaments.clone()).unwrap_or_else(|| f.meta.filaments.clone()) }
fn grams(f: &FileRow, plate: u32) -> f64 { f.meta.plates.iter().find(|p| p.n == plate).map(|p| p.g).unwrap_or(f.meta.g) }
/// Which loaded place each filament of the file comes from, with its grams.
fn places(kind: PKind, f: &FileRow, o: &StartOpts) -> Vec<(String, String, f64)> {
    let n = needs(f, o.plate);
    if kind == PKind::Bambu && o.use_ams {
        return n.iter().map(|x| (o.ams_map.get((x.id.max(1) - 1) as usize).filter(|t| **t >= 0).map(|t| t.to_string()).unwrap_or_default(), x.kind.clone(), x.g)).collect();
    }
    match n.as_slice() { [] => vec![(String::new(), String::new(), grams(f, o.plate))], [x] => vec![(String::new(), x.kind.clone(), if x.g > 0.0 { x.g } else { grams(f, o.plate) })], l => l.iter().map(|x| (String::new(), x.kind.clone(), x.g)).collect() }
}
/// Loaded filament: AMS place counted from 0, its name, material and colour. The external spool has no place.
struct Tray { n: Option<i32>, name: String, material: String, color: String }
fn trays(p: &Printer) -> Vec<Tray> {
    p.state.lock().ams.iter().flat_map(|a| {
        let unit = a.id.parse::<i32>().ok();
        a.trays.iter().map(move |t| {
            let i = t.id.parse::<i32>().unwrap_or(0);
            Tray { n: unit.map(|u| u * 4 + i), name: if unit.is_some() { format!("{} slot {}", a.name, i + 1) } else { "the external spool".into() }, material: t.material.clone(), color: t.color.clone() }
        })
    }).collect()
}
/// What the printer itself says is loaded, against what the file wants.
fn wrong_tray(have: &[Tray], need: &[Filament], o: &StartOpts) -> Vec<String> {
    if have.is_empty() { return vec![] }
    need.iter().filter_map(|x| {
        let n = if o.use_ams { Some(o.ams_map.get(x.id.max(1) as usize - 1).copied().filter(|n| *n >= 0)) } else { None };
        match n {
            Some(None) => Some(format!("No slot is picked for {}.", x.kind)),
            Some(Some(n)) => match have.iter().find(|t| t.n == Some(n)) {
                None => Some(format!("The slot picked for {} is not there.", x.kind)),
                Some(t) if t.material.is_empty() => Some(format!("The file is for {}, but {} is empty.", x.kind, t.name)),
                Some(t) if stuff(&t.material) != stuff(&x.kind) => Some(format!("The file is for {}, but {} holds {}.", x.kind, t.name, t.material)),
                _ => None,
            },
            None => have.iter().find(|t| t.n.is_none()).filter(|t| stuff(&t.material) != stuff(&x.kind)).map(|t| format!("The file is for {}, but {} holds {}.", x.kind, t.name, t.material)),
        }
    }).collect()
}
pub fn precheck(app: &App, p: &Printer, f: &FileRow, o: &StartOpts) -> Vec<Check> {
    let mut out = vec![];
    let mut say = |bad: bool, text: String| out.push(Check { bad, text });
    let (model, kind) = { let c = p.cfg.read(); (c.model.clone(), c.kind) };
    let (nozzle, max, empty, clear, ready) = { let s = p.state.lock(); (s.nozzle, s.heaters.iter().find(|h| h.kind == "nozzle").map(|h| h.max), s.filament.iter().any(|x| x.enabled && !x.detected), s.bed_clear, s.status.ready()) };
    if let Some(w) = mismatch(&model, nozzle, &f.meta) { say(true, w) }
    if let Some(m) = max.filter(|m| *m > 0.0 && f.meta.temp > *m) { say(true, format!("It needs a {:.0}° nozzle, and this printer stops at {m:.0}°.", f.meta.temp)) }
    if empty { say(true, "The filament sensor says no filament is loaded.".into()) }
    if kind == PKind::Bambu { for w in wrong_tray(&trays(p), &needs(f, o.plate), o) { say(true, w) } }
    let all = spools(app).unwrap_or_default();
    let mut used: BTreeMap<i64, f64> = BTreeMap::new();
    for (slot, mat, g) in places(kind, f, o) {
        let Some(s) = all.iter().find(|s| s.printer == p.id && s.slot == slot) else { continue };
        if !mat.is_empty() && stuff(&s.material) != stuff(&mat) { say(true, format!("The file is for {mat}, but {} is loaded.", s.material)) }
        let t = used.entry(s.id).or_default();
        *t += g;
        if *t > s.left() { say(true, format!("It needs {:.0} g, and the {} spool has about {:.0} g left.", *t, s.material, s.left())) }
    }
    if ready && !clear { say(false, "Make sure the last print is off the bed.".into()) }
    for c in care(app).unwrap_or_default().iter().filter(|c| c.printer == p.id && c.left_h <= 0.0) { say(false, format!("Maintenance is due: {}.", c.name.to_lowercase())) }
    out
}
/// For the "any free printer" queue: options that fit this printer, or None if it should not take the job.
pub fn fit(app: &App, p: &Printer, f: &FileRow, o: &StartOpts) -> Option<StartOpts> {
    if crate::queue::check(p, f).is_err() { return None }
    let (model, kind) = { let c = p.cfg.read(); (c.model.clone(), c.kind) };
    let mut o = o.clone();
    if kind == PKind::Bambu {
        let have = trays(p);
        if have.iter().any(|t| t.n.is_some()) {
            let n = needs(f, o.plate);
            let mut map = vec![-1; n.iter().map(|x| x.id).max().unwrap_or(0) as usize];
            let ams = n.iter().all(|x| {
                let best = have.iter().filter(|t| t.n.is_some() && !t.material.is_empty() && stuff(&t.material) == stuff(&x.kind)).min_by_key(|t| away(&t.color, &x.color)).and_then(|t| t.n);
                if let (Some(b), true) = (best, x.id > 0) { map[x.id as usize - 1] = b }
                best.is_some()
            });
            // One filament can also come from the external spool.
            let ext = n.len() == 1 && have.iter().any(|t| t.n.is_none() && stuff(&t.material) == stuff(&n[0].kind));
            if !ams && !ext { return None }
            (o.use_ams, o.ams_map) = if ams { (true, map) } else { (false, vec![]) };
        }
    }
    if mismatch(&model, p.state.lock().nozzle, &f.meta).is_some() { return None }
    precheck(app, p, f, &o).iter().all(|c| !c.bad).then_some(o)
}
fn away(a: &str, b: &str) -> i64 {
    let p = |s: &str, i: usize| s.get(i..i + 2).and_then(|x| i64::from_str_radix(x, 16).ok()).unwrap_or(128);
    [1, 3, 5].iter().map(|i| (p(a, *i) - p(b, *i)).pow(2)).sum()
}
/// Remember what a print we start will use, so the right spools go down when it ends.
pub fn plan(app: &App, p: &Printer, f: &FileRow, o: &StartOpts) {
    let l = places(p.cfg.read().kind, f, o).into_iter().map(|(s, _, g)| (s, g)).collect();
    app.jobs.lock().insert(p.id.clone(), (f.name.clone(), l));
}

// ---- when a print ends ----
#[derive(Clone, Default)]
pub struct Facts { pub layer: Option<u32>, pub layers: Option<u32>, pub progress: f64, pub temps: String }

/// Fill in the history row: what it used, and for a failed print, what it looked like.
pub async fn settle(app: &Arc<App>, p: &Arc<Printer>, row: Option<i64>, file: &str, to: Status, x: Facts, snap: Option<Vec<u8>>) {
    let mut id = row;
    // Klipper writes its own history a moment later.
    for _ in 0..12 {
        if id.is_some() { break }
        tokio::time::sleep(Duration::from_secs(1)).await;
        id = app.db.0.lock().query_row("SELECT id FROM history WHERE printer=?1 AND file=?2 AND ended>?3 ORDER BY started DESC LIMIT 1", params![p.id, file, now() - 600], |r| r.get(0)).optional().ok().flatten();
    }
    let Some(id) = id else { return };
    let r: Result<()> = (|| {
        let pic = match snap { Some(b) => { let n = format!("{}.jpg", crate::auth::random_token(12)); std::fs::write(app.env.data.join("snaps").join(&n), b)?; n } None => String::new() };
        let done: bool = app.db.0.lock().query_row("SELECT settled FROM history WHERE id=?1", [id], |r| r.get(0))?;
        if done { return Ok(()) }
        app.db.0.lock().execute("UPDATE history SET settled=1, layer=?1, layers=?2, progress=?3, temps=?4, snap=?5 WHERE id=?6", params![x.layer, x.layers, if to == Status::Complete { 1.0 } else { x.progress }, x.temps, pic, id])?;
        // Printers do not always say what they printed with, but the file does.
        let names = [file.to_owned(), format!("{file}.gcode.3mf"), format!("{file}.3mf"), format!("{file}.gcode")];
        if let Some(m) = library::list(app)?.into_iter().find(|f| names.contains(&f.name)).and_then(|f| f.meta.filaments.first().map(|x| x.kind.clone())) {
            app.db.0.lock().execute("UPDATE history SET material=?1 WHERE id=?2 AND material=''", params![m, id])?;
        }
        let total: f64 = app.db.0.lock().query_row("SELECT weight_g FROM history WHERE id=?1", [id], |r| r.get(0))?;
        let plan = app.jobs.lock().remove(&p.id).filter(|j| j.0 == file || j.0.starts_with(file) || library::clean_name(file).starts_with(j.0.trim_end_matches(".gcode.3mf")));
        let mine: Vec<Spool> = spools(app)?.into_iter().filter(|s| s.printer == p.id).collect();
        let part = if to == Status::Complete { 1.0 } else { x.progress };
        let use_: Vec<(String, f64)> = match plan { Some((_, l)) if l.len() > 1 || l.first().is_some_and(|a| !a.0.is_empty()) => l.into_iter().map(|(s, g)| (s, g * part)).collect(), _ => vec![(match mine.as_slice() { [one] => one.slot.clone(), _ => String::new() }, total)] };
        let (mut spent, mut money) = (0.0, 0.0);
        for (slot, g) in use_ {
            let Some(s) = mine.iter().find(|s| s.slot == slot) else { continue };
            app.db.0.lock().execute("UPDATE spools SET used_g=used_g+?1 WHERE id=?2", params![g, s.id])?;
            if let Some(k) = s.price_kg() { spent += g; money += g * k / 1000.0 }
        }
        if spent > 0.0 { app.db.0.lock().execute("UPDATE history SET price_kg=?1 WHERE id=?2", params![money / spent * 1000.0, id])?; }
        Ok(())
    })();
    if let Err(e) = r { tracing::warn!("print record: {e:#}") }
    app.changed("history");
    app.changed("spools");
    app.changed("care");
    for c in care(app).unwrap_or_default().into_iter().filter(|c| c.printer == p.id && c.left_h <= 0.0 && !c.told) {
        let _ = app.db.0.lock().execute("UPDATE care SET told=1 WHERE id=?1", [c.id]);
        alerts::send(app, Kind::Care, None, &format!("{} is due for maintenance: {}.", p.name(), c.name.to_lowercase())).await;
    }
}
pub const REASONS: [&str; 8] = ["Came loose", "Spaghetti", "Clog or jam", "Layer shift", "Ran out of filament", "Wrong settings", "Stopped on purpose", "Something else"];
pub fn explain(app: &App, id: i64, reason: &str, note: &str) -> Result<()> {
    if !reason.is_empty() && !REASONS.contains(&reason) { bail!("Pick a reason from the list.") }
    let n: String = note.trim().chars().take(500).collect();
    if app.db.0.lock().execute("UPDATE history SET reason=?1, note=?2 WHERE id=?3", params![reason, n, id])? == 0 { bail!("That print is no longer in the history.") }
    app.changed("history");
    Ok(())
}
/// Success by material, and the reasons people gave. Prints stopped on purpose do not count as failures.
pub fn insights(app: &App, printer: &str) -> Result<Value> {
    let c = app.db.0.lock();
    let mut q = c.prepare("SELECT CASE WHEN material='' THEN 'Not recorded' ELSE material END m, COUNT(*), SUM(status='complete') FROM history WHERE (?1='' OR printer=?1) AND status NOT IN('printing') AND reason!='Stopped on purpose' GROUP BY m ORDER BY 2 DESC LIMIT 12")?;
    let m: Vec<Value> = q.query_map([printer], |r| Ok(json!({"name":r.get::<_,String>(0)?,"n":r.get::<_,i64>(1)?,"ok":r.get::<_,i64>(2)?})))?.flatten().collect();
    let mut q = c.prepare("SELECT CASE WHEN reason='' THEN 'No reason given' ELSE reason END x, COUNT(*) FROM history WHERE (?1='' OR printer=?1) AND status NOT IN('printing','complete') GROUP BY x ORDER BY 2 DESC")?;
    let r: Vec<Value> = q.query_map([printer], |r| Ok(json!({"name":r.get::<_,String>(0)?,"n":r.get::<_,i64>(1)?})))?.flatten().collect();
    let mut q = c.prepare("SELECT file, COUNT(*) n, SUM(status='complete') ok FROM history WHERE (?1='' OR printer=?1) AND status!='printing' AND reason!='Stopped on purpose' GROUP BY file HAVING n-ok>=2 ORDER BY n-ok DESC LIMIT 5")?;
    let f: Vec<Value> = q.query_map([printer], |r| Ok(json!({"name":r.get::<_,String>(0)?,"n":r.get::<_,i64>(1)?,"ok":r.get::<_,i64>(2)?})))?.flatten().collect();
    Ok(json!({"materials":m,"reasons":r,"files":f}))
}

// ---- costs ----
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Costs { pub currency: String, pub kwh: f64, pub price_kg: f64 }
impl Costs {
    /// None until there is a price to work with.
    pub fn of(&self, g: f64, price_kg: Option<f64>, secs: f64, watts: f64) -> Option<f64> {
        let a = price_kg.unwrap_or(self.price_kg) * g / 1000.0 + self.kwh * watts / 1000.0 * secs / 3600.0;
        (a > 0.0).then(|| r2(a))
    }
}

// ---- maintenance ----
#[derive(Clone, Serialize)]
pub struct Care { pub id: i64, pub printer: String, pub name: String, pub every_h: f64, pub left_h: f64, pub done_at: i64, #[serde(skip)] pub told: bool }
fn hours(c: &rusqlite::Connection, printer: &str) -> f64 { c.query_row("SELECT COALESCE(SUM(print_s),0)/3600.0 FROM history WHERE printer=?1", [printer], |r| r.get(0)).unwrap_or(0.0) }
pub fn care(app: &App) -> Result<Vec<Care>> {
    let c = app.db.0.lock();
    let mut q = c.prepare("SELECT id,printer,name,every_h,done_h,done_at,told FROM care ORDER BY printer,id")?;
    let l: Vec<(Care, f64)> = q.query_map([], |r| Ok((Care { id: r.get(0)?, printer: r.get(1)?, name: r.get(2)?, every_h: r.get(3)?, left_h: 0.0, done_at: r.get(5)?, told: r.get(6)? }, r.get::<_, f64>(4)?)))?.flatten().collect();
    Ok(l.into_iter().map(|(mut x, done)| { x.left_h = r1(x.every_h - (hours(&c, &x.printer) - done)); x }).collect())
}
pub fn care_add(app: &App, printer: &str, name: &str, every_h: f64) -> Result<()> {
    if app.printer(printer).is_none() { bail!("That printer no longer exists.") }
    let name: String = name.trim().chars().take(80).collect();
    if name.is_empty() || !every_h.is_finite() || !(1.0..=10_000.0).contains(&every_h) { bail!("Enter a name and how many print hours.") }
    let c = app.db.0.lock();
    c.execute("INSERT INTO care(printer,name,every_h,done_h,done_at) VALUES(?1,?2,?3,?4,?5)", params![printer, name, every_h, hours(&c, printer), now()])?;
    drop(c);
    app.changed("care");
    Ok(())
}
pub fn care_done(app: &App, id: i64) -> Result<()> {
    let c = app.db.0.lock();
    let p: String = c.query_row("SELECT printer FROM care WHERE id=?1", [id], |r| r.get(0)).map_err(|_| anyhow!("That reminder no longer exists."))?;
    c.execute("UPDATE care SET done_h=?1, done_at=?2, told=0 WHERE id=?3", params![hours(&c, &p), now(), id])?;
    drop(c);
    app.changed("care");
    Ok(())
}

/// Everything waiting for a person, for the first page.
pub fn todo(app: &App) -> Result<Value> {
    let why: Vec<Value> = {
        let c = app.db.0.lock();
        let mut q = c.prepare("SELECT id,printer,file,started,snap!='' FROM history WHERE settled=1 AND status NOT IN('complete','printing') AND reason='' AND started>?1 ORDER BY started DESC LIMIT 3")?;
        q.query_map([now() - 3 * 86400], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"printer":r.get::<_,String>(1)?,"file":r.get::<_,String>(2)?,"at":r.get::<_,i64>(3)?,"snap":r.get::<_,bool>(4)?})))?.flatten().collect()
    };
    let sp = spools(app)?;
    let low: Vec<&Spool> = sp.iter().filter(|s| !s.archived && !s.printer.is_empty() && s.left() < 100.0).collect();
    let due: Vec<Care> = care(app)?.into_iter().filter(|c| c.left_h <= 0.0).collect();
    let a: crate::config::AlertCfg = app.db.get("alerts").unwrap_or_default();
    let push: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM push", [], |r| r.get(0))?;
    Ok(json!({"why":why,"low":low,"care":due,"setup":{"alerts": a.channels.iter().any(|c| c.on) || push > 0, "spools": !sp.is_empty()}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Meta;
    #[test]
    fn made_for_this_printer() {
        let m = |p: &str, n: f64| Meta { printer: p.into(), nozzle: n, ..Default::default() };
        assert_eq!(mismatch("Creality K1", Some(0.4), &m("Creality K1", 0.4)), None);
        assert_eq!(mismatch("K1", None, &m("Creality K1", 0.4)), None);
        assert!(mismatch("K1", None, &m("Creality K1 Max", 0.4)).unwrap().contains("K1 Max"));
        assert!(mismatch("Creality K1", Some(0.4), &m("Creality K1", 0.6)).unwrap().contains("0.6 mm nozzle"));
        assert_eq!(mismatch("P2S", None, &m("N7", 0.4)), None);
        assert_eq!(mismatch("", Some(0.4), &m("Creality K1", 0.4)), None); // unknown model: nothing to compare
    }
    #[test]
    fn slots() {
        let t = |n: Option<i32>, m: &str| Tray { n, name: n.map(|n| format!("slot {n}")).unwrap_or("the external spool".into()), material: m.into(), color: String::new() };
        let have = [t(Some(0), "PLA Basic"), t(Some(1), "ASA"), t(Some(2), ""), t(None, "PETG")];
        let ask = |kind: &str, use_ams: bool, map: Vec<i32>| wrong_tray(&have, &[Filament { id: 1, kind: kind.into(), ..Default::default() }], &StartOpts { use_ams, ams_map: map, ..Default::default() });
        assert!(ask("ASA", true, vec![1]).is_empty() && ask("PETG", false, vec![]).is_empty());
        assert!(ask("ASA", true, vec![0])[0].contains("holds PLA Basic"));
        assert!(ask("ASA", true, vec![2])[0].contains("empty") && ask("ASA", true, vec![-1])[0].contains("No slot") && ask("ASA", true, vec![9])[0].contains("not there"));
        assert!(ask("ASA", false, vec![])[0].contains("external spool holds PETG"));
        assert!(wrong_tray(&[], &[Filament::default()], &StartOpts::default()).is_empty());
    }
    #[test]
    fn materials() {
        assert_eq!(stuff("PLA Basic"), stuff("pla+"));
        assert_ne!(stuff("PETG-CF"), stuff("PET-CF"));
        assert_ne!(stuff("PLA-CF"), stuff("PLA"));
    }
    #[test]
    fn money() {
        let c = Costs { currency: "$".into(), kwh: 0.2, price_kg: 20.0 };
        assert_eq!(c.of(100.0, None, 3600.0 * 10.0, 100.0), Some(2.2)); // 2.00 filament, 0.20 power
        assert_eq!(c.of(100.0, Some(50.0), 0.0, 0.0), Some(5.0));
        assert_eq!(Costs::default().of(100.0, None, 3600.0, 100.0), None);
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Files kept on the server: sliced prints and models waiting to be sliced.
use crate::{app::App, model::*};
use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{io::{Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::Arc};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Filament {
    /// Number of the filament in the sliced project, from 1. AMS mapping is indexed by it.
    #[serde(default)]
    pub id: u32,
    pub kind: String, pub color: String, pub g: f64 }
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Plate { pub n: u32, pub est_s: f64, pub g: f64, pub filaments: Vec<Filament> }
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub kind: String, // print | model
    pub est_s: f64,
    pub g: f64,
    pub mm: f64,
    pub layers: u32,
    pub layer_h: f64,
    /// Nozzle size and first layer temperature it was sliced for.
    pub nozzle: f64,
    pub temp: f64,
    pub printer: String,
    pub profile: String,
    pub filaments: Vec<Filament>,
    pub plates: Vec<Plate>,
    pub thumb: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct FileRow { pub id: i64, pub name: String, #[serde(skip)] pub path: String, pub size: i64, pub added: i64, pub meta: Meta,
    /// Where it is in the owner's folder. Empty for files kept by Print Bay itself.
    pub folder: String, #[serde(skip)] pub mtime: i64 }

pub fn clean_name(n: &str) -> String {
    let n = n.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = n.chars().filter(|c| !c.is_control()).map(|c| if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c }).take(180).collect();
    let s = s.trim().trim_start_matches('.').to_owned();
    if s.is_empty() { "file".into() } else { s }
}
pub fn kind_of(n: &str) -> Option<&'static str> {
    let n = n.to_lowercase();
    if n.ends_with(".gcode") || n.ends_with(".gco") || n.ends_with(".g") { Some("print") }
    else if n.ends_with(".stl") || n.ends_with(".3mf") || n.ends_with(".step") || n.ends_with(".stp") || n.ends_with(".obj") { Some("model") }
    else { None }
}

const ONLY: &str = "Use a G-code, 3MF, STL, STEP or OBJ file.";
/// What a file is, and its picture.
pub fn read(p: &Path, name: &str) -> Result<(Meta, Option<Vec<u8>>)> {
    let kind = kind_of(name).ok_or_else(|| anyhow!("{ONLY}"))?;
    let (mut m, pic) = if name.to_lowercase().ends_with(".3mf") { read_3mf(p)? } else if kind == "print" { read_gcode(p)? } else { (Meta::default(), None) };
    if m.kind.is_empty() { m.kind = kind.into() }
    m.thumb = pic.is_some();
    Ok((m, pic))
}
pub fn picture(p: &Path) -> Result<Option<Vec<u8>>> { Ok(read_3mf(p)?.1) }

/// Move a finished upload into the library.
pub async fn add(app: &Arc<App>, tmp: PathBuf, name: &str) -> Result<FileRow> {
    let name = clean_name(name);
    let r = add_inner(app, &tmp, &name).await;
    if r.is_err() { let _ = tokio::fs::remove_file(&tmp).await; }
    r
}
async fn add_inner(app: &Arc<App>, tmp: &Path, name: &str) -> Result<FileRow> {
    if kind_of(name).is_none() { bail!("{ONLY}") }
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("bin").to_lowercase();
    let stem = crate::auth::random_token(12);
    let path = app.env.data.join("files").join(format!("{stem}.{ext}"));
    let (t, p2, e2) = (tmp.to_owned(), path.clone(), ext.clone());
    let meta = tokio::task::spawn_blocking(move || -> Result<Meta> {
        let (m, thumb) = read(&t, &format!("x.{e2}"))?;
        if let Some(b) = thumb { std::fs::write(p2.with_extension("png"), b)? }
        std::fs::rename(&t, &p2)?;
        Ok(m)
    }).await?.context("That file could not be read")?;
    let size = tokio::fs::metadata(&path).await?.len() as i64;
    let row = {
        let c = app.db.0.lock();
        c.execute("INSERT INTO files(name,path,size,added,meta) VALUES(?1,?2,?3,?4,?5)",
            params![name, path.file_name().and_then(|n| n.to_str()), size, now(), serde_json::to_string(&meta)?])?;
        FileRow { id: c.last_insert_rowid(), name: name.into(), path: path.file_name().and_then(|n| n.to_str()).unwrap_or("").into(), size, added: now(), meta, folder: String::new(), mtime: 0 }
    };
    app.changed("files");
    Ok(row)
}
fn row(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow { id: r.get(0)?, name: r.get(1)?, path: r.get(2)?, size: r.get(3)?, added: r.get(4)?, meta: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(), folder: r.get(6)?, mtime: r.get(7)? })
}
pub fn list(app: &App) -> Result<Vec<FileRow>> {
    let c = app.db.0.lock();
    let mut q = c.prepare("SELECT id,name,path,size,added,meta,folder,mtime FROM files ORDER BY added DESC, id DESC")?;
    Ok(q.query_map([], row)?.flatten().collect())
}
pub fn get(app: &App, id: i64) -> Result<FileRow> {
    app.db.0.lock().query_row("SELECT id,name,path,size,added,meta,folder,mtime FROM files WHERE id=?1", [id], row).map_err(|_| anyhow!("That file no longer exists."))
}
fn own(app: &App, f: &FileRow) -> PathBuf { app.env.data.join("files").join(&f.path) }
pub fn path(app: &App, f: &FileRow) -> PathBuf { match &app.env.folder { Some(r) if !f.folder.is_empty() => r.join(&f.folder), _ => own(app, f) } }
pub fn thumb_path(app: &App, f: &FileRow) -> PathBuf { own(app, f).with_extension("png") }
/// Files in the owner's folder only leave the list.
pub fn remove(app: &App, id: i64) -> Result<()> {
    let f = get(app, id)?;
    let busy: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM queue WHERE file_id=?1 AND state='sending'", [id], |r| r.get(0))?;
    if busy > 0 { bail!("That file is being sent to a printer.") }
    app.db.0.lock().execute("DELETE FROM files WHERE id=?1", [id])?;
    let _ = std::fs::remove_file(thumb_path(app, &f));
    let _ = std::fs::remove_file(own(app, &f));
    app.changed("files");
    app.changed("queue");
    Ok(())
}

fn secs(s: &str) -> f64 {
    s.split_whitespace().map(|p| {
        let n: f64 = p.trim_end_matches(|c: char| c.is_alphabetic()).parse().unwrap_or(0.0);
        n * match p.chars().last() { Some('d') => 86400.0, Some('h') => 3600.0, Some('m') => 60.0, _ => 1.0 }
    }).sum()
}
fn sum(s: &str) -> f64 { s.split([',', ';']).filter_map(|x| x.trim().parse::<f64>().ok()).sum() }

fn scan(text: &str, m: &mut Meta) {
    let (mut types, mut colors, mut grams): (Vec<String>, Vec<String>, Vec<f64>) = Default::default();
    let l = |s: &str| s.split(';').map(|x| x.trim().trim_matches('"').to_owned()).collect::<Vec<_>>();
    for line in text.lines() {
        let Some(c) = line.strip_prefix(';') else { continue };
        let Some((k, v)) = c.split_once(['=', ':']) else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "estimated printing time (normal mode)" => m.est_s = secs(v),
            "model printing time" => if let Some((_, t)) = v.split_once("total estimated time:") { m.est_s = secs(t) },
            "TIME" if m.est_s == 0.0 => m.est_s = v.parse().unwrap_or(0.0),
            "total filament used [g]" => m.g = sum(v),
            "filament used [g]" => { grams = v.split(',').filter_map(|x| x.trim().parse().ok()).collect(); if m.g == 0.0 { m.g = sum(v) } }
            "filament used [mm]" => m.mm = sum(v),
            "total layer number" | "total layers count" | "LAYER_COUNT" => m.layers = v.parse().unwrap_or(m.layers),
            "layer_height" => m.layer_h = v.parse().unwrap_or(0.0),
            "nozzle_diameter" => m.nozzle = v.split([',', ';']).next().and_then(|x| x.trim().parse().ok()).unwrap_or(0.0),
            "nozzle_temperature_initial_layer" | "nozzle_temperature" => m.temp = v.split([',', ';']).filter_map(|x| x.trim().parse::<f64>().ok()).fold(m.temp, f64::max),
            "printer_model" => m.printer = v.trim_matches('"').into(),
            "print_settings_id" => m.profile = v.trim_matches('"').into(),
            "filament_type" => types = l(v),
            "filament_colour" => colors = l(v),
            _ => {}
        }
    }
    if m.filaments.is_empty() {
        m.filaments = types.iter().enumerate().filter(|(i, _)| grams.len() != types.len() || grams.get(*i).is_some_and(|g| *g > 0.0))
            .map(|(i, t)| Filament { id: i as u32 + 1, kind: t.clone(), color: colors.get(i).cloned().unwrap_or_default(), g: grams.get(i).copied().unwrap_or(0.0) }).collect();
    }
}
fn thumb(text: &str) -> Option<Vec<u8>> {
    let mut best: Option<(u32, String)> = None;
    let mut cur: Option<(u32, String)> = None;
    for line in text.lines() {
        let l = line.trim_start_matches(';').trim();
        if let Some(r) = l.strip_prefix("thumbnail begin ") {
            cur = Some((r.split(['x', ' ']).next().and_then(|w| w.parse().ok()).unwrap_or(0), String::new()));
        } else if l.starts_with("thumbnail end") {
            if let Some(c) = cur.take() { if best.as_ref().is_none_or(|b| c.0 > b.0) { best = Some(c) } }
        } else if let Some(c) = cur.as_mut() { c.1 += l }
    }
    STANDARD.decode(best?.1).ok().filter(|b| b.starts_with(b"\x89PNG"))
}
fn read_gcode(p: &Path) -> Result<(Meta, Option<Vec<u8>>)> {
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    let mut b = vec![];
    (&mut f).take(1 << 20).read_to_end(&mut b)?;
    let head = String::from_utf8_lossy(&b).into_owned();
    let mut m = Meta::default();
    scan(&head, &mut m);
    let t = thumb(&head);
    if len > 1 << 20 {
        f.seek(SeekFrom::Start(len.saturating_sub(256 << 10).max(1 << 20)))?;
        b.clear();
        f.read_to_end(&mut b)?;
        m.filaments.clear();
        scan(&String::from_utf8_lossy(&b), &mut m);
    }
    Ok((m, t))
}
fn attr<'a>(tag: &'a str, k: &str) -> Option<&'a str> {
    let i = tag.find(&format!(" {k}=\""))? + k.len() + 3;
    tag[i..].split('"').next()
}
fn read_3mf(p: &Path) -> Result<(Meta, Option<Vec<u8>>)> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(p)?).context("Not a valid 3MF file")?;
    let mut m = Meta::default();
    let mut plates: Vec<u32> = z.file_names().filter_map(|n| n.strip_prefix("Metadata/plate_")?.strip_suffix(".gcode")?.parse().ok()).collect();
    plates.sort();
    m.kind = if plates.is_empty() { "model" } else { "print" }.into();
    let first = plates.first().copied().unwrap_or(1);
    let mut grab = |n: &str, max: u64| -> Option<Vec<u8>> {
        let f = z.by_name(n).ok()?;
        let mut b = vec![];
        f.take(max).read_to_end(&mut b).ok()?;
        Some(b)
    };
    if let Some(x) = grab("Metadata/slice_info.config", 4 << 20) {
        let x = String::from_utf8_lossy(&x).into_owned();
        for part in x.split("<plate>").skip(1) {
            let mut pl = Plate::default();
            for tag in part.split('<') {
                let v = attr(tag, "value").unwrap_or("");
                match attr(tag, "key") {
                    Some("index") => pl.n = v.parse().unwrap_or(0),
                    Some("prediction") => pl.est_s = v.parse().unwrap_or(0.0),
                    Some("weight") => pl.g = v.parse().unwrap_or(0.0),
                    Some("nozzle_diameters") => m.nozzle = v.split(',').next().and_then(|x| x.trim().parse().ok()).unwrap_or(0.0),
                    Some("printer_model_id") if m.printer.is_empty() => m.printer = v.into(),
                    _ => {}
                }
                if tag.starts_with("filament ") {
                    pl.filaments.push(Filament { id: attr(tag, "id").and_then(|v| v.parse().ok()).unwrap_or(0), kind: attr(tag, "type").unwrap_or("").into(), color: attr(tag, "color").unwrap_or("").into(), g: attr(tag, "used_g").and_then(|g| g.parse().ok()).unwrap_or(0.0) });
                }
            }
            if plates.contains(&pl.n) { m.plates.push(pl) }
        }
    }
    if let Some(p) = m.plates.first() { (m.est_s, m.g, m.filaments) = (p.est_s, p.g, p.filaments.clone()) }
    if !plates.is_empty() {
        if let Some(h) = grab(&format!("Metadata/plate_{first}.gcode"), 256 << 10) {
            let mut t = Meta::default();
            scan(&String::from_utf8_lossy(&h), &mut t);
            (m.layers, m.layer_h, m.temp) = (t.layers, t.layer_h, t.temp);
        }
    }
    let t = [format!("Metadata/plate_{first}.png"), "Metadata/thumbnail.png".into(), "Thumbnails/thumbnail.png".into()].iter().find_map(|n| grab(n, 4 << 20)).filter(|b| b.starts_with(b"\x89PNG"));
    Ok((m, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orca_header() {
        let mut m = Meta::default();
        scan("; model printing time: 45m 2s; total estimated time: 1h 2m 3s\n; total layer number: 88\n; filament used [mm] = 1000.5, 20\n; filament used [g] = 3.0, 0.00\n; filament_type = PLA;PETG\n; filament_colour = #FF0000;#00FF00\n; printer_model = Creality K1\n", &mut m);
        assert_eq!((m.est_s, m.layers, m.mm, m.g), (3723.0, 88, 1020.5, 3.0));
        assert_eq!(m.filaments.len(), 1);
        assert_eq!(m.filaments[0].color, "#FF0000");
        assert_eq!(m.printer, "Creality K1");
    }
    #[test]
    fn names() {
        assert_eq!(clean_name("../../etc/pass:wd.gcode"), "pass_wd.gcode");
        assert_eq!(clean_name("..\\.x"), "x");
        assert_eq!(kind_of("a.GCODE"), Some("print"));
        assert_eq!(kind_of("a.exe"), None);
    }
}

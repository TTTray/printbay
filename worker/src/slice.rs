// SPDX-License-Identifier: AGPL-3.0-or-later
//! Slicing with OrcaSlicer's own command line. Profiles are read from disk per job, never held.
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, io::Read, path::{Path, PathBuf}, time::Duration};

pub struct Slicer { user: PathBuf, system: PathBuf, bin: PathBuf, one: tokio::sync::Semaphore }
const KINDS: [&str; 3] = ["machine", "process", "filament"];
const PLATES: [(&str, &str); 6] = [("Textured PEI Plate", "textured_plate_temp"), ("High Temp Plate", "hot_plate_temp"), ("Engineering Plate", "eng_plate_temp"), ("Cool Plate", "cool_plate_temp"), ("Textured Cool Plate", "textured_cool_plate_temp"), ("Supertack Plate", "supertack_plate_temp")];

struct Entry { path: PathBuf, vendor: String }
struct Book { by: HashMap<(usize, String), Vec<Entry>>, seen: HashMap<PathBuf, Map<String, Value>> }

fn read(p: &Path) -> Result<Map<String, Value>> {
    let v: Value = serde_json::from_slice(&std::fs::read(p)?).with_context(|| format!("{} is not valid", p.display()))?;
    v.as_object().cloned().ok_or_else(|| anyhow!("Not a profile"))
}
fn list(v: &Value) -> Vec<String> { match v { Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(Into::into)).collect(), Value::String(s) if !s.is_empty() => vec![s.clone()], _ => vec![] } }
fn first<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str { match m.get(k) { Some(Value::Array(a)) => a.first().and_then(|x| x.as_str()).unwrap_or(""), Some(Value::String(s)) => s, _ => "" } }

impl Book {
    fn get(&mut self, k: usize, name: &str, near: &str) -> Option<(Map<String, Value>, String)> {
        let l = self.by.get(&(k, name.to_owned()))?;
        // Names repeat across makers: prefer the same maker, then Orca's shared library.
        let e = l.iter().find(|e| e.vendor == near).or_else(|| l.iter().find(|e| e.vendor == "OrcaFilamentLibrary")).or(l.first())?;
        let (p, v) = (e.path.clone(), e.vendor.clone());
        if !self.seen.contains_key(&p) { self.seen.insert(p.clone(), read(&p).ok()?); }
        Some((self.seen[&p].clone(), v))
    }
    /// A profile with everything it inherits filled in, and the names it descends from.
    fn flat(&mut self, k: usize, name: &str, near: &str, depth: u8) -> Result<(Map<String, Value>, Vec<String>)> {
        ensure!(depth < 12, "Profile {name} inherits from itself");
        let (own, vendor) = self.get(k, name, near).ok_or_else(|| anyhow!("Profile \"{name}\" was not found. Upload it on the Slice page."))?;
        let near = if vendor == "user" { near } else { &vendor };
        let (mut out, mut line) = (Map::new(), vec![name.to_owned()]);
        if let Some(p) = own.get("inherits").and_then(|v| v.as_str()).filter(|p| !p.is_empty()) {
            let (b, l) = self.flat(k, p, near, depth + 1)?;
            out = b;
            line.extend(l);
        }
        for i in own.get("include").map(list).unwrap_or_default() { out.extend(self.flat(k, &i, near, depth + 1)?.0) }
        out.extend(own);
        Ok((out, line))
    }
}

impl Slicer {
    pub fn new(data: &Path) -> Self {
        Self { user: data.join("profiles"), system: crate::var("PW_PROFILES", "/app/profiles").into(), bin: crate::var("PW_ORCA", "/opt/orca/bin/orca-slicer").into(), one: tokio::sync::Semaphore::new(1) }
    }
    pub fn version(&self) -> Value { if self.bin.exists() { json!(crate::var("PW_ORCA_VERSION", "OrcaSlicer")) } else { Value::Null } }

    fn book(&self) -> Result<Book> {
        let mut by: HashMap<(usize, String), Vec<Entry>> = HashMap::new();
        for (k, kind) in KINDS.iter().enumerate() {
            for f in std::fs::read_dir(self.user.join(kind)).into_iter().flatten().flatten() {
                if let Some(n) = f.path().file_stem().and_then(|s| s.to_str()) { by.entry((k, unfile(n))).or_default().push(Entry { path: f.path(), vendor: "user".into() }) }
            }
        }
        for f in std::fs::read_dir(&self.system).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "json")) {
            let vendor = f.path().file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned();
            let v = read(&f.path())?;
            for (k, kind) in KINDS.iter().enumerate() {
                for x in v.get(&format!("{kind}_list")).and_then(|v| v.as_array()).into_iter().flatten() {
                    let (Some(n), Some(p)) = (x["name"].as_str(), x["sub_path"].as_str()) else { continue };
                    by.entry((k, n.to_owned())).or_default().push(Entry { path: self.system.join(&vendor).join(p), vendor: vendor.clone() });
                }
            }
        }
        Ok(Book { by, seen: HashMap::new() })
    }

    /// Without a printer: the printers to choose from. With one: what can be used on it.
    pub fn list(&self, machine: Option<&str>) -> Result<Value> {
        let mut b = self.book()?;
        let mut names: Vec<(usize, String, bool, String)> = b.by.iter().map(|((k, n), e)| (*k, n.clone(), e[0].vendor == "user", e[0].vendor.clone())).collect();
        names.sort_by(|a, b| (!a.2, a.1.to_lowercase()).cmp(&(!b.2, b.1.to_lowercase())));
        let Some(m) = machine.filter(|m| !m.is_empty()) else {
            let mut out = vec![];
            for (_, n, user, v) in names.into_iter().filter(|x| x.0 == 0) {
                let Some((own, _)) = b.get(0, &n, &v) else { continue };
                if user || own.get("instantiation").is_some_and(|i| i == "true") { out.push(json!({"name": n, "user": user, "vendor": v})) }
            }
            return Ok(json!({"machines": out, "plates": PLATES.map(|p| p.0)}));
        };
        let (mach, line) = b.flat(0, m, "", 0)?;
        let vendor = b.by.iter().find(|((k, n), _)| *k == 0 && Some(n) == line.iter().find(|l| b.by.get(&(0, l.to_string())).is_some_and(|e| e[0].vendor != "user"))).map(|(_, e)| e[0].vendor.clone()).unwrap_or_default();
        let mut res = [vec![], vec![]];
        for (k, n, user, v) in names.into_iter().filter(|x| x.0 > 0) {
            // Other makers' presets never fit; skip them without reading thousands of files.
            if !user && v != vendor && v != "OrcaFilamentLibrary" { continue }
            let Some((own, _)) = b.get(k, &n, &vendor) else { continue };
            if !user && own.get("instantiation").is_none_or(|i| i != "true") { continue }
            let Ok((f, _)) = b.flat(k, &n, &vendor, 0) else { continue };
            let fits = f.get("compatible_printers").map(list).unwrap_or_default();
            if !fits.is_empty() && !fits.iter().any(|c| line.contains(c)) { continue }
            let mut e = json!({"name": n, "user": user});
            if k == 2 { e["kind"] = json!(first(&f, "filament_type")); e["temp"] = json!(first(&f, "nozzle_temperature")); }
            else { e["layer"] = json!(first(&f, "layer_height")) }
            res[k - 1].push(e);
        }
        let [p, f] = res;
        Ok(json!({"processes": p, "filaments": f, "default_process": mach.get("default_print_profile"), "default_filament": first(&mach, "default_filament_profile")}))
    }

    /// Add profiles from a zip (an exported bundle or a zipped OrcaSlicer user folder) or one JSON file.
    pub fn add(&self, name: &str, b: &[u8]) -> Result<usize> {
        let mut n = 0;
        let mut one = |bytes: &[u8]| -> Result<bool> {
            let Ok(Value::Object(o)) = serde_json::from_slice::<Value>(bytes) else { return Ok(false) };
            let k = match o.get("type").and_then(|t| t.as_str()) {
                Some("machine") => 0, Some("process") => 1, Some("filament") => 2,
                _ if o.contains_key("printer_settings_id") => 0, _ if o.contains_key("print_settings_id") => 1, _ if o.contains_key("filament_settings_id") => 2,
                _ => return Ok(false),
            };
            let Some(nm) = o.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty() && n.len() < 200) else { return Ok(false) };
            let d = self.user.join(KINDS[k]);
            std::fs::create_dir_all(&d)?;
            std::fs::write(d.join(format!("{}.json", file(nm))), bytes)?;
            n += 1;
            Ok(true)
        };
        if b.starts_with(b"PK") {
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(b)).context("That zip file could not be read")?;
            for i in 0..z.len().min(5000) {
                let f = z.by_index(i)?;
                if !f.name().ends_with(".json") || f.size() > 4 << 20 { continue }
                let mut v = vec![];
                f.take(4 << 20).read_to_end(&mut v)?;
                one(&v)?;
            }
        } else if !one(b)? { bail!("{name} is not an OrcaSlicer profile.") }
        ensure!(n > 0, "No profiles found in that file.");
        Ok(n)
    }

    pub async fn run(&self, dir: &Path, meta: &Value) -> Result<(PathBuf, String)> {
        ensure!(self.bin.exists(), "OrcaSlicer is not installed in the helper.");
        let _g = self.one.acquire().await?;
        let set = &meta["set"];
        let name = meta["name"].as_str().unwrap_or("model.stl");
        let ext = name.rsplit('.').next().unwrap_or("stl").to_lowercase();
        ensure!(matches!(ext.as_str(), "stl" | "3mf" | "step" | "stp" | "obj"), "That file cannot be sliced.");
        // Orca names the object after the file, so keep a readable but safe name.
        let stem: String = name[..name.len() - ext.len() - 1].chars().map(|c| if c.is_ascii_alphanumeric() || " -_".contains(c) { c } else { '_' }).take(80).collect();
        let model = dir.join(format!("m_{}.{ext}", stem.trim()));
        std::fs::rename(dir.join("input"), &model)?;
        let bambu = self.prepare(dir, set)?;

        let num = |k: &str, lo: f64, hi: f64| set[k].as_f64().filter(|v| v.is_finite()).map(|v| v.clamp(lo, hi));
        let filaments = (0..set["filaments"].as_array().map(|a| a.len()).unwrap_or(1)).map(|i| dir.join(format!("f{i}.json")).display().to_string()).collect::<Vec<_>>().join(";");
        let mut a: Vec<String> = vec!["--load-settings".into(), format!("{};{}", dir.join("m.json").display(), dir.join("p.json").display()), "--load-filaments".into(), filaments,
            "--allow-newer-file".into(), "--outputdir".into(), dir.join("out").display().to_string(), "--export-3mf".into(), "all.gcode.3mf".into()];
        if ext != "3mf" || set["arrange"] == true { a.extend(["--arrange".into(), "1".into()]) }
        if set["orient"] == true { a.extend(["--orient".into(), "1".into()]) }
        if ext != "3mf" { a.push("--ensure-on-bed".into()) }
        if let Some(s) = num("scale", 1.0, 1000.0).filter(|s| *s != 100.0) { a.extend(["--scale".into(), (s / 100.0).to_string()]) }
        if let Some(c) = num("copies", 1.0, 50.0).filter(|c| *c > 1.0) {
            ensure!(ext != "3mf", "Copies only work for single models. Set the copies inside the 3MF instead.");
            a.extend(["--clone-objects".into(), (c as u32).to_string()]);
        }
        a.extend(["--slice".into(), if bambu { "0".into() } else { (num("plate_no", 1.0, 36.0).unwrap_or(1.0) as u32).to_string() }, model.display().to_string()]);
        std::fs::create_dir_all(dir.join("out"))?;
        let out = tokio::time::timeout(Duration::from_secs(1500), tokio::process::Command::new("nice").args(["-n", "15"]).arg(&self.bin).args(&a)
            .current_dir(dir).env_clear().env("PATH", "/usr/bin:/bin").env("HOME", dir).env("LC_ALL", "C").env("XDG_RUNTIME_DIR", dir).kill_on_drop(true).output()).await.context("Slicing took longer than 25 minutes and was stopped.")??;
        let res: Value = std::fs::read(dir.join("out/result.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if !out.status.success() || res["return_code"].as_i64().unwrap_or(0) != 0 {
            let log = String::from_utf8_lossy(&out.stderr);
            tracing::warn!("slicing failed: {}", log.lines().rev().take(8).collect::<Vec<_>>().join(" | "));
            let why = res["error_string"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).or_else(|| log.lines().rev().find(|l| l.contains("rror")).map(|l| l.chars().take(200).collect()));
            bail!("OrcaSlicer could not slice this: {}", why.unwrap_or_else(|| "no reason given".into()));
        }
        if bambu { return Ok((dir.join("out/all.gcode.3mf"), "gcode.3mf".into())) }
        let g = std::fs::read_dir(dir.join("out"))?.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "gcode")).min().ok_or_else(|| anyhow!("OrcaSlicer produced no G-code."))?;
        Ok((g, "gcode".into()))
    }

    /// Write complete profiles for this job. Returns true for Bambu printers, which want a 3MF.
    fn prepare(&self, dir: &Path, set: &Value) -> Result<bool> {
        let mut b = self.book()?;
        let machine = set["machine"].as_str().unwrap_or("");
        let (mut m, line) = b.flat(0, machine, "", 0)?;
        let near = line.iter().find_map(|l| b.by.get(&(0, l.clone())).map(|e| e[0].vendor.clone()).filter(|v| v != "user")).unwrap_or_default();
        let (mut p, _) = b.flat(1, set["process"].as_str().unwrap_or(""), &near, 0)?;
        let plate = set["plate"].as_str().unwrap_or(PLATES[0].0);
        let (_, key) = PLATES.iter().find(|x| x.0 == plate).ok_or_else(|| anyhow!("Unknown plate type."))?;
        // Without this Orca's command line assumes a Cool Plate, which is 0 °C for many filaments.
        p.insert("curr_bed_type".into(), json!(plate));

        let pick = |k: &str, lo: f64, hi: f64| set[k].as_f64().filter(|v| v.is_finite()).map(|v| v.clamp(lo, hi));
        if let Some(v) = pick("infill", 0.0, 100.0) { p.insert("sparse_infill_density".into(), json!(format!("{v}%"))); }
        if let Some(v) = pick("walls", 0.0, 50.0) { p.insert("wall_loops".into(), json!((v as u32).to_string())); }
        if let Some(v) = pick("layer", 0.04, 1.0) { p.insert("layer_height".into(), json!(v.to_string())); }
        if let Some(v) = set["supports"].as_bool() { p.insert("enable_support".into(), json!(if v { "1" } else { "0" })); }
        if let Some(v) = set["brim"].as_bool() { p.insert("brim_type".into(), json!(if v { "outer_only" } else { "no_brim" })); }

        let fl = set["filaments"].as_array().filter(|a| !a.is_empty()).ok_or_else(|| anyhow!("Pick a filament."))?;
        ensure!(fl.len() <= 16, "Too many filaments.");
        for (i, f) in fl.iter().enumerate() {
            let n = f.as_str().unwrap_or("");
            let (mut f, _) = b.flat(2, n, &near, 0)?;
            for k in [key.to_string(), format!("{key}_initial_layer")] {
                let t: f64 = first(&f, &k).parse().unwrap_or(0.0);
                ensure!(t > 0.0, "{n} has no temperature set for the {plate}, so the bed would stay cold. Pick another plate.");
            }
            finish(&mut f, "filament", machine);
            std::fs::write(dir.join(format!("f{i}.json")), serde_json::to_vec(&f)?)?;
        }
        finish(&mut m, "machine", machine);
        finish(&mut p, "process", machine);
        let bambu = first(&m, "printer_model").starts_with("Bambu Lab");
        std::fs::write(dir.join("m.json"), serde_json::to_vec(&m)?)?;
        std::fs::write(dir.join("p.json"), serde_json::to_vec(&p)?)?;
        Ok(bambu)
    }
}
fn finish(o: &mut Map<String, Value>, kind: &str, machine: &str) {
    for k in ["inherits", "include", "compatible_printers_condition", "compatible_prints", "compatible_prints_condition", "base_id"] { o.remove(k); }
    o.insert("type".into(), json!(kind));
    o.insert("from".into(), json!("User"));
    o.insert("instantiation".into(), json!("true"));
    if kind != "machine" { o.insert("compatible_printers".into(), json!([machine])); }
}
// Profile names contain characters a file name cannot hold.
fn file(n: &str) -> String { n.replace('%', "%25").replace('/', "%2F").replace('\\', "%5C").chars().filter(|c| !c.is_control()).collect::<String>().trim_start_matches('.').to_owned() }
fn unfile(n: &str) -> String { n.replace("%5C", "\\").replace("%2F", "/").replace("%25", "%") }

#[cfg(test)]
mod tests {
    use super::*;
    fn put(p: PathBuf, v: Value) { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, v.to_string()).unwrap() }
    fn setup(tag: &str) -> (PathBuf, Slicer) {
        let d = std::env::temp_dir().join(format!("pw-{tag}-{}", std::process::id()));
        let sys = d.join("sys");
        put(sys.join("Acme.json"), json!({"machine_list":[{"name":"A","sub_path":"machine/A.json"}],"process_list":[{"name":"base","sub_path":"process/base.json"},{"name":"P","sub_path":"process/P.json"}],"filament_list":[{"name":"PLA","sub_path":"filament/PLA.json"}]}));
        put(sys.join("Acme/machine/A.json"), json!({"name":"A","instantiation":"true","printer_model":"Acme A"}));
        put(sys.join("Acme/process/base.json"), json!({"name":"base","layer_height":"0.2","wall_loops":"2"}));
        put(sys.join("Acme/process/P.json"), json!({"name":"P","inherits":"base","instantiation":"true","wall_loops":"3","compatible_printers":["A"]}));
        put(sys.join("Acme/filament/PLA.json"), json!({"name":"PLA","instantiation":"true","textured_plate_temp":["60"],"textured_plate_temp_initial_layer":["60"],"cool_plate_temp":["0"],"compatible_printers":["A"]}));
        put(d.join("profiles/machine/Mine.json"), json!({"name":"Mine","inherits":"A","printable_height":"300"}));
        let s = Slicer { user: d.join("profiles"), system: sys, bin: "/none".into(), one: tokio::sync::Semaphore::new(1) };
        (d, s)
    }
    #[test]
    fn inheritance_and_fit() {
        let (d, s) = setup("fit");
        let l = s.list(Some("Mine")).unwrap(); // my copy of A still gets A's presets
        assert_eq!(l["processes"][0]["name"], "P");
        assert_eq!(l["filaments"][0]["name"], "PLA");
        assert_eq!(s.list(None).unwrap()["machines"][0], json!({"name":"Mine","user":true,"vendor":"user"}));
        s.prepare(&d, &json!({"machine":"Mine","process":"P","filaments":["PLA"],"infill":20})).unwrap();
        let p = read(&d.join("p.json")).unwrap();
        assert_eq!((p["wall_loops"].as_str(), p["layer_height"].as_str(), p["curr_bed_type"].as_str(), p["sparse_infill_density"].as_str()), (Some("3"), Some("0.2"), Some("Textured PEI Plate"), Some("20%")));
        assert_eq!(p["compatible_printers"], json!(["Mine"]));
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn cold_bed_refused() {
        let (d, s) = setup("cold");
        let e = s.prepare(&d, &json!({"machine":"A","process":"P","filaments":["PLA"],"plate":"Cool Plate"})).unwrap_err().to_string();
        assert!(e.contains("bed would stay cold"), "{e}");
        std::fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn file_names() { let n = "0.20mm 15%/x\\y"; assert_eq!(unfile(&file(n)), n); assert!(!file("../../x").contains('/')); }
}

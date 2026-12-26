// SPDX-License-Identifier: AGPL-3.0-or-later
//! Any printer behind OctoPrint. Polled, because its push channel needs a login session.
use super::*;
use anyhow::{Context, anyhow};
use serde_json::{Value, json};
use std::time::Duration;

pub struct OctoPrint { base: String, key: String, http: reqwest::Client }

impl OctoPrint {
    pub fn new(c: &PrinterCfg) -> Self {
        Self { base: base_url(&c.address, 80), key: c.secret.clone(),
            http: reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default() }
    }
    fn req(&self, m: reqwest::Method, p: &str) -> reqwest::RequestBuilder {
        self.http.request(m, format!("{}{p}", self.base)).header("X-Api-Key", &self.key)
    }
    async fn post(&self, p: &str, b: Value) -> Result<()> {
        let r = self.req(reqwest::Method::POST, p).json(&b).send().await.context("The printer is not reachable")?;
        if r.status().as_u16() == 409 { bail!("The printer is busy or not ready.") }
        r.error_for_status().context("OctoPrint refused")?;
        Ok(())
    }
    async fn gcode(&self, p: &Printer, g: &str) -> Result<()> {
        let l: Vec<&str> = g.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        l.iter().for_each(|l| p.log("in", l));
        self.post("/api/printer/command", json!({"commands": l})).await
    }
    async fn poll(&self, p: &Printer) -> Result<()> {
        let r = self.req(reqwest::Method::GET, "/api/printer").send().await?;
        if r.status().as_u16() == 403 { bail!("The API key was refused") }
        if r.status().as_u16() == 409 {
            p.update(|s| { s.status = Status::Offline; s.message = "OctoPrint is running, but no printer is connected to it".into(); });
            return Ok(());
        }
        let v: Value = r.error_for_status()?.json().await?;
        let j: Value = self.req(reqwest::Method::GET, "/api/job").send().await?.error_for_status()?.json().await?;
        p.update(|s| map(&v, &j, s));
        Ok(())
    }
}

fn map(v: &Value, j: &Value, s: &mut PrinterState) {
    let fl = &v["state"]["flags"];
    let on = |k: &str| fl[k] == true;
    let was = s.status;
    s.route = "OctoPrint".into();
    s.status = if on("error") || on("closedOrError") { Status::Error } else if on("paused") || on("pausing") { Status::Paused }
        else if on("cancelling") { Status::Cancelled } else if on("printing") || on("resuming") { Status::Printing }
        else if on("operational") {
            let done = j["progress"]["completion"].as_f64().unwrap_or(0.0) >= 100.0;
            if was.active() { if done { Status::Complete } else { Status::Cancelled } } else if was == Status::Offline && done { Status::Complete } else if matches!(was, Status::Complete | Status::Cancelled) { was } else { Status::Idle }
        } else { Status::Offline };
    s.message = if s.status == Status::Error { v["state"]["text"].as_str().unwrap_or("").into() } else { String::new() };
    let f = |x: &Value| x.as_f64().unwrap_or(0.0);
    s.job = Job {
        file: j["job"]["file"]["name"].as_str().unwrap_or("").into(), progress: r3(f(&j["progress"]["completion"]) / 100.0),
        elapsed: f(&j["progress"]["printTime"]), remaining: j["progress"]["printTimeLeft"].as_f64(), filament_mm: f(&j["job"]["filament"]["tool0"]["length"]).round(), ..Default::default()
    };
    let mut h: Vec<Heater> = v["temperature"].as_object().into_iter().flatten().filter(|(k, x)| x["actual"].is_number() && (k.starts_with("tool") || *k == "bed" || *k == "chamber")).map(|(k, x)| {
        let (name, kind, max) = match k.as_str() { "bed" => ("Bed".into(), "bed", 130.0), "chamber" => ("Chamber".into(), "chamber", 80.0),
            t => (if t == "tool0" { "Nozzle".into() } else { format!("Nozzle {}", t[4..].parse::<u32>().unwrap_or(0) + 1) }, "nozzle", 320.0) };
        Heater { id: k.clone(), name, kind, temp: r1(f(&x["actual"])), target: f(&x["target"]), max, power: None, settable: true }
    }).collect();
    h.sort_by_key(|h| (match h.kind { "nozzle" => 0, "bed" => 1, _ => 2 }, h.id.clone()));
    s.heaters = h;
    if s.fans.is_empty() { s.fans.push(Fan { id: "fan".into(), name: "Part fan".into(), speed: 0.0, settable: true }); }
}

#[async_trait::async_trait]
impl Driver for OctoPrint {
    fn caps(&self) -> Caps {
        Caps { control: true, start: true, motion: true, temps: true, gcode: true, estop: true, speed: true, flow: true, files: true, extrude: true, ..Default::default() }
    }
    fn accepts(&self, n: &str) -> bool { let n = n.to_lowercase(); n.ends_with(".gcode") || n.ends_with(".gco") || n.ends_with(".g") }
    async fn run(&self, _app: Arc<App>, p: Arc<Printer>) {
        if p.cfg.read().camera_url.is_empty() {
            p.cam.set_source(&format!("{}/webcam/?action=stream", self.base));
            p.update(|s| s.camera = true);
        }
        let mut wait = 2;
        loop {
            match self.poll(&p).await {
                Ok(()) => wait = 2,
                Err(e) => { p.offline(&format!("Not reachable: {}", crate::api::plain(&e))); wait = (wait * 2).min(20); }
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }
    async fn command(&self, p: &Printer, c: &Cmd) -> Result<()> {
        let st = p.state.lock().status;
        let still = || -> Result<()> { if st == Status::Printing { bail!("Not while printing. Pause first.") } Ok(()) };
        match c {
            Cmd::Pause => self.post("/api/job", json!({"command":"pause","action":"pause"})).await,
            Cmd::Resume => self.post("/api/job", json!({"command":"pause","action":"resume"})).await,
            Cmd::Cancel => self.post("/api/job", json!({"command":"cancel"})).await,
            Cmd::Estop => self.gcode(p, "M112").await,
            Cmd::Home { axes } => {
                still()?;
                let a: Vec<String> = axes.chars().filter_map(|c| axis(&c.to_string()).ok()).map(|c| c.to_lowercase().to_string()).collect();
                self.post("/api/printer/printhead", json!({"command":"home","axes": if a.is_empty() { vec!["x".into(), "y".into(), "z".into()] } else { a }})).await
            }
            Cmd::Jog { axis: a, mm, feed } => {
                still()?;
                let mut b = json!({"command":"jog"});
                b[axis(a)?.to_lowercase().to_string()] = json!(finite(*mm, -500.0, 500.0)?);
                if let Some(f) = feed { b["speed"] = json!(finite(*f, 1.0, 30000.0)?); }
                self.post("/api/printer/printhead", b).await
            }
            Cmd::Temp { heater, target } => {
                let max = p.state.lock().heaters.iter().find(|h| h.id == *heater).map(|h| h.max).ok_or_else(|| anyhow!("Unknown heater."))?;
                let t = finite(*target, 0.0, max)?;
                match heater.as_str() {
                    "bed" | "chamber" => self.post(&format!("/api/printer/{heater}"), json!({"command":"target","target":t})).await,
                    h => self.post("/api/printer/tool", json!({"command":"target","targets":{h:t}})).await,
                }
            }
            Cmd::HeatersOff => self.gcode(p, "M104 S0\nM140 S0").await,
            Cmd::Fan { speed, .. } => {
                let v = finite(*speed, 0.0, 1.0)?;
                self.gcode(p, &format!("M106 S{}", (v * 255.0).round())).await?;
                p.update(|s| if let Some(f) = s.fans.first_mut() { f.speed = v });
                Ok(())
            }
            Cmd::Speed { factor } => {
                let v = finite(*factor, 0.5, 2.0)?;
                self.post("/api/printer/printhead", json!({"command":"feedrate","factor":(v * 100.0).round()})).await?;
                p.update(|s| s.speed = v);
                Ok(())
            }
            Cmd::Flow { factor } => {
                let v = finite(*factor, 0.75, 1.25)?;
                self.post("/api/printer/tool", json!({"command":"flowrate","factor":(v * 100.0).round()})).await?;
                p.update(|s| s.flow = v);
                Ok(())
            }
            Cmd::Extrude { mm, .. } => { still()?; self.post("/api/printer/tool", json!({"command":"extrude","amount":finite(*mm, -200.0, 200.0)?})).await }
            Cmd::MotorsOff => { still()?; self.gcode(p, "M84").await }
            Cmd::Gcode { script } => { if script.len() > 4000 { bail!("Too long.") } self.gcode(p, script).await }
            Cmd::Start { file } => {
                if !st.ready() { bail!("The printer is not ready.") }
                let mut u = url::Url::parse(&self.base)?;
                u.path_segments_mut().map_err(|_| anyhow!("bad address"))?.extend(["api", "files", "local"]).extend(file.split('/'));
                self.http.post(u).header("X-Api-Key", &self.key).json(&json!({"command":"select","print":true})).send().await?.error_for_status().context("OctoPrint refused")?;
                Ok(())
            }
            _ => bail!("Not available on this printer."),
        }
    }
    async fn send_file(&self, _p: &Printer, path: &Path, name: &str, start: bool, _o: &StartOpts) -> Result<()> {
        let f = tokio::fs::File::open(path).await?;
        let len = f.metadata().await?.len();
        let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f)), len).file_name(name.to_owned());
        let form = reqwest::multipart::Form::new().text("print", start.to_string()).part("file", part);
        self.req(reqwest::Method::POST, "/api/files/local").timeout(Duration::from_secs(1800)).multipart(form).send().await?.error_for_status().context("OctoPrint refused the file")?;
        Ok(())
    }
    async fn files(&self, _root: &str) -> Result<Vec<RemoteFile>> {
        let v: Value = self.req(reqwest::Method::GET, "/api/files?recursive=true").send().await?.error_for_status()?.json().await?;
        fn walk(l: &Value, out: &mut Vec<RemoteFile>) {
            for x in l.as_array().into_iter().flatten() {
                if x["type"] == "folder" { walk(&x["children"], out) }
                else if x["origin"] == "local" { out.push(RemoteFile { path: x["path"].as_str().unwrap_or("").into(), size: x["size"].as_u64().unwrap_or(0), modified: x["date"].as_f64().unwrap_or(0.0) }) }
            }
        }
        let mut o = vec![];
        walk(&v["files"], &mut o);
        Ok(o)
    }
    async fn delete(&self, _root: &str, path: &str) -> Result<()> {
        let mut u = url::Url::parse(&self.base)?;
        u.path_segments_mut().map_err(|_| anyhow!("bad address"))?.extend(["api", "files", "local"]).extend(path.split('/'));
        self.http.delete(u).header("X-Api-Key", &self.key).send().await?.error_for_status().context("OctoPrint did not delete it")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ended_out_of_sight() {
        let (v, j) = (json!({"state":{"flags":{"operational":true}}}), |c: f64| json!({"job":{"file":{"name":"a.gcode"}},"progress":{"completion":c}}));
        let mut s = PrinterState::default();
        map(&v, &j(100.0), &mut s);
        assert_eq!(s.status, Status::Complete);
        s.status = Status::Offline;
        map(&v, &j(40.0), &mut s);
        assert_eq!(s.status, Status::Idle);
    }
}

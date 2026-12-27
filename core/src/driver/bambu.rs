// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bambu Lab printers. Status and commands can each travel two ways: straight to the printer,
//! or through the owner's Bambu account using Bambu's own network plugin in the helper.
use super::*;
use anyhow::{Context, anyhow};
use parking_lot::Mutex;
use rumqttc::{AsyncClient, Event as MqEvent, MqttOptions, Packet, QoS, TlsConfiguration, Transport};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::atomic::{AtomicBool, AtomicU64, Ordering}, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use tokio_rustls::TlsConnector;

/// Set in `fun` when the printer only accepts signed commands, i.e. Developer Mode is off.
const FUN_SIGNED: u64 = 0x2000_0000;
/// Newer printers have commands of their own for homing, moving and the bed.
const FUN_HOME: u64 = 1 << 32;
const FUN_MOVE: u64 = 1 << 38;
/// How long to wait for the printer to say what it made of a command.
const ANSWER: Duration = Duration::from_secs(5);

/// The first number for our commands. Printers refuse signed ones below 2000, and slicers take 20000 to 29999 for
/// their own, so start far above both, and somewhere new each time.
fn first_seq() -> u64 {
    1_000_000 + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) % 800_000_000
}
/// The printer could not check who sent a command, so it did nothing with it.
fn unverified(why: &str) -> bool { why.contains("verify failed") || why.contains("device pub key") }

pub struct Bambu {
    cfg: PrinterCfg,
    raw: Mutex<Value>,
    serial: Mutex<String>,
    local: Mutex<Option<AsyncClient>>,
    cloud: AtomicBool,
    needs_sign: Mutex<Option<bool>>,
    seq: AtomicU64,
    /// Commands the printer has not answered yet, by number.
    asked: Mutex<HashMap<String, oneshot::Sender<std::result::Result<(), String>>>>,
    fun: AtomicU64,
    app: Mutex<Option<Arc<App>>>,
    /// A speed in percent we set ourselves: factor, for which print, and the preset at the time. The printer never reports it.
    pace: Mutex<Option<Pace>>,
}
type Pace = (f64, String, Option<u64>);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Via { Local, Cloud }

impl Bambu {
    pub fn new(c: &PrinterCfg) -> Self {
        Self {
            cfg: c.clone(), raw: Mutex::new(json!({})), serial: Mutex::new(c.serial.clone()), local: Mutex::new(None),
            cloud: AtomicBool::new(false), needs_sign: Mutex::new(None), seq: AtomicU64::new(first_seq()), asked: Default::default(), fun: AtomicU64::new(0), app: Mutex::new(None), pace: Mutex::new(None),
        }
    }
    fn host(&self) -> String {
        let a = self.cfg.address.trim();
        a.split_once("://").map(|x| x.1).unwrap_or(a).trim_end_matches('/').to_owned()
    }
    fn port(&self, name: &str, def: u16) -> u16 {
        // Only the simulator uses other ports.
        std::env::var(format!("PB_BAMBU_{name}_PORT")).ok().and_then(|v| v.parse().ok()).unwrap_or(def)
    }
    fn can_local(&self) -> bool {
        self.cfg.route != BambuRoute::Cloud && !self.host().is_empty() && !self.cfg.secret.is_empty()
    }
    /// How a command should travel right now, or why it cannot.
    fn via(&self) -> Result<Via> {
        let local = self.local.lock().is_some();
        let cloud = self.cloud.load(Ordering::Relaxed);
        let signed = *self.needs_sign.lock();
        match self.cfg.route {
            BambuRoute::Direct if !local => bail!("The printer is not reachable."),
            BambuRoute::Direct if signed == Some(true) => bail!("Developer Mode is off, so the printer ignores direct commands. Turn it on, or switch this printer to Automatic."),
            BambuRoute::Direct => Ok(Via::Local),
            _ if cloud && (self.cfg.route == BambuRoute::Cloud || !local || signed != Some(false)) => Ok(Via::Cloud),
            BambuRoute::Cloud => bail!("Not connected to your Bambu account. Sign in under Settings."),
            _ if local && signed != Some(true) => Ok(Via::Local),
            _ if local => bail!("View only. Sign in to your Bambu account under Settings, or turn on Developer Mode."),
            _ => bail!("The printer is not reachable."),
        }
    }
    /// Send a command and report what the printer made of it, not just that it left.
    async fn send(&self, v: Value) -> Result<()> {
        let Err(why) = self.ask(v.clone(), false).await? else { return Ok(()) };
        // It forgets whom to trust when it restarts. Nothing was carried out, so introduce ourselves again and repeat.
        let why = if unverified(&why) && self.via()? == Via::Cloud {
            match self.ask(v, true).await? { Ok(()) => return Ok(()), Err(w) => w }
        } else { why };
        if unverified(&why) { bail!("The printer refused this: it could not verify that it came from your Bambu account. Nothing happened. Use Bambu Handy or its screen for now.") }
        bail!("The printer refused this: {why}")
    }
    async fn ask(&self, mut v: Value, renew: bool) -> Result<std::result::Result<(), String>> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed).to_string();
        // Only these are answered with a result we can rely on.
        let answer = v.get("print").is_some().then(|| { let (t, r) = oneshot::channel(); self.asked.lock().insert(id.clone(), t); r });
        if let Some(o) = v.as_object_mut().and_then(|o| o.values_mut().next()).and_then(|x| x.as_object_mut()) {
            o.insert("sequence_id".into(), json!(id));
        }
        let sent = self.pass_on(&v, renew).await;
        let r = match (sent, answer) {
            (Ok(()), Some(r)) => Ok(tokio::time::timeout(ANSWER, r).await.ok().and_then(|x| x.ok()).unwrap_or(Ok(()))),
            (s, _) => s.map(Ok),
        };
        self.asked.lock().remove(&id);
        r
    }
    async fn pass_on(&self, v: &Value, renew: bool) -> Result<()> {
        let serial = self.serial.lock().clone();
        match self.via()? {
            Via::Local => {
                let c = self.local.lock().clone().ok_or_else(|| anyhow!("The printer is not reachable."))?;
                c.publish(format!("device/{serial}/request"), QoS::AtLeastOnce, false, v.to_string()).await?;
                Ok(())
            }
            Via::Cloud => {
                let app = self.app.lock().clone().ok_or_else(|| anyhow!("Starting up."))?;
                app.worker.bambu_cmd(&app.http, &serial, v, renew).await
            }
        }
    }
    fn can(&self, what: u64) -> bool { self.fun.load(Ordering::Relaxed) & what != 0 }
    fn set_pace(&self, id: &str, v: Option<Pace>) {
        if let Some(app) = self.app.lock().clone() { let _ = app.db.set(&format!("pace:{id}"), &v); }
        *self.pace.lock() = v;
    }
    /// Our own speed, as long as it still holds: the next print or a preset puts the printer back to its own.
    fn pace(&self, id: &str, raw: &Value) -> Option<f64> {
        let v = self.pace.lock().clone()?;
        let (Some(st), Some(file)) = (raw["gcode_state"].as_str(), raw["subtask_name"].as_str()) else { return Some(v.0) };
        if matches!(st, "IDLE" | "FINISH" | "FAILED") || file != v.1 || raw["spd_lvl"].as_u64() != v.2 { self.set_pace(id, None); return None }
        Some(v.0)
    }
    async fn gcode(&self, p: &Printer, g: &str) -> Result<()> {
        for l in g.lines() {
            p.log("in", l);
        }
        self.send(json!({"print":{"command":"gcode_line","param":format!("{g}\n")}})).await
    }

    fn ingest(&self, p: &Printer, v: &Value) {
        if let Some(f) = v.get("fun").or_else(|| v["print"].get("fun")) {
            let n = f.as_u64().or_else(|| f.as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()));
            if let Some(n) = n {
                *self.needs_sign.lock() = Some(n & FUN_SIGNED != 0);
                self.fun.store(n, Ordering::Relaxed);
            }
        }
        let pr = &v["print"];
        if !pr.is_object() {
            return;
        }
        if let (Some(r), Some(c)) = (pr["result"].as_str(), pr["command"].as_str()) {
            let bad = r.eq_ignore_ascii_case("fail") || r.eq_ignore_ascii_case("failed");
            let why = pr["reason"].as_str().filter(|w| !w.is_empty()).unwrap_or("no reason given");
            if bad { p.log("err", &format!("{c}: {why}")); }
            let id = pr["sequence_id"].as_str().map(str::to_owned).unwrap_or_else(|| pr["sequence_id"].to_string());
            if let Some(t) = self.asked.lock().remove(&id) { let _ = t.send(if bad { Err(why.to_owned()) } else { Ok(()) }); }
        }
        // Replies to commands carry their own fields; only status reports describe the printer.
        if pr["command"].as_str().is_some_and(|c| c != "push_status") {
            return;
        }
        let raw = {
            let mut r = self.raw.lock();
            merge(&mut r, pr);
            r.clone()
        };
        // Until the first full report there is no telling what the printer is doing.
        if !raw["gcode_state"].is_string() { return }
        let via = self.via();
        let local = self.local.lock().is_some();
        let pace = self.pace(&p.id, &raw);
        p.update(|s| {
            map(&raw, s);
            if let Some(f) = pace { (s.speed, s.speed_level) = (f, Some(0)) }
            let on = via.is_ok();
            s.caps = Caps { control: on, start: on, motion: on, temps: on, gcode: on, speed: on, speed_levels: on, extrude: on, ams: true, ..Default::default() };
            s.route = match (via, local) {
                (Ok(Via::Local), _) => "Direct, Developer Mode".into(),
                (Ok(Via::Cloud), true) => "Direct status, commands through your Bambu account".into(),
                (Ok(Via::Cloud), false) => "Through your Bambu account".into(),
                (Err(e), _) => e.to_string().trim_start_matches("View only. ").to_owned(),
            };
        });
    }

    async fn local_session(&self, app: &Arc<App>, p: &Arc<Printer>) -> Result<()> {
        let host = self.host();
        let port = self.port("MQTT", 8883);
        let (print, cn) = tokio::time::timeout(Duration::from_secs(8), peek_cert(&host, port)).await.context("No answer")??;
        // The live settings, not our copy: that one was made before the first contact.
        let known = p.cfg.read().cert.clone();
        if known.is_empty() {
            let mut c = p.cfg.write();
            c.cert = print.clone();
            if c.serial.is_empty() { c.serial = cn.clone(); }
            app.save_printer(&c)?;
        } else if known != print {
            bail!("A different device answered at this address. If you replaced the printer, remove it here and add it again.");
        }
        let serial = {
            let mut s = self.serial.lock();
            if s.is_empty() { *s = cn; }
            s.clone()
        };
        let mut o = MqttOptions::new(format!("pb-{}", crate::auth::random_token(6)), host, port);
        o.set_credentials("bblp", &self.cfg.secret);
        o.set_keep_alive(Duration::from_secs(20));
        o.set_max_packet_size(512 * 1024, 64 * 1024);
        o.set_transport(Transport::Tls(TlsConfiguration::Rustls(pinned(&print))));
        let (c, mut ev) = AsyncClient::new(o, 16);
        let mut heard = std::time::Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tokio::select! {
                e = ev.poll() => match e.map_err(|e| match e {
                    rumqttc::ConnectionError::ConnectionRefused(_) => anyhow!("The access code was refused."),
                    e => anyhow!("{e}"),
                })? {
                    MqEvent::Incoming(Packet::ConnAck(_)) => {
                        c.subscribe(format!("device/{serial}/report"), QoS::AtMostOnce).await?;
                        c.publish(format!("device/{serial}/request"), QoS::AtMostOnce, false,
                            json!({"pushing":{"sequence_id":"0","command":"pushall","version":1,"push_target":1}}).to_string()).await?;
                        *self.local.lock() = Some(c.clone());
                    }
                    MqEvent::Incoming(Packet::Publish(m)) => {
                        heard = std::time::Instant::now();
                        if let Ok(v) = serde_json::from_slice(&m.payload) { self.ingest(p, &v); }
                    }
                    _ => {}
                },
                _ = tick.tick() => if heard.elapsed() > Duration::from_secs(120) { bail!("Stopped reporting") }
            }
        }
    }
    async fn cloud_session(&self, app: &Arc<App>, p: &Arc<Printer>) -> Result<()> {
        let serial = self.serial.lock().clone();
        if serial.is_empty() { bail!("Pick this printer's serial number in its settings.") }
        let mut rx = app.worker.bambu_events(&serial).await?;
        self.cloud.store(true, Ordering::Relaxed);
        loop {
            match tokio::time::timeout(Duration::from_secs(300), rx.recv()).await {
                Ok(Some(v)) => self.ingest(p, &v),
                Ok(None) => bail!("Lost the Bambu account connection"),
                Err(_) => { // Quiet for five minutes: ask once, which also proves the link.
                    app.worker.bambu_cmd(&app.http, &serial, &json!({"pushing":{"sequence_id":"0","command":"pushall","version":1,"push_target":1}}), false).await?;
                }
            }
        }
    }
}

fn unpack(v: &Value) -> Option<(f64, Option<f64>)> {
    let n = v.as_i64()?;
    if n > 500 { Some(((n & 0xffff) as f64, Some((n >> 16) as f64))) } else { Some((n as f64, None)) }
}
fn num(v: &Value) -> Option<f64> { v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())) }

fn map(r: &Value, s: &mut PrinterState) {
    let state = r["gcode_state"].as_str().unwrap_or("");
    s.status = match state {
        "RUNNING" => Status::Printing,
        "PREPARE" | "SLICING" => Status::Printing,
        "PAUSE" => Status::Paused,
        "FINISH" => Status::Complete,
        "FAILED" => if r["print_error"].as_i64().unwrap_or(0) == 0 { Status::Cancelled } else { Status::Error },
        _ => Status::Idle,
    };
    s.message = if state == "PREPARE" { "Preparing".into() } else { stage(r["stg_cur"].as_i64().unwrap_or(-1)).into() };
    let name = r["subtask_name"].as_str().filter(|x| !x.is_empty()).or_else(|| r["gcode_file"].as_str()).unwrap_or("");
    let prog = num(&r["mc_percent"]).unwrap_or(0.0) / 100.0;
    let left = num(&r["mc_remaining_time"]).map(|m| m * 60.0);
    let same = s.job.file == name;
    let elapsed = if same { s.job.elapsed } else { 0.0 };
    s.job = Job {
        file: name.to_owned(),
        progress: if s.status == Status::Complete { 1.0 } else { prog },
        layer: num(&r["layer_num"]).map(|x| x as u32),
        layers: num(&r["total_layer_num"]).filter(|x| *x > 0.0).map(|x| x as u32),
        elapsed: match r["gcode_start_time"].as_str().and_then(|t| t.parse::<i64>().ok()).filter(|t| *t > 0) {
            Some(t) if s.status.active() => (now() - t).max(0) as f64,
            _ => elapsed,
        },
        remaining: left.filter(|_| s.status.active()),
        filament_mm: 0.0,
        weight_g: s.job.weight_g.filter(|_| same),
        thumb: None,
    };

    let d = &r["device"];
    let mut h = vec![];
    let multi = d["extruder"]["info"].as_array().filter(|a| a.len() > 1);
    if let Some(a) = multi {
        for e in a {
            if let Some((t, g)) = unpack(&e["temp"]) {
                let right = e["id"].as_i64() == Some(0);
                h.push(Heater { id: format!("nozzle{}", e["id"].as_i64().unwrap_or(0)), name: if right { "Right nozzle" } else { "Left nozzle" }.into(), kind: "nozzle", temp: t, target: g.unwrap_or(0.0), max: 350.0, power: None, settable: true });
            }
        }
    } else if let Some(t) = num(&r["nozzle_temper"]) {
        h.push(Heater { id: "nozzle".into(), name: "Nozzle".into(), kind: "nozzle", temp: r1(t), target: num(&r["nozzle_target_temper"]).unwrap_or(0.0), max: 300.0, power: None, settable: true });
    }
    if let Some(t) = num(&r["bed_temper"]) {
        h.push(Heater { id: "bed".into(), name: "Bed".into(), kind: "bed", temp: r1(t), target: num(&r["bed_target_temper"]).unwrap_or(0.0), max: 110.0, power: None, settable: true });
    }
    s.heaters = h;
    s.sensors.clear();
    let chamber = unpack(&d["ctc"]["info"]["temp"]).map(|x| x.0).or_else(|| num(&r["chamber_temper"]).filter(|t| *t < 500.0 && *t != 5.0));
    if let Some(t) = chamber {
        s.sensors.push(Sensor { id: "chamber".into(), name: "Chamber".into(), value: r1(t), unit: "°C" });
    }
    if let Some(w) = r["wifi_signal"].as_str().and_then(|w| w.trim_end_matches("dBm").parse().ok()) {
        s.sensors.push(Sensor { id: "wifi".into(), name: "Wi-Fi".into(), value: w, unit: "dBm" });
    }

    let mut fans = vec![];
    if let Some(parts) = d["airduct"]["parts"].as_array() {
        for x in parts {
            let id = (x["id"].as_i64().unwrap_or(0) >> 4) & 0xff;
            let (key, name) = match id { 1 => ("p1", "Part fan"), 2 => ("p2", "Aux fan"), 3 => ("p3", "Chamber fan"), 10 => ("p10", "Second aux fan"), _ => continue };
            fans.push(Fan { id: key.into(), name: name.into(), speed: r2((x["state"].as_i64().unwrap_or(0) & 0xff).clamp(0, 100) as f64 / 100.0), settable: id != 10 });
        }
    }
    if fans.is_empty() {
        for (k, id, name) in [("cooling_fan_speed", "p1", "Part fan"), ("big_fan1_speed", "p2", "Aux fan"), ("big_fan2_speed", "p3", "Chamber fan")] {
            if let Some(v) = num(&r[k]) {
                fans.push(Fan { id: id.into(), name: name.into(), speed: r2(v / 15.0), settable: true });
            }
        }
    }
    s.fans = fans;
    s.lights = r["lights_report"].as_array().into_iter().flatten().filter(|l| l["node"] == "chamber_light")
        .map(|l| Light { id: "chamber_light".into(), name: "Light".into(), value: (l["mode"] != "off") as u8 as f64, dimmable: false }).collect();
    s.speed_level = r["spd_lvl"].as_u64().map(|x| x as u8);
    s.speed = num(&r["spd_mag"]).unwrap_or(100.0) / 100.0;
    if let Some(f) = r["home_flag"].as_i64() {
        s.homed = [(1, 'x'), (2, 'y'), (4, 'z')].iter().filter(|(b, _)| f & b != 0).map(|x| x.1).collect();
    }

    let now_tray = r["ams"]["tray_now"].as_str().unwrap_or("255").to_owned();
    let tray = |unit: i64, t: &Value| Tray {
        id: t["id"].as_str().unwrap_or("0").into(),
        material: t["tray_sub_brands"].as_str().filter(|x| !x.is_empty()).or_else(|| t["tray_type"].as_str()).unwrap_or("").into(),
        color: t["tray_color"].as_str().filter(|c| c.len() >= 6 && c.is_ascii()).map(|c| format!("#{}", &c[..6])).unwrap_or_default(),
        remain: t["remain"].as_i64().filter(|x| *x >= 0),
        active: t["id"].as_str().and_then(|i| i.parse::<i64>().ok()).is_some_and(|i| (unit * 4 + i).to_string() == now_tray),
    };
    s.ams = r["ams"]["ams"].as_array().into_iter().flatten().map(|a| {
        let id = a["id"].as_str().unwrap_or("0");
        let n = id.parse::<i64>().unwrap_or(0);
        Ams {
            id: id.into(), name: format!("AMS {}", if n < 26 { (b'A' + n as u8) as char } else { '+' }),
            humidity: num(&a["humidity_raw"]).filter(|x| *x > 0.0).map(|x| x as i64), temp: num(&a["temp"]).filter(|x| *x > 0.0),
            trays: a["tray"].as_array().into_iter().flatten().map(|t| tray(n, t)).collect(),
        }
    }).collect();
    let ext = r["vir_slot"].as_array().and_then(|a| a.first()).unwrap_or(&r["vt_tray"]);
    if ext["tray_type"].as_str().is_some_and(|x| !x.is_empty()) {
        let mut t = tray(0, ext);
        t.active = now_tray == "254";
        s.ams.push(Ams { id: "ext".into(), name: "External spool".into(), trays: vec![t], ..Default::default() });
    }

    s.problems.clear();
    if let Some(e) = r["print_error"].as_u64().filter(|e| *e != 0) {
        let c = format!("{:04X}_{:04X}", e >> 16 & 0xffff, e & 0xffff);
        s.problems.push(Problem { text: format!("Print error {}", c.replace('_', "-")), url: Some(format!("https://wiki.bambulab.com/en/hms/error-code?e={c}")), code: c });
    }
    for x in r["hms"].as_array().into_iter().flatten() {
        let (a, c) = (x["attr"].as_u64().unwrap_or(0), x["code"].as_u64().unwrap_or(0));
        let code = format!("{:04X}_{:04X}_{:04X}_{:04X}", a >> 16 & 0xffff, a & 0xffff, c >> 16 & 0xffff, c & 0xffff);
        let sev = match c >> 16 { 1 => "Fatal", 2 => "Serious", 3 => "Common", _ => "Notice" };
        s.problems.push(Problem { text: format!("{sev}: HMS {}", code.replace('_', "-")), url: Some(format!("https://wiki.bambulab.com/en/hms/{code}")), code });
    }
}
fn stage(n: i64) -> &'static str {
    match n {
        1 => "Levelling the bed", 2 => "Heating the bed", 3 => "Sweeping XY", 4 => "Changing filament", 5 => "Paused by the file",
        6 => "Filament ran out", 7 => "Heating the nozzle", 8 => "Calibrating flow", 9 => "Scanning the bed", 10 => "Inspecting first layer",
        11 => "Identifying the plate", 13 => "Homing", 14 => "Cleaning the nozzle", 16 => "Paused by you", 17 => "Front cover fell off",
        20 => "Nozzle temperature problem", 21 => "Bed temperature problem", 22 => "Unloading filament", 24 => "Loading filament",
        29 => "Cooling the chamber", _ => "",
    }
}

#[async_trait::async_trait]
impl Driver for Bambu {
    fn caps(&self) -> Caps { Caps { ams: true, ..Default::default() } }
    fn accepts(&self, name: &str) -> bool { name.to_lowercase().ends_with(".3mf") }

    async fn run(&self, app: Arc<App>, p: Arc<Printer>) {
        *self.app.lock() = Some(app.clone());
        *self.pace.lock() = app.db.get(&format!("pace:{}", p.id)).unwrap_or(None);
        let host = self.host();
        if p.cfg.read().camera_url.is_empty() && !host.is_empty() && !self.cfg.secret.is_empty() {
            p.cam.set_rtsps(&host, self.port("RTSP", 322), "bblp", &self.cfg.secret, "/streaming/live/1");
            p.update(|s| s.camera = true);
        }
        // Through the account there is video without an access code and without a switch on the printer.
        if p.cfg.read().camera_url.is_empty() && self.cfg.route != BambuRoute::Direct && app.worker.on() && !self.cfg.serial.is_empty() {
            p.cam.set_cloud(&self.cfg.serial);
            p.update(|s| s.camera = true);
        }
        let why: Mutex<[String; 2]> = Default::default();
        let gone = |i: usize, e: String| {
            why.lock()[i] = e;
            if self.local.lock().is_none() && !self.cloud.load(Ordering::Relaxed) {
                let w = why.lock().iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(". ");
                p.offline(&w);
            }
        };
        let direct = async {
            if !self.can_local() {
                if self.cfg.route == BambuRoute::Direct { gone(0, "Add the printer's address and access code".into()); }
                return std::future::pending::<()>().await;
            }
            let mut wait = 2;
            loop {
                let t = std::time::Instant::now();
                let e = self.local_session(&app, &p).await.err().map(|e| crate::api::plain(&e)).unwrap_or_default();
                *self.local.lock() = None;
                tracing::info!(printer = %p.id, "bambu direct: {e}");
                gone(0, format!("Direct: {e}"));
                wait = if t.elapsed().as_secs() > 60 { 2 } else { (wait * 2).min(60) };
                tokio::time::sleep(Duration::from_secs(wait)).await;
            }
        };
        let cloud = async {
            if self.cfg.route == BambuRoute::Direct || !app.worker.on() {
                if self.cfg.route == BambuRoute::Cloud { gone(1, "The helper is not running, and it carries the Bambu account connection".into()); }
                return std::future::pending::<()>().await;
            }
            loop {
                // With Developer Mode on, the direct route does everything: leave the plugin asleep.
                let need = self.cfg.route == BambuRoute::Cloud || self.local.lock().is_none() || *self.needs_sign.lock() != Some(false);
                if need && !self.serial.lock().is_empty() {
                    let e = self.cloud_session(&app, &p).await.err().map(|e| crate::api::plain(&e)).unwrap_or_default();
                    self.cloud.store(false, Ordering::Relaxed);
                    tracing::info!(printer = %p.id, "bambu account: {e}");
                    gone(1, format!("Bambu account: {e}"));
                    if !self.raw.lock().as_object().is_some_and(|o| o.is_empty()) { self.ingest(&p, &json!({"print":{}})); }
                    if self.local.lock().is_none() { p.offline(&format!("Bambu account: {e}")); }
                }
                tokio::time::sleep(Duration::from_secs(20)).await;
            }
        };
        tokio::join!(direct, cloud);
    }

    async fn command(&self, p: &Printer, c: &Cmd) -> Result<()> {
        let st = p.state.lock().status;
        let still = || -> Result<()> { if st.active() { bail!("Not while printing.") } Ok(()) };
        let heater = |id: &str| p.state.lock().heaters.iter().find(|h| h.id == id).cloned().ok_or_else(|| anyhow!("Unknown heater."));
        match c {
            Cmd::Pause => self.send(json!({"print":{"command":"pause","param":""}})).await,
            Cmd::Resume => self.send(json!({"print":{"command":"resume","param":""}})).await,
            Cmd::Cancel => self.send(json!({"print":{"command":"stop","param":""}})).await,
            Cmd::Home { .. } => {
                still()?;
                if self.can(FUN_HOME) { return self.send(json!({"print":{"command":"back_to_center"}})).await }
                self.gcode(p, "G28").await
            }
            Cmd::Jog { axis: a, mm, feed } => {
                still()?;
                let a = axis(a)?;
                let mm = finite(*mm, -250.0, 250.0)?;
                // The printer's own move command knows two distances. Direction 1 is the way a positive number goes.
                if self.can(FUN_MOVE) && feed.is_none() && (mm.abs() == 1.0 || mm.abs() == 10.0) {
                    return self.send(json!({"print":{"command":"xyz_ctrl","axis":a.to_string(),"dir":mm.signum() as i64,"mode":(mm.abs() == 10.0) as i64}})).await;
                }
                let f = finite(feed.unwrap_or(if a == 'Z' { 900.0 } else { 3000.0 }), 1.0, 12000.0)?;
                self.gcode(p, &format!("M211 S\nM211 X1 Y1 Z1\nM1002 push_ref_mode\nG91\nG1 {a}{mm} F{f}\nM1002 pop_ref_mode\nM211 R")).await
            }
            Cmd::Temp { heater: id, target } => {
                let h = heater(id)?;
                let t = finite(*target, 0.0, h.max)?.round();
                match id.as_str() {
                    "bed" => self.gcode(p, &format!("M140 S{t}")).await,
                    "nozzle" => self.gcode(p, &format!("M104 S{t}")).await,
                    _ => {
                        let i: i64 = id.trim_start_matches("nozzle").parse().context("Unknown heater.")?;
                        self.send(json!({"print":{"command":"set_nozzle_temp","extruder_index":i,"target_temp":t as i64}})).await
                    }
                }
            }
            Cmd::HeatersOff => { still()?; self.gcode(p, "M104 S0\nM140 S0").await }
            Cmd::Fan { id, speed } => {
                let n = match id.as_str() { "p1" => 1, "p2" => 2, "p3" => 3, _ => bail!("That fan cannot be set.") };
                self.gcode(p, &format!("M106 P{n} S{}", (finite(*speed, 0.0, 1.0)? * 255.0).round())).await
            }
            Cmd::Light { value, .. } => self.send(json!({"system":{"command":"ledctrl","led_node":"chamber_light","led_mode":if *value > 0.0 {"on"} else {"off"},"led_on_time":500,"led_off_time":500,"loop_times":0,"interval_time":0}})).await,
            Cmd::Speed { factor } => {
                if !st.active() { bail!("Set the speed once a print is running. Bambu printers go back to 100% at the start of each print.") }
                let f = (finite(*factor, 0.3, 1.5)? * 100.0).round() / 100.0;
                // The same lines Bambu's own files use: speed, then how much longer the rest will take.
                self.gcode(p, &format!("M220 S{:.0}\nM73.2 R{:.2}", f * 100.0, 1.0 / f)).await?;
                let (file, level) = { let r = self.raw.lock(); (r["subtask_name"].as_str().unwrap_or("").to_owned(), r["spd_lvl"].as_u64()) };
                self.set_pace(&p.id, Some((f, file, level)));
                p.update(|s| (s.speed, s.speed_level) = (f, Some(0)));
                Ok(())
            }
            Cmd::SpeedLevel { level } => {
                if !(1..=4).contains(level) { bail!("Pick a speed from 1 to 4.") }
                if self.pace.lock().is_some() {
                    // The printer may see its preset as unchanged and do nothing, so undo our own number first.
                    self.gcode(p, "M220 S100\nM73.2 R1.0").await?;
                    self.set_pace(&p.id, None);
                    let lvl = self.raw.lock()["spd_lvl"].as_u64().map(|x| x as u8);
                    p.update(|s| (s.speed, s.speed_level) = (1.0, lvl));
                }
                self.send(json!({"print":{"command":"print_speed","param":level.to_string()}})).await
            }
            Cmd::Extrude { mm, feed } => {
                still()?;
                if p.state.lock().heaters.iter().filter(|h| h.kind == "nozzle").all(|h| h.temp < 170.0) { bail!("Heat the nozzle to 170 °C first.") }
                self.gcode(p, &format!("M83\nG0 E{} F{}", finite(*mm, -100.0, 100.0)?, finite(feed.unwrap_or(300.0), 1.0, 900.0)?)).await
            }
            Cmd::MotorsOff => { still()?; self.gcode(p, "M84").await }
            Cmd::Gcode { script } => { if script.len() > 2000 { bail!("Too long.") } self.gcode(p, script.trim()).await }
            Cmd::ClearProblems => self.send(json!({"print":{"command":"clean_print_error","subtask_id":self.raw.lock()["subtask_id"].as_str().unwrap_or("0"),"print_error":0}})).await,
            _ => bail!("Not available on this printer."),
        }
    }

    async fn send_file(&self, p: &Printer, path: &Path, name: &str, start: bool, o: &StartOpts) -> Result<()> {
        let plate = o.plate.max(1);
        match self.via()? {
            Via::Cloud => {
                if !start { bail!("Through the Bambu account a file can only be sent together with a print.") }
                let app = self.app.lock().clone().ok_or_else(|| anyhow!("Starting up."))?;
                let serial = self.serial.lock().clone();
                app.worker.bambu_print(&app.http, &serial, path, name, plate, o).await
            }
            Via::Local => {
                let name: String = name.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | '"') { '_' } else { c }).collect();
                let cert = p.cfg.read().cert.clone();
                let cert = if cert.is_empty() { peek_cert(&self.host(), self.port("MQTT", 8883)).await?.0 } else { cert };
                ftps_put(&self.host(), self.port("FTP", 990), &cert, &self.cfg.secret, path, &name).await.context("Sending the file failed")?;
                if !start { return Ok(()); }
                let map2: Vec<Value> = o.ams_map.iter().map(|t| if *t < 0 { json!({"ams_id":255,"slot_id":255}) } else { json!({"ams_id":t/4,"slot_id":t%4}) }).collect();
                self.send(json!({"print":{
                    "command":"project_file","param":format!("Metadata/plate_{plate}.gcode"),"file":name,"url":format!("ftp://{name}"),"md5":"",
                    "subtask_name":name.trim_end_matches(".3mf").trim_end_matches(".gcode"),"project_id":"0","profile_id":"0","task_id":"0","subtask_id":"0",
                    "bed_type":"auto","timelapse":o.timelapse,"bed_leveling":o.level,"auto_bed_leveling":o.level as u8,"flow_cali":o.flow_cali,
                    "extrude_cali_flag":if o.flow_cali {2} else {0},"vibration_cali":false,"layer_inspect":false,
                    "use_ams":o.use_ams,"ams_mapping":o.ams_map,"ams_mapping2":map2}})).await
            }
        }
    }
}

// ---- TLS with a remembered certificate (Bambu printers sign their own) ----
#[derive(Debug)]
struct Pin(Option<String>);
fn fp(d: &[u8]) -> String { Sha256::digest(d).iter().map(|b| format!("{b:02x}")).collect() }
impl rustls::client::danger::ServerCertVerifier for Pin {
    fn verify_server_cert(&self, c: &rustls::pki_types::CertificateDer<'_>, _: &[rustls::pki_types::CertificateDer<'_>], _: &rustls::pki_types::ServerName<'_>, _: &[u8], _: rustls::pki_types::UnixTime) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match &self.0 {
            Some(p) if *p != fp(c) => Err(rustls::Error::General("certificate changed".into())),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &rustls::pki_types::CertificateDer<'_>, d: &rustls::DigitallySignedStruct) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &rustls::crypto::ring::default_provider().signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
    }
}
fn tls(p: Pin) -> Arc<rustls::ClientConfig> {
    Arc::new(rustls::ClientConfig::builder().dangerous().with_custom_certificate_verifier(Arc::new(p)).with_no_client_auth())
}
pub fn pinned(fpr: &str) -> Arc<rustls::ClientConfig> { tls(Pin(Some(fpr.to_owned()))) }
pub fn first_contact() -> Arc<rustls::ClientConfig> { tls(Pin(None)) }

/// Fingerprint and name (the serial number) of the certificate a printer shows.
pub async fn peek_cert(host: &str, port: u16) -> Result<(String, String)> {
    let s = tokio::net::TcpStream::connect((host, port)).await?;
    let t = TlsConnector::from(first_contact()).connect(rustls::pki_types::ServerName::try_from(host.to_owned())?, s).await?;
    let c = t.get_ref().1.peer_certificates().and_then(|c| c.first()).ok_or_else(|| anyhow!("No certificate"))?.clone();
    let (_, x) = x509_parser::parse_x509_certificate(&c).map_err(|_| anyhow!("Unreadable certificate"))?;
    let cn = x.subject().iter_common_name().next().and_then(|c| c.as_str().ok()).unwrap_or("").to_owned();
    Ok((fp(&c), cn))
}

/// Implicit FTPS upload, the only kind of file transfer these printers offer.
async fn ftps_put(host: &str, port: u16, cert: &str, code: &str, path: &Path, name: &str) -> Result<()> {
    let conn = TlsConnector::from(pinned(cert)); // one config, so the data channel resumes the session
    let sn = rustls::pki_types::ServerName::try_from(host.to_owned())?;
    let s = tokio::time::timeout(Duration::from_secs(8), tokio::net::TcpStream::connect((host, port))).await??;
    let mut c = BufReader::new(conn.connect(sn.clone(), s).await?);
    async fn reply<S: tokio::io::AsyncRead + Unpin>(c: &mut BufReader<S>) -> Result<(u32, String)> {
        loop {
            let mut l = String::new();
            if tokio::time::timeout(Duration::from_secs(60), c.read_line(&mut l)).await?? == 0 { bail!("The printer closed the connection") }
            if l.len() > 3 && l.as_bytes()[3] == b' ' {
                if let Ok(n) = l[..3].parse() { return Ok((n, l.trim().to_owned())); }
            }
        }
    }
    let _ = reply(&mut c).await?;
    for (cmd, ok) in [("USER bblp".to_owned(), 3), (format!("PASS {code}"), 2), ("PBSZ 0".into(), 2), ("PROT P".into(), 2), ("TYPE I".into(), 2)] {
        c.write_all(format!("{cmd}\r\n").as_bytes()).await?;
        c.flush().await?;
        let (n, _) = reply(&mut c).await?;
        if n / 100 != ok && n / 100 != 2 {
            bail!("{}", if cmd.starts_with("PASS") { "The access code was refused" } else { "The printer refused the transfer" });
        }
    }
    c.write_all(b"PASV\r\n").await?;
    c.flush().await?;
    let (_, l) = reply(&mut c).await?;
    let nums: Vec<u16> = l.split_once('(').and_then(|x| x.1.split_once(')')).map(|x| x.0.split(',').filter_map(|n| n.trim().parse().ok()).collect()).unwrap_or_default();
    if nums.len() != 6 { bail!("Unexpected answer from the printer") }
    let d = tokio::net::TcpStream::connect((host, nums[4] * 256 + nums[5])).await?;
    c.write_all(format!("STOR {name}\r\n").as_bytes()).await?;
    c.flush().await?;
    let mut d = conn.connect(sn, d).await?;
    let (n, l) = reply(&mut c).await?;
    if n / 100 != 1 { bail!("{l}") }
    let mut f = tokio::fs::File::open(path).await?;
    let mut b = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut b).await?;
        if n == 0 { break; }
        d.write_all(&b[..n]).await?;
    }
    d.flush().await?;
    let _ = d.shutdown().await;
    drop(d);
    let (n, l) = reply(&mut c).await?;
    if n / 100 != 2 { bail!("{l}") }
    let _ = c.write_all(b"QUIT\r\n").await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(route: BambuRoute) -> Bambu { Bambu::new(&PrinterCfg { route, ..Default::default() }) }
    #[test]
    fn routes() {
        let x = b(BambuRoute::Auto);
        assert!(x.via().is_err());
        x.cloud.store(true, Ordering::Relaxed); // other network, account only
        assert_eq!(x.via().unwrap(), Via::Cloud);
        let (c, _e) = AsyncClient::new(MqttOptions::new("a", "h", 1), 1);
        *x.local.lock() = Some(c.clone());
        *x.needs_sign.lock() = Some(true);
        assert_eq!(x.via().unwrap(), Via::Cloud);
        *x.needs_sign.lock() = Some(false); // Developer Mode
        assert_eq!(x.via().unwrap(), Via::Local);
        x.cloud.store(false, Ordering::Relaxed);
        *x.needs_sign.lock() = Some(true);
        assert!(x.via().unwrap_err().to_string().starts_with("View only"));
        let d = b(BambuRoute::Direct);
        *d.local.lock() = Some(c);
        assert_eq!(d.via().unwrap(), Via::Local);
        *d.needs_sign.lock() = Some(true);
        assert!(d.via().is_err());
    }
    #[test]
    fn command_numbers() {
        assert!((1_000_000..=900_000_000).contains(&first_seq()));
        let fun = u64::from_str_radix("64039FD1B3FF9CB3", 16).unwrap(); // a P2S with Developer Mode off
        assert!(fun & FUN_SIGNED != 0 && fun & FUN_HOME != 0 && fun & FUN_MOVE != 0);
        assert!(unverified("mqtt message verify failed") && !unverified("unknown command"));
    }
    #[test]
    fn p2s_report() {
        let r = json!({"gcode_state":"RUNNING","mc_percent":42,"mc_remaining_time":61,"layer_num":10,"total_layer_num":88,"subtask_name":"bracket",
            "nozzle_temper":219.9,"nozzle_target_temper":220,"bed_temper":55,"bed_target_temper":55,"spd_lvl":2,"spd_mag":100,"wifi_signal":"-48dBm",
            "lights_report":[{"node":"chamber_light","mode":"on"}],"home_flag":7,
            "device":{"ctc":{"info":{"temp":38}},"airduct":{"parts":[{"id":16,"state":70},{"id":32,"state":0}]}},
            "ams":{"tray_now":"1","ams":[{"id":"0","humidity_raw":"23","temp":"25.1","tray":[{"id":"0","tray_type":"PLA","tray_color":"FF6A13FF","remain":80},{"id":"1","tray_type":"PETG","tray_color":"000000FF","remain":-1}]}]},
            "hms":[{"attr":50331904,"code":65543}]});
        let mut s = PrinterState::default();
        map(&r, &mut s);
        assert_eq!(s.status, Status::Printing);
        assert_eq!((s.job.progress, s.job.remaining, s.job.layer), (0.42, Some(3660.0), Some(10)));
        assert_eq!(s.fans[0].speed, 0.7);
        assert_eq!(s.sensors[0].value, 38.0);
        assert!(s.ams[0].trays[1].active && !s.ams[0].trays[0].active);
        assert_eq!(s.ams[0].trays[0].color, "#FF6A13");
        assert_eq!(s.ams[0].trays[1].remain, None);
        assert_eq!(s.homed, "xyz");
        assert_eq!(s.problems[0].code, "0300_0100_0001_0007");
        assert_eq!(unpack(&json!(220 << 16 | 215)), Some((215.0, Some(220.0))));
    }
}

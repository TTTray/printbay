// SPDX-License-Identifier: AGPL-3.0-or-later
//! Klipper printers through Moonraker's WebSocket.
use super::*;
use anyhow::{Context, anyhow};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::atomic::{AtomicU64, Ordering}, time::Duration};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

type Reply = oneshot::Sender<Result<Value>>;

pub struct Moonraker {
    base: String,
    key: String,
    http: reqwest::Client,
    tx: Mutex<Option<mpsc::UnboundedSender<(String, Value, Option<Reply>)>>>,
    printer: Mutex<Fixed>,
    seq: AtomicU64,
}

/// Facts that only change when Klipper restarts.
#[derive(Default, Clone)]
struct Fixed {
    pins: HashMap<String, (f64, bool)>, // output_pin -> scale, pwm
    max_temp: HashMap<String, f64>,
    macros: Vec<MacroDef>,
    nozzle: Option<f64>,
}

#[derive(Default, Clone)]
struct Meta {
    file: String,
    est: f64,
    start: f64,
    end: f64,
    layers: Option<u32>,
    layer_h: f64,
    first_h: f64,
    weight: Option<f64>,
    thumb: Option<String>,
}

impl Moonraker {
    pub fn new(c: &PrinterCfg) -> Self {
        Self {
            base: base_url(&c.address, 7125),
            key: c.secret.clone(),
            http: reqwest::Client::builder().connect_timeout(Duration::from_secs(6)).build().unwrap_or_default(),
            tx: Mutex::new(None),
            printer: Default::default(),
            seq: AtomicU64::new(1),
        }
    }
    fn req(&self, m: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let r = self.http.request(m, format!("{}{}", self.base, path));
        if self.key.is_empty() { r } else { r.header("X-Api-Key", &self.key) }
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let (t, r) = oneshot::channel();
        {
            let g = self.tx.lock();
            let tx = g.as_ref().ok_or_else(|| anyhow!("Printer is offline."))?;
            tx.send((method.to_owned(), params, Some(t))).map_err(|_| anyhow!("Printer is offline."))?;
        }
        r.await.map_err(|_| anyhow!("Connection to the printer was lost."))?
    }
    /// Klipper answers only when the move is finished, so report quick errors and let the rest run.
    /// Silence can also mean a dead connection, so then Moonraker itself has to answer.
    async fn quick(&self, method: &str, params: Value) -> Result<()> {
        match tokio::time::timeout(Duration::from_millis(1500), self.call(method, params)).await {
            Ok(r) => r.map(|_| ()),
            Err(_) => match tokio::time::timeout(Duration::from_secs(4), self.call("server.info", json!({}))).await {
                Ok(Ok(_)) => Ok(()),
                _ => bail!("The printer is not answering, so this may not have arrived. Check the printer."),
            },
        }
    }
    async fn gcode(&self, p: &Printer, script: &str) -> Result<()> {
        for l in script.lines().filter(|l| !l.trim().is_empty()) {
            p.log("in", l);
        }
        self.quick("printer.gcode.script", json!({"script": script})).await
    }

    async fn session(&self, app: &Arc<App>, p: &Arc<Printer>) -> Result<()> {
        let mut url = self.base.replacen("http", "ws", 1) + "/websocket";
        if !self.key.is_empty() {
            let v: Value = self.req(reqwest::Method::GET, "/access/oneshot_token").send().await?.error_for_status()
                .context("Moonraker refused the API key")?.json().await?;
            url += &format!("?token={}", v["result"].as_str().unwrap_or(""));
        }
        let (ws, _) = tokio::time::timeout(Duration::from_secs(8), tokio_tungstenite::connect_async(&url))
            .await.context("No answer")??;
        let (mut out, mut inp) = ws.split();
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, Value, Option<Reply>)>();
        let (ntx, mut nrx) = mpsc::unbounded_channel::<Value>();
        *self.tx.lock() = Some(tx);

        let pump = async {
            let mut wait: HashMap<u64, Reply> = HashMap::new();
            let mut ping = tokio::time::interval(Duration::from_secs(20));
            let mut heard = std::time::Instant::now();
            loop {
                tokio::select! {
                    m = inp.next() => {
                        let m = m.ok_or_else(|| anyhow!("Connection closed"))??;
                        heard = std::time::Instant::now();
                        let Message::Text(t) = m else { continue };
                        let mut v: Value = serde_json::from_str(t.as_str())?;
                        if let Some(id) = v["id"].as_u64() {
                            if let Some(r) = wait.remove(&id) {
                                let _ = r.send(match v.get("error") {
                                    Some(e) => Err(anyhow!("{}", clean(e["message"].as_str().unwrap_or("Printer refused")))),
                                    None => Ok(v["result"].take()),
                                });
                            }
                        } else if v["method"].is_string() {
                            let _ = ntx.send(v);
                        }
                    }
                    Some((method, params, reply)) = rx.recv() => {
                        let id = self.seq.fetch_add(1, Ordering::Relaxed);
                        if let Some(r) = reply {
                            wait.retain(|_, r| !r.is_closed());
                            wait.insert(id, r);
                        }
                        out.send(Message::text(json!({"jsonrpc":"2.0","method":method,"params":params,"id":id}).to_string())).await?;
                    }
                    _ = ping.tick() => {
                        if heard.elapsed() > Duration::from_secs(50) { bail!("Stopped answering"); }
                        out.send(Message::Ping(Default::default())).await?;
                    }
                }
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        let logic = async {
            self.call("server.connection.identify", json!({"client_name":"Print Bay","version":env!("CARGO_PKG_VERSION"),"type":"web","url":"http://localhost"})).await.ok();
            loop {
                self.follow(app, p, &mut nrx).await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        };
        let r = tokio::select! { r = pump => r, r = logic => r };
        *self.tx.lock() = None;
        r
    }

    /// From "Klipper is ready" until it restarts.
    async fn follow(&self, app: &Arc<App>, p: &Arc<Printer>, nrx: &mut mpsc::UnboundedReceiver<Value>) -> Result<()> {
        loop {
            let info = self.call("server.info", json!({})).await?;
            if info["klippy_state"] == "ready" {
                break;
            }
            let why = self.call("printer.info", json!({})).await.ok()
                .and_then(|v| v["state_message"].as_str().map(clean)).unwrap_or_else(|| "Klipper is starting".into());
            p.update(|s| {
                s.status = if info["klippy_state"] == "startup" { Status::Busy } else { Status::Error };
                s.message = why;
                s.route = "Moonraker".into();
            });
            while let Ok(Some(v)) = tokio::time::timeout(Duration::from_secs(3), nrx.recv()).await {
                if v["method"] == "notify_klippy_ready" { break; }
            }
        }
        let list = self.call("printer.objects.list", json!({})).await?;
        let names: Vec<String> = list["objects"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
        let cfg = self.call("printer.objects.query", json!({"objects":{"configfile":["settings"]}})).await?;
        let mut fixed = fixed(&names, &cfg["status"]["configfile"]["settings"]);
        fixed.nozzle = cfg["status"]["configfile"]["settings"]["extruder"]["nozzle_diameter"].as_f64();
        *self.printer.lock() = fixed.clone();
        drop(cfg);

        let mut sub = Map::new();
        for n in &names {
            let head = n.split(' ').next().unwrap_or("");
            let want = match n.as_str() {
                "print_stats" | "display_status" | "exclude_object" | "bed_mesh" | "heaters" => Value::Null,
                "virtual_sdcard" => json!(["progress", "file_position", "layer", "layer_count"]),
                "webhooks" => json!(["state", "state_message"]),
                "idle_timeout" => json!(["state"]),
                "gcode_move" => json!(["speed_factor", "extrude_factor", "homing_origin", "gcode_position"]),
                "toolhead" => json!(["homed_axes", "axis_minimum", "axis_maximum", "extruder"]),
                "fan" => json!(["speed"]),
                _ => match head {
                    "extruder" | "heater_bed" | "heater_generic" => json!(["temperature", "target", "power"]),
                    _ if head.starts_with("extruder") => json!(["temperature", "target", "power"]),
                    "temperature_sensor" => json!(["temperature"]),
                    "temperature_fan" => json!(["temperature", "speed"]),
                    "heater_fan" | "controller_fan" | "fan_generic" => json!(["speed"]),
                    "output_pin" if fixed.pins.get(n).is_some_and(|x| x.1) || is_light(n) => json!(["value"]),
                    "led" | "neopixel" | "dotstar" | "pca9533" | "pca9632" => json!(["color_data"]),
                    "filament_switch_sensor" | "filament_motion_sensor" => json!(["filament_detected", "enabled"]),
                    _ => continue,
                },
            };
            sub.insert(n.clone(), want);
        }
        let first = self.call("printer.objects.subscribe", json!({"objects": sub})).await?;
        let mut raw = first["status"].clone();
        let mut meta = Meta::default();
        self.find_camera(p).await;
        let _ = app.events.send(crate::app::Event::HistoryChanged { printer: p.id.clone() });

        self.refresh(p, &raw, &fixed, &mut meta).await;
        while let Some(mut v) = nrx.recv().await {
            match v["method"].as_str().unwrap_or("") {
                "notify_status_update" => {
                    merge(&mut raw, &v["params"][0].take());
                    // Take whatever else is already waiting before redrawing.
                    while let Ok(mut v) = nrx.try_recv() {
                        if v["method"] == "notify_status_update" {
                            merge(&mut raw, &v["params"][0].take());
                        } else if self.other(app, p, &v) {
                            return Ok(());
                        }
                    }
                    self.refresh(p, &raw, &fixed, &mut meta).await;
                }
                _ => if self.other(app, p, &v) {
                    return Ok(());
                }
            }
        }
        bail!("Connection closed")
    }
    /// Returns true when Klipper went away and everything must be read again.
    fn other(&self, app: &Arc<App>, p: &Arc<Printer>, v: &Value) -> bool {
        match v["method"].as_str().unwrap_or("") {
            "notify_gcode_response" => {
                let t = v["params"][0].as_str().unwrap_or("");
                let l = t.trim_start();
                if !(l.starts_with("B:") || l.starts_with("T0:") || l.starts_with("ok") || l.is_empty()) {
                    p.log(if l.starts_with("!!") { "err" } else { "out" }, &clean(l));
                }
                false
            }
            "notify_history_changed" => {
                let _ = app.events.send(crate::app::Event::HistoryChanged { printer: p.id.clone() });
                false
            }
            "notify_klippy_disconnected" | "notify_klippy_shutdown" | "notify_klippy_ready" => true,
            _ => false,
        }
    }
    async fn refresh(&self, p: &Printer, raw: &Value, fixed: &Fixed, meta: &mut Meta) {
        let file = raw["print_stats"]["filename"].as_str().unwrap_or("");
        if file != meta.file {
            *meta = Meta { file: file.to_owned(), ..Default::default() };
            if !file.is_empty() {
                if let Ok(m) = self.call("server.files.metadata", json!({"filename": file})).await {
                    let f = |k: &str| m[k].as_f64().unwrap_or(0.0);
                    meta.est = f("estimated_time");
                    meta.start = f("gcode_start_byte");
                    meta.end = f("gcode_end_byte");
                    meta.layer_h = f("layer_height");
                    meta.first_h = f("first_layer_height");
                    meta.layers = m["layer_count"].as_u64().map(|x| x as u32);
                    meta.weight = m["filament_weight_total"].as_f64();
                    let dir = file.rsplit_once('/').map(|x| format!("{}/", x.0)).unwrap_or_default();
                    meta.thumb = m["thumbnails"].as_array().and_then(|t| t.iter().max_by_key(|t| t["width"].as_u64().unwrap_or(0)))
                        .and_then(|t| t["relative_path"].as_str()).map(|r| format!("gcodes/{dir}{r}"));
                }
            }
        }
        p.update(|s| { map(raw, fixed, meta, s); s.nozzle = fixed.nozzle });
    }
    async fn find_camera(&self, p: &Printer) {
        if !p.cfg.read().camera_url.is_empty() {
            return;
        }
        let Ok(v) = self.call("server.webcams.list", json!({})).await else { return };
        let Some(w) = v["webcams"].as_array().and_then(|a| a.iter().find(|w| w["enabled"] != false)) else { return };
        let stream = w["stream_url"].as_str().unwrap_or("");
        let host = url::Url::parse(&self.base).ok().and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_default();
        let mut tries = vec![];
        if stream.contains("://") {
            tries.push(stream.to_owned());
        } else {
            tries.push(format!("http://{host}{stream}"));
            tries.push(format!("http://{host}:8080/?action=stream"));
        }
        for t in tries {
            let ok = matches!(tokio::time::timeout(Duration::from_secs(5), self.http.get(&t).send()).await,
                Ok(Ok(r)) if r.status().is_success()
                    && r.headers().get("content-type").and_then(|c| c.to_str().ok()).is_some_and(|c| c.starts_with("multipart/")));
            if ok {
                p.cam.set_source(&t);
                p.update(|s| s.camera = true);
                return;
            }
        }
    }
}

fn is_light(n: &str) -> bool {
    let n = n.to_ascii_lowercase();
    ["led", "light", "lamp"].iter().any(|k| n.contains(k))
}

/// Creality wraps errors in JSON; show the sentence inside.
fn clean(s: &str) -> String {
    let t = s.trim_start_matches("!!").trim_start_matches("//").trim();
    if let Some(i) = t.find('{') {
        if let Ok(v) = serde_json::from_str::<Value>(&t[i..]) {
            if let Some(m) = v["msg"].as_str() {
                return m.to_owned();
            }
        }
    }
    t.to_owned()
}

/// "params.TEMP|default(220)" inside a macro becomes a form field.
fn macro_params(g: &str) -> Vec<MacroParam> {
    let mut out: Vec<MacroParam> = vec![];
    for (i, _) in g.match_indices("params.") {
        if g[..i].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &g[i + 7..];
        let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(rest.len());
        let name = &rest[..n];
        if name.is_empty() {
            continue;
        }
        let after = rest[n..].trim_start();
        let mut default = String::new();
        if let Some(d) = after.strip_prefix('|').map(str::trim_start).and_then(|a| a.strip_prefix("default")).map(str::trim_start).and_then(|a| a.strip_prefix('(')) {
            let mut depth = 0;
            for c in d.chars() {
                match c {
                    '(' => depth += 1,
                    ')' if depth == 0 => break,
                    ')' => depth -= 1,
                    _ => {}
                }
                default.push(c);
            }
            default = default.trim().trim_matches(['"', '\'']).to_owned();
            if default.contains("printer.") || default.contains("printer[") {
                default.clear();
            }
        }
        match out.iter_mut().find(|p| p.name == name) {
            Some(p) if p.default.is_empty() => p.default = default,
            Some(_) => {}
            None => out.push(MacroParam { name: name.into(), default }),
        }
    }
    out
}

fn fixed(names: &[String], cfg: &Value) -> Fixed {
    let mut f = Fixed::default();
    let get = |n: &str| cfg.get(n.to_lowercase()).or_else(|| cfg.get(n)).cloned().unwrap_or(Value::Null);
    for n in names {
        if n.starts_with("output_pin ") {
            let c = get(n);
            f.pins.insert(n.clone(), (c["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0), c["pwm"] == true));
        } else if n.starts_with("extruder") || n == "heater_bed" || n.starts_with("heater_generic ") {
            f.max_temp.insert(n.clone(), get(n)["max_temp"].as_f64().unwrap_or(300.0));
        } else if let Some(m) = n.strip_prefix("gcode_macro ") {
            let c = get(n);
            // Leave out helpers and macros that only replace a plain G-code command.
            let code = m.len() > 1 && m.as_bytes()[0].is_ascii_alphabetic() && m[1..].chars().all(|c| c.is_ascii_digit());
            if m.starts_with('_') || code || !c["rename_existing"].is_null() {
                continue;
            }
            let desc = c["description"].as_str().filter(|d| *d != "G-Code macro").unwrap_or("");
            f.macros.push(MacroDef { name: m.to_owned(), desc: desc.to_owned(), params: macro_params(c["gcode"].as_str().unwrap_or("")) });
        }
    }
    f.macros.sort_by_key(|m| m.name.to_lowercase());
    f
}

fn pretty(id: &str) -> String {
    let n = id.split_once(' ').map(|x| x.1).unwrap_or(id).trim_start_matches('_');
    match n {
        "extruder" => return "Nozzle".into(),
        "heater_bed" => return "Bed".into(),
        "fan" => return "Part fan".into(),
        _ => {}
    }
    if let Some(i) = n.strip_prefix("extruder") {
        return format!("Nozzle {}", i.parse::<u32>().map(|i| i + 1).unwrap_or(2));
    }
    let s = n.replace('_', " ");
    let s = s.strip_suffix(" temp").unwrap_or(&s).to_owned();
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(s)
}

fn map(raw: &Value, fx: &Fixed, m: &Meta, s: &mut PrinterState) {
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    let ps = &raw["print_stats"];
    s.route = "Moonraker".into();
    s.status = match (raw["webhooks"]["state"].as_str(), ps["state"].as_str()) {
        (Some("shutdown" | "error"), _) => Status::Error,
        (_, Some("printing")) => Status::Printing,
        (_, Some("paused")) => Status::Paused,
        (_, Some("complete")) => Status::Complete,
        (_, Some("cancelled")) => Status::Cancelled,
        (_, Some("error")) => Status::Error,
        _ if raw["idle_timeout"]["state"] == "Printing" => Status::Busy,
        _ => Status::Idle,
    };
    s.message = match s.status {
        Status::Error if raw["webhooks"]["state"] != "ready" => clean(raw["webhooks"]["state_message"].as_str().unwrap_or("")),
        Status::Error => clean(ps["message"].as_str().unwrap_or("")),
        _ => raw["display_status"]["message"].as_str().unwrap_or("").to_owned(),
    };

    // Job. Progress counts only the printing part of the file, not its header.
    let sd = &raw["virtual_sdcard"];
    let pos = f(&sd["file_position"]);
    let mut prog = if m.end > m.start && pos > 0.0 { ((pos - m.start) / (m.end - m.start)).clamp(0.0, 1.0) } else { f(&sd["progress"]) };
    if s.status == Status::Complete {
        prog = 1.0;
    }
    let el = f(&ps["print_duration"]);
    let z = f(&raw["gcode_move"]["gcode_position"][2]);
    let layer = ps["info"]["current_layer"].as_u64().or_else(|| sd["layer"].as_u64().filter(|l| *l > 0)).map(|l| l as u32)
        .or_else(|| (m.layer_h > 0.0 && el > 0.0 && s.status.active()).then(|| (((z - m.first_h) / m.layer_h).round() + 1.0).clamp(1.0, m.layers.unwrap_or(u32::MAX) as f64) as u32));
    s.job = Job {
        file: m.file.clone(),
        progress: r3(prog),
        layer,
        layers: ps["info"]["total_layer"].as_u64().or_else(|| sd["layer_count"].as_u64().filter(|l| *l > 0)).map(|l| l as u32).or(m.layers),
        elapsed: el.round(),
        remaining: if !s.status.active() { None } else {
            // Trust the slicer early on and the real pace later.
            let slicer = (m.est > 0.0).then(|| m.est * (1.0 - prog));
            let pace = (prog > 0.02 && el > 60.0).then(|| el * (1.0 / prog - 1.0));
            match (slicer, pace) {
                (Some(a), Some(b)) => Some((a * (1.0 - prog) + b * prog).round()),
                (a, b) => a.or(b).map(f64::round),
            }
        },
        filament_mm: f(&ps["filament_used"]).round(),
        weight_g: m.weight,
        thumb: m.thumb.clone(),
    };

    let Some(o) = raw.as_object() else { return };
    let (mut heaters, mut sensors, mut fans, mut lights, mut fil) = (vec![], vec![], vec![], vec![], vec![]);
    for (n, v) in o {
        let head = n.split(' ').next().unwrap_or("");
        if head.starts_with("extruder") || n == "heater_bed" || head == "heater_generic" {
            heaters.push(Heater {
                id: n.clone(), name: pretty(n),
                kind: if n == "heater_bed" { "bed" } else if head.starts_with("extruder") { "nozzle" } else if n.contains("chamber") { "chamber" } else { "other" },
                temp: r1(f(&v["temperature"])), target: r1(f(&v["target"])),
                max: fx.max_temp.get(n).copied().unwrap_or(300.0), power: v["power"].as_f64().map(r2), settable: true,
            });
        } else if head == "temperature_sensor" || head == "temperature_fan" {
            sensors.push(Sensor { id: n.clone(), name: pretty(n), value: r1(f(&v["temperature"])), unit: "°C" });
            if head == "temperature_fan" {
                fans.push(Fan { id: n.clone(), name: pretty(n), speed: r2(f(&v["speed"])), settable: false });
            }
        } else if matches!(head, "fan" | "fan_generic" | "heater_fan" | "controller_fan") {
            fans.push(Fan { id: n.clone(), name: pretty(n), speed: r2(f(&v["speed"])), settable: matches!(head, "fan" | "fan_generic") });
        } else if head == "output_pin" {
            if is_light(n) {
                lights.push(Light { id: n.clone(), name: "Light".into(), value: r2(f(&v["value"])), dimmable: fx.pins.get(n).is_some_and(|p| p.1) });
            } else {
                let name = match n.as_str() {
                    "output_pin fan0" => "Part fan".into(),
                    "output_pin fan1" => "Chamber fan".into(),
                    "output_pin fan2" => "Side fan".into(),
                    _ => pretty(n),
                };
                fans.push(Fan { id: n.clone(), name, speed: r2(f(&v["value"])), settable: true });
            }
        } else if matches!(head, "led" | "neopixel" | "dotstar" | "pca9533" | "pca9632") {
            let on = v["color_data"][0].as_array().map(|a| a.iter().map(f).fold(0.0, f64::max)).unwrap_or(0.0);
            lights.push(Light { id: n.clone(), name: pretty(n), value: r2(on), dimmable: true });
        } else if matches!(head, "filament_switch_sensor" | "filament_motion_sensor") {
            fil.push(FilamentSensor { name: n.split_once(' ').map(|x| x.1).unwrap_or(n).into(), detected: v["filament_detected"] == true, enabled: v["enabled"] == true });
        }
    }
    let order = |k: &str| match k { "nozzle" => 0, "bed" => 1, "chamber" => 2, _ => 3 };
    heaters.sort_by(|a, b| (order(a.kind), &a.id).cmp(&(order(b.kind), &b.id)));
    fans.sort_by(|a, b| (!a.settable, &a.id).cmp(&(!b.settable, &b.id)));
    s.heaters = heaters;
    s.sensors = sensors;
    s.fans = fans;
    s.lights = lights;
    s.filament = fil;

    let gm = &raw["gcode_move"];
    s.pos = [0, 1, 2].map(|i| r2(f(&gm["gcode_position"][i])));
    s.speed = r2(gm["speed_factor"].as_f64().unwrap_or(1.0));
    s.flow = r2(gm["extrude_factor"].as_f64().unwrap_or(1.0));
    s.z_offset = r3(f(&gm["homing_origin"][2]));
    let th = &raw["toolhead"];
    s.homed = th["homed_axes"].as_str().unwrap_or("").to_owned();
    if th["axis_maximum"].is_array() {
        let (a, b) = (&th["axis_minimum"], &th["axis_maximum"]);
        s.limits = Some([f(&a[0]), f(&b[0]), f(&a[1]), f(&b[1]), f(&a[2]), f(&b[2])]);
    }
    let bm = &raw["bed_mesh"];
    s.mesh = bm["probed_matrix"].as_array().filter(|z| z.first().and_then(|r| r.as_array()).is_some_and(|r| !r.is_empty())).map(|z| Mesh {
        profile: bm["profile_name"].as_str().unwrap_or("").into(),
        min: [f(&bm["mesh_min"][0]), f(&bm["mesh_min"][1])],
        max: [f(&bm["mesh_max"][0]), f(&bm["mesh_max"][1])],
        z: z.iter().map(|r| r.as_array().into_iter().flatten().map(|v| r3(f(v))).collect()).collect(),
    });
    let ex = &raw["exclude_object"];
    let names = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|x| x.as_str().or_else(|| x["name"].as_str()).map(str::to_owned)).collect()
    };
    s.objects = names(&ex["objects"]);
    s.excluded = names(&ex["excluded_objects"]);
    s.current_object = ex["current_object"].as_str().map(str::to_owned);
    if s.macros != fx.macros {
        s.macros = fx.macros.clone();
    }
    s.caps.objects = !ex.is_null();
    s.caps.mesh = !bm.is_null();
}

#[async_trait::async_trait]
impl Driver for Moonraker {
    fn caps(&self) -> Caps {
        Caps { control: true, start: true, motion: true, temps: true, gcode: true, estop: true, restart: true, speed: true,
            flow: true, z_offset: true, macros: true, files: true, extrude: true, ..Default::default() }
    }
    fn accepts(&self, name: &str) -> bool {
        let n = name.to_lowercase();
        n.ends_with(".gcode") || n.ends_with(".g") || n.ends_with(".gco")
    }
    async fn run(&self, app: Arc<App>, p: Arc<Printer>) {
        let (mut wait, mut told) = (2, String::new());
        loop {
            let t = std::time::Instant::now();
            let e = self.session(&app, &p).await.err().map(|e| crate::api::plain(&e)).unwrap_or_default();
            *self.tx.lock() = None;
            if e != told { tracing::info!(printer = %p.id, "moonraker: {e}"); told = e.clone() }
            // Weak Wi-Fi drops now and then. Try once more before calling the printer offline.
            if t.elapsed().as_secs() > 30 { tokio::time::sleep(Duration::from_millis(500)).await; wait = 2; continue }
            p.offline(&format!("Not reachable: {e}"));
            wait = if t.elapsed().as_secs() > 30 { 2 } else { (wait * 2).min(5) };
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }
    async fn command(&self, p: &Printer, c: &Cmd) -> Result<()> {
        let (status, homed, heaters) = {
            let s = p.state.lock();
            (s.status, s.homed.clone(), s.heaters.clone())
        };
        let still = || -> Result<()> {
            if status.active() && status != Status::Paused { bail!("Not while printing. Pause first.") }
            Ok(())
        };
        match c {
            Cmd::Pause => self.quick("printer.print.pause", json!({})).await,
            Cmd::Resume => self.quick("printer.print.resume", json!({})).await,
            Cmd::Cancel => self.quick("printer.print.cancel", json!({})).await,
            Cmd::Estop => {
                p.log("in", "M112");
                // Only a real answer counts. Without one, try a new connection.
                if matches!(tokio::time::timeout(Duration::from_millis(1500), self.call("printer.emergency_stop", json!({}))).await, Ok(Ok(_))) { return Ok(()) }
                let r = self.req(reqwest::Method::POST, "/printer/emergency_stop").timeout(Duration::from_secs(5)).send().await;
                if !r.is_ok_and(|r| r.status().is_success()) { bail!("The emergency stop did not get an answer. Turn the printer off at its switch.") }
                Ok(())
            }
            Cmd::FirmwareRestart => { still()?; self.quick("printer.firmware_restart", json!({})).await }
            Cmd::HostRestart => { still()?; self.quick("printer.restart", json!({})).await }
            Cmd::Home { axes } => {
                still()?;
                let a: String = axes.chars().filter_map(|c| axis(&c.to_string()).ok()).map(|c| format!(" {c}")).collect();
                self.gcode(p, &format!("G28{a}")).await
            }
            Cmd::Jog { axis: a, mm, feed } => {
                still()?;
                let a = axis(a)?;
                if !homed.to_uppercase().contains(a) { bail!("Home {a} first.") }
                let mm = finite(*mm, -500.0, 500.0)?;
                let fd = finite(feed.unwrap_or(if a == 'Z' { 600.0 } else { 6000.0 }), 1.0, 30000.0)?;
                self.gcode(p, &format!("SAVE_GCODE_STATE NAME=_pb\nG91\nG1 {a}{mm} F{fd}\nRESTORE_GCODE_STATE NAME=_pb")).await
            }
            Cmd::Temp { heater, target } => {
                let h = heaters.iter().find(|h| h.id == *heater).ok_or_else(|| anyhow!("Unknown heater."))?;
                let t = finite(*target, 0.0, h.max)?;
                self.gcode(p, &format!("SET_HEATER_TEMPERATURE HEATER={} TARGET={t}", h.id.split_once(' ').map(|x| x.1).unwrap_or(&h.id))).await
            }
            Cmd::HeatersOff => self.gcode(p, "TURN_OFF_HEATERS").await,
            Cmd::Fan { id, speed } | Cmd::Light { id, value: speed } => {
                let v = finite(*speed, 0.0, 1.0)?;
                word(id)?;
                let (head, name) = id.split_once(' ').unwrap_or((id, ""));
                let g = match head {
                    "fan" => format!("M106 S{}", (v * 255.0).round()),
                    "fan_generic" => format!("SET_FAN_SPEED FAN={name} SPEED={v}"),
                    "output_pin" => {
                        let (scale, _) = self.printer.lock().pins.get(id).copied().ok_or_else(|| anyhow!("Unknown pin."))?;
                        format!("SET_PIN PIN={name} VALUE={}", r2(v * scale))
                    }
                    "led" | "neopixel" | "dotstar" | "pca9533" | "pca9632" => format!("SET_LED LED={name} RED={v} GREEN={v} BLUE={v} WHITE={v}"),
                    _ => bail!("That cannot be set."),
                };
                self.gcode(p, &g).await
            }
            Cmd::Speed { factor } => self.gcode(p, &format!("M220 S{}", (finite(*factor, 0.1, 5.0)? * 100.0).round())).await,
            Cmd::Flow { factor } => self.gcode(p, &format!("M221 S{}", (finite(*factor, 0.5, 2.0)? * 100.0).round())).await,
            Cmd::ZOffset { delta } => {
                let d = finite(*delta, -1.0, 1.0)?;
                let mv = homed.contains('z') as u8;
                self.gcode(p, &format!("SET_GCODE_OFFSET Z_ADJUST={d} MOVE={mv}")).await
            }
            Cmd::Extrude { mm, feed } => {
                still()?;
                let mm = finite(*mm, -200.0, 200.0)?;
                let fd = finite(feed.unwrap_or(300.0), 1.0, 3000.0)?;
                self.gcode(p, &format!("SAVE_GCODE_STATE NAME=_pb\nM83\nG1 E{mm} F{fd}\nRESTORE_GCODE_STATE NAME=_pb")).await
            }
            Cmd::MotorsOff => { still()?; self.gcode(p, "M84").await }
            Cmd::Gcode { script } => {
                if script.len() > 4000 { bail!("Too long.") }
                self.gcode(p, script).await
            }
            Cmd::Macro { name, params } => {
                let known = self.printer.lock().macros.iter().any(|m| m.name == *name);
                if !known { bail!("Unknown macro.") }
                let mut g = name.clone();
                for (k, v) in params {
                    let v = v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string());
                    if v.is_empty() { continue }
                    let (k, v) = (word(k)?, word(&v)?);
                    if k.contains([' ', '=']) { bail!("Bad parameter name.") }
                    if v.contains(' ') { g += &format!(" {k}=\"{v}\"") } else { g += &format!(" {k}={v}") }
                }
                self.gcode(p, &g).await
            }
            Cmd::ExcludeObject { name } => self.gcode(p, &format!("EXCLUDE_OBJECT NAME={}", word(name)?)).await,
            Cmd::MeshCalibrate => { still()?; self.gcode(p, "BED_MESH_CALIBRATE").await }
            Cmd::MeshClear => { still()?; self.gcode(p, "BED_MESH_CLEAR").await }
            Cmd::FilamentSensor { name, enabled } => self.gcode(p, &format!("SET_FILAMENT_SENSOR SENSOR={} ENABLE={}", word(name)?, *enabled as u8)).await,
            Cmd::Start { file } => {
                if !status.ready() { bail!("The printer is not ready.") }
                self.quick("printer.print.start", json!({"filename": file})).await
            }
            Cmd::SpeedLevel { .. } | Cmd::ClearProblems | Cmd::Power { .. } => bail!("Not available on this printer."),
        }
    }
    async fn send_file(&self, _p: &Printer, path: &Path, name: &str, start: bool, _o: &StartOpts) -> Result<()> {
        let f = tokio::fs::File::open(path).await?;
        let len = f.metadata().await?.len();
        let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f)), len).file_name(name.to_owned());
        let form = reqwest::multipart::Form::new().text("root", "gcodes").text("print", if start { "true" } else { "false" }).part("file", part);
        let r = self.req(reqwest::Method::POST, "/server/files/upload").multipart(form).send().await.context("Upload failed")?;
        let ok = r.status().is_success();
        let v: Value = r.json().await.unwrap_or_default();
        if !ok { bail!("Printer refused the file: {}", clean(v["error"]["message"].as_str().unwrap_or("unknown reason"))) }
        // Moonraker puts its answer at the top, other servers inside "result".
        let v = if v["result"].is_object() { &v["result"] } else { &v };
        if start && v["print_started"] == false && v["print_queued"] != true { bail!("Uploaded, but the printer did not start it.") }
        Ok(())
    }
    async fn files(&self, root: &str) -> Result<Vec<RemoteFile>> {
        let v = self.call("server.files.list", json!({"root": root})).await?;
        let mut l: Vec<RemoteFile> = v.as_array().into_iter().flatten().map(|x| RemoteFile {
            path: x["path"].as_str().unwrap_or("").into(), size: x["size"].as_u64().unwrap_or(0), modified: x["modified"].as_f64().unwrap_or(0.0),
        }).collect();
        l.sort_by(|a, b| b.modified.total_cmp(&a.modified));
        Ok(l)
    }
    async fn delete(&self, root: &str, path: &str) -> Result<()> {
        let mut u = url::Url::parse(&self.base)?;
        u.path_segments_mut().map_err(|_| anyhow!("bad address"))?.extend(["server", "files", root]).extend(path.split('/'));
        let mut r = self.http.delete(u);
        if !self.key.is_empty() { r = r.header("X-Api-Key", &self.key) }
        r.send().await?.error_for_status().context("The printer did not delete it")?;
        Ok(())
    }
    async fn fetch(&self, path: &str, range: Option<&str>) -> Result<reqwest::Response> {
        if path.split('/').any(|s| s == "..") { bail!("Bad path.") }
        let mut u = url::Url::parse(&self.base)?;
        u.path_segments_mut().map_err(|_| anyhow!("bad address"))?.extend(["server", "files"]).extend(path.split('/'));
        let mut r = self.http.get(u);
        if !self.key.is_empty() { r = r.header("X-Api-Key", &self.key) }
        if let Some(x) = range { r = r.header("Range", x) }
        Ok(r.send().await?.error_for_status()?)
    }
    async fn history(&self) -> Option<Result<Vec<PastJob>>> {
        let v = match self.call("server.history.list", json!({"limit": 200, "order": "desc"})).await {
            Ok(v) => v,
            Err(e) => return Some(Err(e)),
        };
        Some(Ok(v["jobs"].as_array().into_iter().flatten().map(|j| {
            let f = |k: &str| j[k].as_f64().unwrap_or(0.0);
            PastJob {
                ext: format!("{}@{}", j["job_id"].as_str().unwrap_or(""), f("start_time") as i64),
                file: j["filename"].as_str().unwrap_or("").into(),
                status: match j["status"].as_str().unwrap_or("") {
                    "completed" => "complete", "in_progress" => "printing", "cancelled" => "cancelled", _ => "error",
                }.into(),
                started: f("start_time") as i64,
                ended: j["end_time"].as_f64().map(|x| x as i64),
                material: j["metadata"]["filament_type"].as_str().unwrap_or("").split([';', ',']).next().unwrap_or("").trim_matches('"').to_owned(),
                print_s: f("print_duration"),
                filament_mm: f("filament_used"),
                weight_g: {
                    let (w, t) = (j["metadata"]["filament_weight_total"].as_f64().unwrap_or(0.0), j["metadata"]["filament_total"].as_f64().unwrap_or(0.0));
                    if t > 0.0 { r2(w * (f("filament_used") / t).min(1.0)) } else { 0.0 }
                },
            }
        }).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn params() {
        let p = macro_params("{% set t = params.TEMP|default(220)|int %} {% if params.FAN is defined %} {% set x = params.X | default(printer.toolhead.x) %}");
        assert_eq!(p[0], MacroParam { name: "TEMP".into(), default: "220".into() });
        assert_eq!(p[1].name, "FAN");
        assert_eq!(p[2], MacroParam { name: "X".into(), default: "".into() });
    }
    #[test]
    fn creality_error() {
        assert_eq!(clean(r#"!! {"code":"key95","msg":"Must home axis first", "values":[1.0]}"#), "Must home axis first");
        assert_eq!(clean("// hello"), "hello");
    }
    #[test]
    fn k1_mapping() {
        let raw = json!({"webhooks":{"state":"ready"},"print_stats":{"state":"printing","filename":"a.gcode","print_duration":600.0,"filament_used":1234.5,"info":{"current_layer":null,"total_layer":null}},
            "virtual_sdcard":{"progress":0.5,"file_position":600,"layer":12,"layer_count":100},
            "extruder":{"temperature":219.96,"target":220.0,"power":0.4},"heater_bed":{"temperature":60.0,"target":60.0},
            "output_pin fan0":{"value":0.43},"output_pin LED":{"value":1.0},"temperature_sensor chamber_temp":{"temperature":41.23},
            "gcode_move":{"gcode_position":[1.0,2.0,3.456,0.0],"speed_factor":1.2,"homing_origin":[0,0,-0.05,0]},"toolhead":{"homed_axes":"xyz"}});
        let mut fx = Fixed::default();
        fx.pins.insert("output_pin LED".into(), (1.0, true));
        let m = Meta { file: "a.gcode".into(), est: 1200.0, start: 100.0, end: 1100.0, ..Default::default() };
        let mut s = PrinterState::default();
        map(&raw, &fx, &m, &mut s);
        assert_eq!(s.status, Status::Printing);
        assert_eq!(s.job.progress, 0.5);
        assert_eq!((s.job.layer, s.job.layers), (Some(12), Some(100)));
        assert_eq!(s.job.remaining, Some(600.0));
        assert_eq!((s.heaters[0].kind, s.heaters[1].kind), ("nozzle", "bed"));
        assert_eq!(s.fans[0].name, "Part fan");
        assert_eq!(s.lights.len(), 1);
        assert_eq!(s.sensors[0].name, "Chamber");
        assert_eq!(s.z_offset, -0.05);
    }
}

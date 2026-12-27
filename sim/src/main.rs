// SPDX-License-Identifier: AGPL-3.0-or-later
//! Stand-in printers for testing. Nothing here ever talks to real hardware.
//!   7125+BASE Klipper/Moonraker (behaves like a Creality K1), 8883+BASE Bambu MQTT, 990+BASE FTPS,
//!   5000+BASE OctoPrint, 8443+BASE Telegram
#![allow(deprecated)]
use std::sync::atomic::Ordering::SeqCst;
use anyhow::Result;
use axum::{Json, Router, body::Body, extract::{Multipart, Path, Query, State, WebSocketUpgrade, ws::Message}, http::StatusCode, response::{IntoResponse, Response}, routing::{any, get, post}};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{collections::{BTreeMap, HashMap}, sync::Arc, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, sync::broadcast};

const BASE: u16 = 10000;

#[derive(Clone, Copy, PartialEq, Debug)]
enum St { Standby, Printing, Paused, Complete, Cancelled }

struct M {
    st: St, file: String, prog: f64, dur: f64, len: f64,
    nozzle: (f64, f64), bed: (f64, f64), chamber: f64,
    pins: BTreeMap<String, f64>, light: bool, pos: [f64; 3], homed: bool, rel: bool,
    speed: f64, flow: f64, zo: f64, excluded: Vec<String>, level: u8, fail: bool, deaf: bool, refuse: bool, shutdown: bool,
    files: HashMap<String, Vec<u8>>, history: Vec<Value>, started: f64, log: Vec<String>, hot_wait: bool,
}
impl M {
    fn new() -> Self {
        Self { st: St::Standby, file: String::new(), prog: 0.0, dur: 0.0, len: std::env::var("SIM_PRINT_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60.0),
            nozzle: (24.0, 0.0), bed: (23.0, 0.0), chamber: 25.0, pins: [("fan0", 0.0), ("fan1", 0.0), ("fan2", 0.0), ("LED", 1.0)].map(|(k, v)| (k.to_owned(), v)).into(),
            light: true, pos: [0.0; 3], homed: false, rel: false, speed: 1.0, flow: 1.0, zo: 0.0, excluded: vec![], level: 2, fail: false, deaf: false, refuse: false, shutdown: false,
            files: HashMap::new(), history: vec![], started: 0.0, log: vec![], hot_wait: false }
    }
    fn begin(&mut self, f: &str) {
        self.st = St::Printing; self.file = f.into(); self.prog = 0.0; self.dur = 0.0; self.nozzle.1 = 220.0; self.bed.1 = 60.0; self.homed = true; self.excluded.clear(); self.started = now(); self.hot_wait = true;
        self.pins.insert("fan0".into(), 0.8);
        self.history.push(json!({"job_id":format!("{:06}", self.history.len()+1),"filename":f,"status":"in_progress","start_time":self.started,"end_time":null,"print_duration":0.0,"filament_used":0.0,"metadata":{"filament_weight_total":24.8,"filament_total":8300.0}}));
    }
    fn end(&mut self, st: St) {
        self.st = st; self.nozzle.1 = 0.0; self.bed.1 = 0.0; self.pins.insert("fan0".into(), 0.0);
        let (d, p) = (self.dur, self.prog);
        if let Some(h) = self.history.last_mut() { h["status"] = json!(if st == St::Complete { "completed" } else { "cancelled" }); h["end_time"] = json!(now()); h["print_duration"] = json!(d); h["filament_used"] = json!(8300.0 * p); }
    }
    fn tick(&mut self, dt: f64) {
        for t in [&mut self.nozzle, &mut self.bed] { let goal = if t.1 > 0.0 { t.1 } else { 23.0 }; t.0 += (goal - t.0) * (dt * 0.5).min(1.0); }
        self.chamber += ((25.0 + self.bed.0 * 0.2) - self.chamber) * dt * 0.05;
        if self.st == St::Printing {
            if self.hot_wait && self.nozzle.0 < self.nozzle.1 - 3.0 { return }
            self.hot_wait = false;
            self.dur += dt; self.prog = (self.prog + dt / self.len * self.speed).min(1.0);
            let a = self.dur * 2.0;
            self.pos = [110.0 + 30.0 * a.cos(), 110.0 + 30.0 * a.sin(), 0.2 + self.layer() as f64 * 0.2];
            if self.prog >= 1.0 { self.end(St::Complete) }
        }
    }
    fn layer(&self) -> u32 { (self.prog * 100.0) as u32 }
    fn gcode(&mut self, g: &str) -> Result<Vec<String>, String> {
        let mut out = vec![];
        for l in g.lines().map(str::trim).filter(|l| !l.is_empty()) {
            self.log.push(l.to_owned());
            let w: Vec<&str> = l.split_whitespace().collect();
            let kv: HashMap<String, &str> = w[1..].iter().filter_map(|x| x.split_once('=')).map(|(k, v)| (k.to_uppercase(), v.trim_matches('"'))).collect();
            let val = |c: char| w[1..].iter().find(|x| x.to_uppercase().starts_with(c)).and_then(|x| x[1..].parse::<f64>().ok());
            match w[0].to_uppercase().as_str() {
                "G28" => { self.homed = true; self.pos = [110.0, 110.0, 10.0] }
                "G90" => self.rel = false, "G91" => self.rel = true,
                "G1" | "G0" => for (i, c) in ['X', 'Y', 'Z'].into_iter().enumerate() { if let Some(v) = val(c) {
                    if !self.homed { return Err(r#"{"code":"key95","msg":"Must home axis first", "values":[0,0,0]}"#.into()) }
                    if self.rel { self.pos[i] += v } else { self.pos[i] = v }
                } },
                "SET_HEATER_TEMPERATURE" => { let t = kv.get("TARGET").and_then(|v| v.parse().ok()).unwrap_or(0.0); if kv.get("HEATER") == Some(&"heater_bed") { self.bed.1 = t } else { self.nozzle.1 = t } }
                "M104" => self.nozzle.1 = val('S').unwrap_or(0.0), "M140" => self.bed.1 = val('S').unwrap_or(0.0),
                "TURN_OFF_HEATERS" => { self.nozzle.1 = 0.0; self.bed.1 = 0.0 }
                "SET_PIN" => { let p = kv["PIN"]; let v: f64 = kv["VALUE"].parse().unwrap_or(0.0); self.pins.insert(p.into(), if p == "LED" { v } else { v / 255.0 }); }
                "M106" => { let n = val('P').unwrap_or(1.0) as u8 - 1; self.pins.insert(format!("fan{n}"), val('S').unwrap_or(255.0) / 255.0); }
                "M220" => self.speed = val('S').unwrap_or(100.0) / 100.0, "M221" => self.flow = val('S').unwrap_or(100.0) / 100.0,
                "SET_GCODE_OFFSET" => self.zo += kv.get("Z_ADJUST").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0),
                "EXCLUDE_OBJECT" => self.excluded.push(kv["NAME"].to_owned()),
                "SAVE_GCODE_STATE" | "RESTORE_GCODE_STATE" | "M83" | "M82" | "M84" | "M211" | "M1002" | "BED_MESH_CALIBRATE" | "BED_MESH_CLEAR" | "PID_HOTEND" | "BEEP" => {}
                "M112" => self.shutdown = true,
                x => return Err(format!("Unknown command:\"{x}\"")),
            }
            if w[0] == "RESTORE_GCODE_STATE" { self.rel = false }
            out.push("ok".into());
        }
        Ok(out)
    }
}
fn now() -> f64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() }

type Sh = Arc<S>;
struct S { m: Mutex<M>, tx: broadcast::Sender<Value>, requests: Mutex<Vec<String>>, cams: std::sync::atomic::AtomicUsize }

fn frame(m: &M, t: f64) -> Vec<u8> {
    let (w, h) = (640usize, 360usize);
    let mut px = vec![0u8; w * h * 3];
    let lit = if m.pins["LED"] > 0.0 && m.light { 1.0 } else { 0.35 };
    let mut rect = |x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3]| for y in y0.max(0)..y1.min(h as i32) { for x in x0.max(0)..x1.min(w as i32) { let i = (y as usize * w + x as usize) * 3; for k in 0..3 { px[i + k] = (c[k] as f64 * lit) as u8 } } };
    rect(0, 0, 640, 360, [52, 56, 62]);
    rect(40, 0, 52, 360, [90, 94, 100]); rect(588, 0, 600, 360, [90, 94, 100]);
    rect(110, 300, 530, 316, [28, 30, 33]);
    let top = 300 - (m.prog * 170.0) as i32;
    if m.prog > 0.0 { rect(250, top, 390, 300, [214, 98, 42]); let mut y = 298; while y > top { rect(250, y, 390, y + 1, [180, 78, 30]); y -= 5 } }
    if m.fail && m.prog > 0.1 { for k in 0..260i32 { let a = k as f64 * 0.7; let (x, y) = (320.0 + 120.0 * (a * 0.31).sin() + 30.0 * (a * 1.7).cos(), top as f64 + 40.0 * (a * 0.53).cos()); rect(x as i32, y as i32, x as i32 + 9, y as i32 + 2, [224, 110, 50]) } }
    let nx = if m.st == St::Printing { 320 + (60.0 * (t * 3.0).sin()) as i32 } else { 160 };
    rect(40, top - 62, 600, top - 54, [130, 134, 140]);
    rect(nx - 24, top - 76, nx + 24, top - 16, [36, 38, 42]); rect(nx - 5, top - 16, nx + 5, top - 3, [190, 160, 80]);
    let mut o = vec![];
    jpeg_encoder::Encoder::new(&mut o, 82).encode(&px, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
    o
}

// ---- Moonraker ----
fn objects(m: &M) -> Value {
    let on = m.st == St::Printing || m.st == St::Paused;
    json!({
        "webhooks":{"state":if m.shutdown {"shutdown"} else {"ready"},"state_message":"Printer is ready"},
        "print_stats":{"state":format!("{:?}", m.st).to_lowercase(),"filename":m.file,"print_duration":m.dur,"total_duration":m.dur,"filament_used":8300.0*m.prog,"message":"","info":{"total_layer":null,"current_layer":null}},
        "virtual_sdcard":{"progress":m.prog,"file_position":(m.prog*1000.0) as i64,"layer":if on {m.layer()} else {0},"layer_count":if on {100} else {0}},
        "display_status":{"progress":m.prog,"message":null},"idle_timeout":{"state":if m.st==St::Printing {"Printing"} else {"Ready"}},
        "gcode_move":{"speed_factor":m.speed,"extrude_factor":m.flow,"homing_origin":[0.0,0.0,m.zo,0.0],"gcode_position":[m.pos[0],m.pos[1],m.pos[2],0.0]},
        "toolhead":{"homed_axes":if m.homed {"xyz"} else {""},"axis_minimum":[0,0,0,0],"axis_maximum":[220,220,250,0],"extruder":"extruder"},
        "extruder":{"temperature":m.nozzle.0,"target":m.nozzle.1,"power":if m.nozzle.1>0.0 {0.4} else {0.0}},"heater_bed":{"temperature":m.bed.0,"target":m.bed.1,"power":if m.bed.1>0.0 {0.3} else {0.0}},
        "temperature_sensor chamber_temp":{"temperature":m.chamber},"temperature_sensor mcu_temp":{"temperature":48.2},"heater_fan hotend_fan":{"speed":if m.nozzle.0>50.0 {1.0} else {0.0}},
        "output_pin fan0":{"value":m.pins["fan0"]},"output_pin fan1":{"value":m.pins["fan1"]},"output_pin fan2":{"value":m.pins["fan2"]},"output_pin LED":{"value":m.pins["LED"]},
        "filament_switch_sensor filament_sensor":{"filament_detected":true,"enabled":true},
        "exclude_object":{"objects":if on {json!([{"name":"bracket_left"},{"name":"bracket_right"},{"name":"clip"}])} else {json!([])},"excluded_objects":m.excluded,"current_object":if on {json!("bracket_left")} else {Value::Null}},
        "bed_mesh":{"profile_name":"default","mesh_min":[10.0,10.0],"mesh_max":[210.0,210.0],"probed_matrix":(0..7).map(|y| (0..7).map(|x| ((x as f64-3.0)*0.031+((y*x) as f64*0.4).sin()*0.06-0.02*y as f64)).collect::<Vec<f64>>()).collect::<Vec<_>>()},
    })
}
async fn mk_ws(State(s): State<Sh>, up: WebSocketUpgrade) -> Response {
    up.on_upgrade(move |ws| async move {
        let (mut out, mut inp) = ws.split();
        let mut rx = s.tx.subscribe();
        let mut last = json!({});
        let mut subbed = false;
        let mut t = tokio::time::interval(Duration::from_millis(250));
        loop {
            let deaf = s.m.lock().deaf; // everything waits in the pipe, both ways
            tokio::select! {
                Ok(v) = rx.recv(), if !deaf => if out.send(Message::text(v.to_string())).await.is_err() { return },
                _ = t.tick() => {
                    if deaf || !subbed { continue }
                    let o = objects(&s.m.lock());
                    let mut d = serde_json::Map::new();
                    for (k, v) in o.as_object().unwrap() { if last[k] != *v { d.insert(k.clone(), v.clone()); } }
                    last = o;
                    if !d.is_empty() && out.send(Message::text(json!({"jsonrpc":"2.0","method":"notify_status_update","params":[d,0.0]}).to_string())).await.is_err() { return }
                }
                m = inp.next(), if !deaf => {
                    let Some(Ok(m)) = m else { return };
                    let Message::Text(m) = m else { continue };
                    let v: Value = serde_json::from_str(m.as_str()).unwrap();
                    let method = v["method"].as_str().unwrap_or("").to_owned();
                    s.requests.lock().push(method.clone());
                    if method == "printer.objects.subscribe" { subbed = true; last = objects(&s.m.lock()); }
                    let r = rpc(&s, &method, &v["params"]);
                    let o = match r { Ok(r) => json!({"jsonrpc":"2.0","id":v["id"],"result":r}), Err(e) => json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":400,"message":e}}) };
                    if out.send(Message::text(o.to_string())).await.is_err() { return }
                }
            }
        }
    })
}
fn note(s: &S, k: &str) { let _ = s.tx.send(json!({"jsonrpc":"2.0","method":k,"params":[{}]})); }
fn rpc(s: &S, m: &str, p: &Value) -> Result<Value, String> {
    let mut g = s.m.lock();
    Ok(match m {
        "server.info" => json!({"klippy_state":if g.shutdown {"shutdown"} else {"ready"},"klippy_connected":true}),
        "printer.info" => json!({"state_message":"Shutdown due to M112 command","state":"shutdown"}),
        "printer.objects.list" => { let mut l: Vec<String> = objects(&g).as_object().unwrap().keys().cloned().collect(); l.extend(["gcode_macro PID_HOTEND", "gcode_macro BEEP", "gcode_macro _HIDDEN", "gcode_macro M900", "configfile"].map(String::from)); json!({"objects":l}) }
        "printer.objects.query" => json!({"status":{"configfile":{"settings":{
            "extruder":{"max_temp":370.0,"nozzle_diameter":0.4},"heater_bed":{"max_temp":120.0},"output_pin fan0":{"pwm":true,"scale":255.0},"output_pin fan1":{"pwm":true,"scale":255.0},"output_pin fan2":{"pwm":true,"scale":255.0},"output_pin led":{"pwm":true,"scale":1.0},
            "gcode_macro pid_hotend":{"gcode":"PID_CALIBRATE HEATER=extruder TARGET={params.TEMP|default(230)|int}","description":"Tune the nozzle heater"},"gcode_macro beep":{"gcode":"X"},"gcode_macro _hidden":{"gcode":"X"},"gcode_macro m900":{"gcode":"X"}}}}}),
        "printer.objects.subscribe" => json!({"status":objects(&g)}),
        "server.webcams.list" => json!({"webcams":[{"name":"cam","enabled":true,"stream_url":format!("http://127.0.0.1:{}/webcam/?action=stream", 7125+BASE)}]}),
        "server.files.metadata" => json!({"estimated_time":g.len,"gcode_start_byte":0,"gcode_end_byte":1000,"layer_count":100,"layer_height":0.2,"first_layer_height":0.2,"filament_weight_total":24.8,"thumbnails":[]}),
        "server.files.list" => if p["root"] == "timelapse" { json!([]) } else if p["root"] == "config" { json!([{"path":"printer.cfg","size":40,"modified":1.0},{"path":"macros/start.cfg","size":20,"modified":1.0},{"path":"old.tar.gz","size":9,"modified":1.0}]) } else { Value::Array(g.files.iter().map(|(k, v)| json!({"path":k,"size":v.len(),"modified":1.0})).collect()) },
        "server.history.list" => json!({"jobs":g.history.iter().rev().collect::<Vec<_>>()}),
        "printer.gcode.script" => { let r = g.gcode(p["script"].as_str().unwrap_or("")); drop(g); if let Err(e) = &r { let _ = s.tx.send(json!({"jsonrpc":"2.0","method":"notify_gcode_response","params":[format!("!! {e}")]})); } r.map(|_| json!("ok"))? }
        "printer.print.pause" => { g.st = St::Paused; json!("ok") }
        "printer.print.resume" => { g.st = St::Printing; json!("ok") }
        "printer.print.cancel" => { g.end(St::Cancelled); drop(g); note(s, "notify_history_changed"); json!("ok") }
        "printer.print.start" => { let f = p["filename"].as_str().unwrap_or("").to_owned(); g.begin(&f); drop(g); note(s, "notify_history_changed"); json!("ok") }
        "printer.emergency_stop" => { g.shutdown = true; g.st = St::Standby; drop(g); note(s, "notify_klippy_shutdown"); json!("ok") }
        "printer.firmware_restart" | "printer.restart" => { g.shutdown = false; drop(g); note(s, "notify_klippy_ready"); json!("ok") }
        _ => json!({}),
    })
}
async fn mk_upload(State(s): State<Sh>, mut m: Multipart) -> Json<Value> {
    let (mut name, mut data, mut print) = (String::new(), vec![], false);
    while let Some(f) = m.next_field().await.unwrap() {
        match f.name() { Some("print") => print = f.text().await.unwrap() == "true", Some("file") => { name = f.file_name().unwrap_or("").into(); data = f.bytes().await.unwrap().to_vec() } _ => {} }
    }
    { let mut g = s.m.lock(); g.files.insert(name.clone(), data); print &= !g.refuse; if print { g.begin(&name) } }
    if print { note(&s, "notify_history_changed") }
    // Uploads are the one answer Moonraker does not wrap in "result".
    Json(json!({"item":{"path":name},"print_started":print,"print_queued":false}))
}
async fn cam(State(s): State<Sh>, Query(q): Query<HashMap<String, String>>) -> Response {
    let t0 = Instant::now();
    if q.get("action").is_some_and(|a| a == "snapshot") { let j = frame(&s.m.lock(), now() % 1000.0); return ([("content-type", "image/jpeg")], j).into_response() }
    s.cams.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    struct Gone(Sh);
    impl Drop for Gone { fn drop(&mut self) { self.0.cams.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }
    let g = Gone(s.clone());
    let st = futures_util::stream::unfold(g, move |g| async move {
        tokio::time::sleep(Duration::from_millis(66)).await;
        let j = frame(&g.0.m.lock(), t0.elapsed().as_secs_f64());
        let mut b = format!("--fb\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", j.len()).into_bytes();
        b.extend(j); b.extend(b"\r\n");
        Some((Ok::<_, std::io::Error>(b), g))
    });
    Response::builder().header("content-type", "multipart/x-mixed-replace;boundary=fb").body(Body::from_stream(st)).unwrap()
}
async fn cfg_file(State(s): State<Sh>, Path(p): Path<String>) -> String { format!("[{p}]\nversion: {}\n", s.m.lock().zo) }
/// Test controls: read or change the pretend printer.
async fn ctl(State(s): State<Sh>, Json(v): Json<Value>) -> Json<Value> {
    let mut g = s.m.lock();
    if let Some(f) = v["fail"].as_bool() { g.fail = f }
    if let Some(l) = v["len"].as_f64() { g.len = l }
    // A connection that looks open but carries nothing, and a printer that will not start.
    if let Some(d) = v["deaf"].as_bool() { g.deaf = d }
    if let Some(r) = v["refuse"].as_bool() { g.refuse = r }
    Json(json!({"st":format!("{:?}", g.st),"file":g.file,"prog":g.prog,"nozzle":g.nozzle,"bed":g.bed,"pins":g.pins,"light":g.light,"pos":g.pos,"level":g.level,"log":g.log,"files":g.files.iter().map(|(k,v)| json!([k,v.len()])).collect::<Vec<_>>(),"cams":s.cams.load(std::sync::atomic::Ordering::SeqCst),"requests":s.requests.lock().len()}))
}

// ---- Bambu: MQTT over TLS with an access code, plus implicit FTPS ----
fn b_report(m: &M, dev: bool) -> Value {
    json!({"print":{"command":"push_status","gcode_state":match m.st { St::Standby => "IDLE", St::Printing => "RUNNING", St::Paused => "PAUSE", St::Complete => "FINISH", St::Cancelled => "FAILED" },
        "fun": if dev { "41C1FDFF" } else { "61C1FDFF" },
        "mc_percent":(m.prog*100.0) as i64,"mc_remaining_time":((1.0-m.prog)*m.len/60.0).ceil() as i64,"layer_num":m.layer(),"total_layer_num":100,"subtask_name":m.file,"gcode_start_time":(m.started as i64).to_string(),
        "nozzle_temper":m.nozzle.0,"nozzle_target_temper":m.nozzle.1,"bed_temper":m.bed.0,"bed_target_temper":m.bed.1,"spd_lvl":m.level,"spd_mag":([50,100,124,166][m.level as usize-1]),"wifi_signal":"-51dBm","print_error":0,"home_flag":if m.homed {7} else {0},
        "lights_report":[{"node":"chamber_light","mode":if m.light {"on"} else {"off"}}],"device":{"ctc":{"info":{"temp":m.chamber as i64}},"airduct":{"parts":[{"id":16,"state":(m.pins["fan0"]*100.0) as i64},{"id":32,"state":(m.pins["fan1"]*100.0) as i64},{"id":48,"state":(m.pins["fan2"]*100.0) as i64}]}},
        "ams":{"tray_now":if m.st==St::Printing {"1"} else {"255"},"ams":[{"id":"0","humidity_raw":"21","temp":"26.4","tray":[
            {"id":"0","tray_type":"PLA","tray_sub_brands":"PLA Basic","tray_color":"F7F7F7FF","remain":82},{"id":"1","tray_type":"PETG","tray_sub_brands":"PETG HF","tray_color":"D6622AFF","remain":47},
            {"id":"2","tray_type":"PET-CF","tray_color":"2B2B2BFF","remain":15},{"id":"3"}]}]},"hms":[]}})
}
fn b_command(s: &S, v: &Value, dev: bool) -> Option<Value> {
    let (ns, c) = v.as_object()?.iter().next()?;
    let cmd = c["command"].as_str().unwrap_or("").to_owned();
    s.requests.lock().push(cmd.clone());
    if ns == "pushing" { return None }
    if ns == "print" && !dev { return Some(json!({"print":{"command":cmd,"sequence_id":c["sequence_id"],"result":"failed","reason":"mqtt message verify failed","err_code":84033543}})) }
    let mut m = s.m.lock();
    match cmd.as_str() {
        "pause" => m.st = St::Paused, "resume" => m.st = St::Printing, "stop" => m.end(St::Cancelled),
        "print_speed" => m.level = c["param"].as_str().and_then(|x| x.parse().ok()).unwrap_or(2),
        "gcode_line" => { let _ = m.gcode(c["param"].as_str().unwrap_or("")); }
        "ledctrl" => m.light = c["led_mode"] == "on",
        "project_file" => { let f = c["url"].as_str().unwrap_or("").trim_start_matches("ftp://").to_owned(); if !m.files.contains_key(&f) { return Some(json!({"print":{"command":cmd,"sequence_id":c["sequence_id"],"result":"failed","reason":"file not found"}})) } let n = c["subtask_name"].as_str().unwrap_or("").to_owned(); m.begin(&n) }
        _ => return Some(json!({"print":{"command":cmd,"sequence_id":c["sequence_id"],"result":"failed","reason":"unknown command"}})),
    }
    Some(json!({"print":{"command":cmd,"sequence_id":c["sequence_id"],"result":"success"}}))
}
async fn bambu(s: Sh, tls: tokio_rustls::TlsAcceptor, port: u16, dev: Arc<std::sync::atomic::AtomicBool>) -> Result<()> {
    use rumqttc::mqttbytes::v4::*;
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    loop {
        let (c, _) = l.accept().await?;
        let (s, tls, dev) = (s.clone(), tls.clone(), dev.clone());
        tokio::spawn(async move {
            let mut c = tls.accept(c).await?;
            let mut b = bytes::BytesMut::new();
            let mut t = tokio::time::interval(Duration::from_secs(1));
            let mut topic = None::<String>;
            loop {
                let mut o = bytes::BytesMut::new();
                tokio::select! {
                    n = c.read_buf(&mut b) => { if n? == 0 { break } }
                    _ = t.tick() => if let Some(tp) = &topic { let r = b_report(&s.m.lock(), dev.load(std::sync::atomic::Ordering::Relaxed)); Publish::new(tp, rumqttc::QoS::AtMostOnce, r.to_string()).write(&mut o).unwrap(); }
                }
                while let Ok(p) = Packet::read(&mut b, 1 << 20) {
                    match p {
                        Packet::Connect(x) => { let ok = x.login.is_some_and(|l| l.username == "bblp" && l.password == "12345678"); ConnAck::new(if ok { ConnectReturnCode::Success } else { ConnectReturnCode::BadUserNamePassword }, false).write(&mut o).unwrap(); if !ok { c.write_all(&o).await?; return Ok(()) } }
                        Packet::Subscribe(x) => { topic = Some(x.filters[0].path.clone()); SubAck::new(x.pkid, vec![SubscribeReasonCode::Success(rumqttc::QoS::AtMostOnce)]).write(&mut o).unwrap(); }
                        Packet::Publish(x) => {
                            if x.qos == rumqttc::QoS::AtLeastOnce { PubAck::new(x.pkid).write(&mut o).unwrap(); }
                            if let (Some(r), Some(tp)) = (serde_json::from_slice(&x.payload).ok().and_then(|v| b_command(&s, &v, dev.load(std::sync::atomic::Ordering::Relaxed))), &topic) { Publish::new(tp, rumqttc::QoS::AtMostOnce, r.to_string()).write(&mut o).unwrap(); }
                        }
                        Packet::PingReq => { PingResp.write(&mut o).unwrap(); }
                        _ => {}
                    }
                }
                if !o.is_empty() { c.write_all(&o).await?; c.flush().await?; }
            }
            Ok::<_, anyhow::Error>(())
        });
    }
}
async fn ftps(s: Sh, tls: tokio_rustls::TlsAcceptor, port: u16) -> Result<()> {
    let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    loop {
        let (c, _) = l.accept().await?;
        let (s, tls) = (s.clone(), tls.clone());
        tokio::spawn(async move {
            let mut c = BufReader::new(tls.accept(c).await?);
            c.write_all(b"220 ready\r\n").await?;
            let mut data = None;
            loop {
                let mut l = String::new();
                if c.read_line(&mut l).await? == 0 { return Ok(()) }
                let (k, a) = l.trim().split_once(' ').unwrap_or((l.trim(), ""));
                let r = match k {
                    "USER" => "331 password".into(), "PASS" if a == "12345678" => "230 in".into(), "PASS" => "530 no".into(),
                    "PASV" => { let d = tokio::net::TcpListener::bind("127.0.0.1:0").await?; let p = d.local_addr()?.port(); data = Some(d); format!("227 Entering Passive Mode (0,0,0,0,{},{})", p >> 8, p & 255) }
                    "STOR" => {
                        c.write_all(b"150 go\r\n").await?;
                        c.flush().await?;
                        let (d, _) = data.take().unwrap().accept().await?;
                        let mut d = tls.accept(d).await?;
                        // Real printers insist that the data channel resumes the control session.
                        let resumed = d.get_ref().1.handshake_kind() == Some(rustls::HandshakeKind::Resumed);
                        let mut b = vec![];
                        let _ = d.read_to_end(&mut b).await;
                        if resumed { s.m.lock().files.insert(a.into(), b); "226 done".into() } else { "522 session reuse required".to_owned() }
                    }
                    _ => "200 ok".to_owned(),
                };
                c.write_all(format!("{r}\r\n").as_bytes()).await?;
                c.flush().await?;
            }
            #[allow(unreachable_code)]
            Ok::<_, anyhow::Error>(())
        });
    }
}

// ---- OctoPrint ----
async fn op_printer(State(s): State<Sh>) -> Json<Value> {
    let m = s.m.lock();
    Json(json!({"state":{"text":"Operational","flags":{"operational":true,"printing":m.st==St::Printing,"paused":m.st==St::Paused,"error":false}},"temperature":{"tool0":{"actual":m.nozzle.0,"target":m.nozzle.1},"bed":{"actual":m.bed.0,"target":m.bed.1}}}))
}
async fn op_job(State(s): State<Sh>) -> Json<Value> { let m = s.m.lock(); Json(json!({"job":{"file":{"name":m.file},"filament":{"tool0":{"length":8300.0}}},"progress":{"completion":m.prog*100.0,"printTime":m.dur,"printTimeLeft":(1.0-m.prog)*m.len}})) }
async fn op_job_cmd(State(s): State<Sh>, Json(v): Json<Value>) -> StatusCode { let mut m = s.m.lock(); match (v["command"].as_str(), v["action"].as_str()) { (Some("cancel"), _) => m.end(St::Cancelled), (_, Some("pause")) => m.st = St::Paused, (_, Some("resume")) => m.st = St::Printing, _ => return StatusCode::BAD_REQUEST } StatusCode::NO_CONTENT }
async fn op_cmd(State(s): State<Sh>, Path(p): Path<String>, Json(v): Json<Value>) -> StatusCode {
    let mut m = s.m.lock();
    match (p.as_str(), v["command"].as_str()) {
        ("command", _) => for g in v["commands"].as_array().into_iter().flatten() { let _ = m.gcode(g.as_str().unwrap_or("")); },
        ("tool", Some("target")) => m.nozzle.1 = v["targets"]["tool0"].as_f64().unwrap_or(0.0), ("bed", Some("target")) => m.bed.1 = v["target"].as_f64().unwrap_or(0.0),
        ("printhead", Some("home")) => m.homed = true, ("printhead", Some("jog")) => for (i, a) in ["x", "y", "z"].iter().enumerate() { m.pos[i] += v[*a].as_f64().unwrap_or(0.0) },
        _ => {}
    }
    StatusCode::NO_CONTENT
}
async fn op_upload(State(s): State<Sh>, mut mp: Multipart) -> StatusCode {
    let (mut name, mut data, mut print) = (String::new(), vec![], false);
    while let Some(f) = mp.next_field().await.unwrap() { match f.name() { Some("print") => print = f.text().await.unwrap() == "true", Some("file") => { name = f.file_name().unwrap_or("").into(); data = f.bytes().await.unwrap().to_vec() } _ => {} } }
    let mut m = s.m.lock(); m.files.insert(name.clone(), data); if print { m.begin(&name) }
    StatusCode::CREATED
}

fn sim() -> Sh {
    let s = Arc::new(S { m: Mutex::new(M::new()), tx: broadcast::channel(64).0, requests: Default::default(), cams: Default::default() });
    let x = s.clone();
    tokio::spawn(async move { loop { tokio::time::sleep(Duration::from_millis(200)).await; let ended = { let mut m = x.m.lock(); let a = m.st; m.tick(0.2); a == St::Printing && m.st == St::Complete }; if ended { note(&x, "notify_history_changed") } } });
    s
}
async fn http(port: u16, r: Router) -> Result<()> { axum::serve(tokio::net::TcpListener::bind(("127.0.0.1", port)).await?, r.layer(axum::extract::DefaultBodyLimit::disable())).await?; Ok(()) }

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let (k, b, o) = (sim(), sim(), sim());
    let plug = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let word = |b: bool| if b { "on" } else { "off" };
    let mk = Router::new().route("/websocket", any(mk_ws)).route("/server/files/upload", post(mk_upload)).route("/webcam/", get(cam)).route("/ctl", post(ctl)).route("/printer/emergency_stop", post(|State(s): State<Sh>| async move { Json(json!({"result": rpc(&s, "printer.emergency_stop", &Value::Null).ok()})) })).route("/server/files/config/{*p}", get(cfg_file))
        .route("/machine/device_power/device", { let (a, c) = (plug.clone(), plug.clone());
            get(move |Query(q): Query<HashMap<String, String>>| async move { Json(json!({"result":{q["device"].clone():word(a.load(SeqCst))}})) })
            .post(move |Query(q): Query<HashMap<String, String>>| async move { c.store(q["action"] == "on", SeqCst); Json(json!({"result":{q["device"].clone():q["action"]}})) }) })
        .route("/printer/info", get(|| async { Json(json!({"result":{"state":"ready","hostname":"sim-k1","state_message":"Printer is ready"}})) })).with_state(k);
    let op = Router::new().route("/api/printer", get(op_printer)).route("/api/job", get(op_job).post(op_job_cmd)).route("/api/printer/{x}", post(op_cmd)).route("/api/files/local", post(op_upload)).route("/webcam/", get(cam)).route("/ctl", post(ctl))
        .route("/api/version", get(|| async { Json(json!({"text":"OctoPrint sim"})) })).with_state(o);
    let dev = Arc::new(std::sync::atomic::AtomicBool::new(std::env::var("SIM_DEV_MODE").is_ok_and(|v| v == "1")));
    let d2 = dev.clone();
    let bctl = Router::new().route("/ctl", post(ctl)).with_state(b.clone())
        .route("/dev/{on}", post(move |Path(x): Path<u8>| async move { d2.store(x == 1, std::sync::atomic::Ordering::Relaxed); "ok" }));
    let seen: Arc<Mutex<Vec<Value>>> = Default::default();
    let inbox: Arc<Mutex<Vec<Value>>> = Default::default(); // Telegram updates and Discord messages waiting to be read
    async fn body(q: axum::extract::Request) -> Value {
        use axum::extract::FromRequest;
        let h = q.headers().clone();
        let mut v = json!({});
        for k in ["authorization", "x-gotify-key", "title", "message", "filename", "content-encoding", "click"] { if let Some(x) = h.get(k) { v[k] = json!(String::from_utf8_lossy(x.as_bytes())) } }
        if h.get("content-type").is_some_and(|c| c.as_bytes().starts_with(b"multipart")) {
            let mut mp = Multipart::from_request(q, &()).await.unwrap();
            while let Some(f) = mp.next_field().await.unwrap() { let n = f.name().unwrap_or("").to_owned(); let pic = f.file_name().is_some(); let b = f.bytes().await.unwrap(); v[&n] = if pic { json!(b.len()) } else { json!(String::from_utf8_lossy(&b)) }; }
        } else {
            let b = axum::body::to_bytes(q.into_body(), 1 << 24).await.unwrap();
            v["body"] = serde_json::from_slice(&b).unwrap_or_else(|_| match std::str::from_utf8(&b) { Ok(t) => json!(t), _ => json!(b.to_vec()) });
        }
        v
    }
    let (s1, s2, s3, s4) = (seen.clone(), seen.clone(), seen.clone(), seen);
    let (i1, i2, i3) = (inbox.clone(), inbox.clone(), inbox);
    let tg = Router::new().route("/{bot}/{method}", post(move |Path((_, m)): Path<(String, String)>, q: axum::extract::Request| async move {
        let mut v = body(q).await;
        if m == "getUpdates" {
            let from = v["body"]["offset"].as_i64().unwrap_or(0);
            return Json(json!({"ok":true,"result":i1.lock().iter().filter(|u| u["update_id"].as_i64().is_some_and(|i| i >= from)).collect::<Vec<_>>()}));
        }
        if m == "getMe" { return Json(json!({"ok":true,"result":{"id":1,"is_bot":true,"username":"TestBay_bot"}})) }
        v["method"] = json!(m);
        s1.lock().push(v); Json(json!({"ok":true,"result":{}}))
    })).route("/seen", get(move || async move { Json(json!(*s2.lock())) }))
        .route("/say", post(move |Json(v): Json<Value>| async move { i2.lock().push(v); "ok" }))
        .route("/hook/{name}", post(move |Path(n): Path<String>, q: axum::extract::Request| async move { let mut v = body(q).await; v["hook"] = json!(n); s3.lock().push(v); Json(json!({})) }))
        .route("/api/v10/channels/{c}/messages", get(move |Query(q): Query<HashMap<String, String>>| async move {
            let id = |m: &Value| m["id"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let after: u64 = q.get("after").and_then(|a| a.parse().ok()).unwrap_or(0);
            Json(Value::Array(i3.lock().iter().filter(|m| id(m) > after).cloned().collect()))
        }).post(move |q: axum::extract::Request| async move { let mut v = body(q).await; v["hook"] = json!("discord"); s4.lock().push(v); Json(json!({"id":"1"})) }))
        // Smart plugs of three kinds, all the same switch.
        .route("/cm", { let p = plug.clone(); get(move |Query(q): Query<HashMap<String, String>>| async move { match q["cmnd"].as_str() { "Power On" => p.store(true, SeqCst), "Power Off" => p.store(false, SeqCst), _ => {} } Json(json!({"POWER":word(p.load(SeqCst)).to_uppercase()})) }) })
        .route("/rpc/Switch.Set", { let p = plug.clone(); post(move |Json(v): Json<Value>| async move { let was = p.swap(v["on"] == true, SeqCst); Json(json!({"was_on":was})) }) })
        .route("/rpc/Switch.GetStatus", { let p = plug.clone(); get(move || async move { Json(json!({"output":p.load(SeqCst)})) }) })
        .route("/api/states/{e}", { let p = plug.clone(); get(move || async move { Json(json!({"state":word(p.load(SeqCst))})) }) })
        .route("/api/services/switch/{what}", { let p = plug.clone(); post(move |Path(w): Path<String>| async move { p.store(w == "turn_on", SeqCst); Json(json!([])) }) });

    // One self-signed certificate named after the serial number, like the real printer.
    let key = rcgen::KeyPair::generate()?;
    let mut p = rcgen::CertificateParams::new(vec![])?;
    p.distinguished_name.push(rcgen::DnType::CommonName, "SIMP2S000000001");
    let cert = p.self_signed(&key)?;
    let cfg = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()))?;
    let tls = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    println!("simulators up");
    tokio::try_join!(http(7125 + BASE, mk), http(5000 + BASE, op), http(8443 + BASE, tg), http(8884 + BASE, bctl), bambu(b.clone(), tls.clone(), 8883 + BASE, dev), ftps(b, tls, 990 + BASE))?;
    Ok(())
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Printer-neutral state and commands. Every driver fills in the same shape,
//! and `caps` tells the page which controls to show.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Offline,
    Idle,
    Busy,
    Printing,
    Paused,
    Complete,
    Cancelled,
    Error,
}
impl Status {
    pub fn active(self) -> bool {
        matches!(self, Status::Printing | Status::Paused)
    }
    pub fn ready(self) -> bool {
        matches!(self, Status::Idle | Status::Complete | Status::Cancelled)
    }
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Job {
    pub file: String,
    pub progress: f64,
    pub layer: Option<u32>,
    pub layers: Option<u32>,
    pub elapsed: f64,
    pub remaining: Option<f64>,
    pub filament_mm: f64,
    pub weight_g: Option<f64>,
    pub thumb: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Heater {
    pub id: String,
    pub name: String,
    pub kind: &'static str, // nozzle | bed | chamber | other
    pub temp: f64,
    pub target: f64,
    pub max: f64,
    pub power: Option<f64>,
    pub settable: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Sensor {
    pub id: String,
    pub name: String,
    pub value: f64,
    pub unit: &'static str,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Fan {
    pub id: String,
    pub name: String,
    pub speed: f64, // 0..1
    pub settable: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Light {
    pub id: String,
    pub name: String,
    pub value: f64,
    pub dimmable: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Tray {
    pub id: String,
    pub material: String,
    pub color: String,
    pub remain: Option<i64>,
    pub active: bool,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Ams {
    pub id: String,
    pub name: String,
    pub humidity: Option<i64>,
    pub temp: Option<f64>,
    pub trays: Vec<Tray>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Problem {
    pub code: String,
    pub text: String,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct MacroParam {
    pub name: String,
    pub default: String,
}
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct MacroDef {
    pub name: String,
    pub desc: String,
    pub params: Vec<MacroParam>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Mesh {
    pub profile: String,
    pub min: [f64; 2],
    pub max: [f64; 2],
    pub z: Vec<Vec<f64>>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct FilamentSensor {
    pub name: String,
    pub detected: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Caps {
    pub control: bool,
    pub start: bool,
    pub motion: bool,
    pub temps: bool,
    pub gcode: bool,
    pub estop: bool,
    pub restart: bool,
    pub speed: bool,
    pub speed_levels: bool,
    pub flow: bool,
    pub z_offset: bool,
    pub macros: bool,
    pub mesh: bool,
    pub objects: bool,
    pub files: bool,
    pub ams: bool,
    pub extrude: bool,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct PrinterState {
    pub status: Status,
    pub message: String,
    pub route: String, // how we are connected, in words
    pub job: Job,
    pub heaters: Vec<Heater>,
    pub sensors: Vec<Sensor>,
    pub fans: Vec<Fan>,
    pub lights: Vec<Light>,
    pub pos: [f64; 3],
    pub homed: String,
    pub limits: Option<[f64; 6]>,
    pub speed: f64,
    pub speed_level: Option<u8>,
    pub flow: f64,
    pub z_offset: f64,
    pub ams: Vec<Ams>,
    pub problems: Vec<Problem>,
    pub macros: Vec<MacroDef>,
    pub mesh: Option<Mesh>,
    pub objects: Vec<String>,
    pub excluded: Vec<String>,
    pub current_object: Option<String>,
    pub filament: Vec<FilamentSensor>,
    pub caps: Caps,
    pub camera: bool,
    pub risk: Option<f64>, // failure detection, smoothed 0..1
    pub bed_clear: bool,
    pub nozzle: Option<f64>, // nozzle size in mm
    pub power: Option<bool>, // smart plug
    pub cooling_off: bool,   // turns off by itself once cool
    pub offline_since: Option<i64>,
    pub cut_print: bool,     // it was printing when we lost it
    pub last_shot: Option<i64>, // when the newest picture was taken, set while offline
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Cmd {
    Pause,
    Resume,
    Cancel,
    Estop,
    FirmwareRestart,
    HostRestart,
    Home { #[serde(default)] axes: String },
    Jog { axis: String, mm: f64, #[serde(default)] feed: Option<f64> },
    Temp { heater: String, target: f64 },
    HeatersOff,
    Fan { id: String, speed: f64 },
    Light { id: String, value: f64 },
    Speed { factor: f64 },
    SpeedLevel { level: u8 },
    Flow { factor: f64 },
    ZOffset { delta: f64 },
    Extrude { mm: f64, #[serde(default)] feed: Option<f64> },
    MotorsOff,
    Gcode { script: String },
    Macro { name: String, #[serde(default)] params: Map<String, Value> },
    ExcludeObject { name: String },
    MeshCalibrate,
    MeshClear,
    FilamentSensor { name: String, enabled: bool },
    Start { file: String },
    ClearProblems,
    /// Smart plug, handled outside the drivers. `when`: "now" cuts power whatever is happening, "cool" waits.
    Power { on: bool, #[serde(default)] when: String },
}
impl Cmd {
    pub fn name(&self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v["do"].as_str().map(str::to_owned)).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct StartOpts {
    #[serde(default)]
    pub plate: u32,
    #[serde(default)]
    pub ams_map: Vec<i32>,
    #[serde(default)]
    pub use_ams: bool,
    #[serde(default = "yes")]
    pub level: bool,
    #[serde(default = "yes")]
    pub flow_cali: bool,
    #[serde(default)]
    pub timelapse: bool,
}
fn yes() -> bool { true }

#[derive(Clone, Debug, Serialize, Default)]
pub struct RemoteFile {
    pub path: String,
    pub size: u64,
    pub modified: f64,
}

/// JSON merge patch (RFC 7396). Objects recurse, everything else is replaced.
pub fn diff(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    match (old, new) {
        (Value::Object(a), Value::Object(b)) => {
            let mut out = Map::new();
            for (k, v) in b {
                match a.get(k) {
                    Some(o) => {
                        if let Some(d) = diff(o, v) {
                            out.insert(k.clone(), d);
                        }
                    }
                    None => {
                        out.insert(k.clone(), v.clone());
                    }
                }
            }
            for k in a.keys() {
                if !b.contains_key(k) {
                    out.insert(k.clone(), Value::Null);
                }
            }
            if out.is_empty() { None } else { Some(Value::Object(out)) }
        }
        _ => Some(new.clone()),
    }
}

/// Merge partial update `src` into `dst`, objects recursively.
pub fn merge(dst: &mut Value, src: &Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(k) {
                    Some(e) if e.is_object() && v.is_object() => merge(e, v),
                    _ => {
                        d.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (d, s) => *d = s.clone(),
    }
}

pub fn r1(v: f64) -> f64 { (v * 10.0).round() / 10.0 }
pub fn r2(v: f64) -> f64 { (v * 100.0).round() / 100.0 }
pub fn r3(v: f64) -> f64 { (v * 1000.0).round() / 1000.0 }

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn patch_roundtrip() {
        let a = json!({"a":1,"b":{"c":2,"d":[1,2]},"gone":1});
        let b = json!({"a":1,"b":{"c":3,"d":[1,2]},"new":"x"});
        let d = diff(&a, &b).unwrap();
        assert_eq!(d, json!({"b":{"c":3},"new":"x","gone":null}));
        assert!(diff(&b, &b).is_none());
    }
    #[test]
    fn command_names() {
        let c: Cmd = serde_json::from_value(json!({"do":"jog","axis":"x","mm":10})).unwrap();
        assert_eq!(c.name(), "jog");
        assert!(serde_json::from_value::<Cmd>(json!({"do":"nope"})).is_err());
    }
}

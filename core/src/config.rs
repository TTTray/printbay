// SPDX-License-Identifier: AGPL-3.0-or-later
use serde::{Deserialize, Serialize};
use std::{net::IpAddr, path::PathBuf};

/// Process settings, from environment variables.
pub struct Env {
    pub data: PathBuf,
    pub listen: String,
    /// Address people open, e.g. https://print.example.com. Turns on passkeys and secure cookies.
    pub public_url: Option<url::Url>,
    pub trusted_proxies: Vec<IpAddr>,
    pub worker_url: Option<String>,
    pub worker_key: String,
    pub max_upload: usize,
    /// A folder of the owner's to work from, and what to call it.
    pub folder: Option<PathBuf>,
    pub folder_name: String,
}
impl Env {
    pub fn load() -> anyhow::Result<Self> {
        let v = |k: &str| std::env::var(k).ok().filter(|s| !s.trim().is_empty());
        Ok(Self {
            data: v("PB_DATA").unwrap_or_else(|| "./data".into()).into(),
            listen: v("PB_LISTEN").unwrap_or_else(|| "127.0.0.1:8090".into()),
            public_url: v("PB_PUBLIC_URL").map(|s| url::Url::parse(&s)).transpose()?,
            trusted_proxies: v("PB_TRUSTED_PROXIES")
                .map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect())
                .unwrap_or_default(),
            worker_url: v("PB_WORKER_URL").map(|s| s.trim_end_matches('/').to_owned()),
            worker_key: v("PB_WORKER_KEY").unwrap_or_default(),
            max_upload: v("PB_MAX_UPLOAD_MB").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1024) * 1024 * 1024,
            folder: v("PB_FOLDER").map(PathBuf::from),
            folder_name: v("PB_FOLDER_NAME").unwrap_or_else(|| "My folder".into()),
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Klipper,
    Bambu,
    Octoprint,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum BambuRoute {
    /// Direct when the printer accepts it, otherwise through the Bambu account.
    #[default]
    Auto,
    /// Only through the Bambu account. Works from any network.
    Cloud,
    /// Only directly. Needs Developer Mode for control.
    Direct,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PrinterCfg {
    pub id: String,
    pub name: String,
    pub model: String,
    pub kind: Kind,
    /// Host, host:port or URL. Optional for Bambu in cloud mode.
    pub address: String,
    /// Moonraker/OctoPrint API key or Bambu access code. Never sent to the browser.
    pub secret: String,
    pub serial: String,
    pub route: BambuRoute,
    /// Pinned certificate fingerprint of a Bambu printer, learned on first contact.
    pub cert: String,
    pub camera_url: String,
    pub rotate: u16,
    pub enabled: bool,
    pub timelapse: bool,
    pub detect: bool,
    pub detect_pause: bool,
    /// 0..1, higher alerts sooner.
    pub detect_sensitivity: f64,
    pub idle_heat_minutes: u32,
    pub idle_heat_off: bool,
    /// Average draw while printing, for the running cost.
    pub watts: f64,
    pub power: PowerCfg,
    /// Turn the plug off after a print, once the nozzle is cool.
    pub power_off_after: bool,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerCfg {
    /// tasmota, shelly, moonraker, homeassistant, or empty.
    pub kind: String,
    pub address: String,
    pub secret: String,
    pub device: String,
}
impl Default for PrinterCfg {
    fn default() -> Self {
        Self {
            id: String::new(), name: String::new(), model: String::new(), kind: Kind::Klipper,
            address: String::new(), secret: String::new(), serial: String::new(), route: BambuRoute::Auto,
            cert: String::new(), camera_url: String::new(), rotate: 0, enabled: true, timelapse: true,
            detect: true, detect_pause: false, detect_sensitivity: 0.5, idle_heat_minutes: 30, idle_heat_off: false, watts: 0.0, power: PowerCfg::default(), power_off_after: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertCfg {
    pub channels: Vec<Channel>,
    pub finished: bool,
    pub failed: bool,
    pub paused: bool,
    pub problems: bool,
    pub offline: bool,
    pub idle_heat: bool,
    pub login: bool,
    pub care: bool,
    /// Trouble found by the health checks, and when it is over.
    pub health: bool,
    /// A short report every morning.
    pub daily: bool,
}
/// One place alerts go. Which fields matter depends on the service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub id: String,
    pub kind: String,
    pub on: bool,
    pub url: String,
    pub token: String,
    pub to: String,
    pub user: String,
    /// Obey commands sent back (Telegram and Discord).
    pub commands: bool,
}
impl Default for AlertCfg {
    fn default() -> Self {
        Self { channels: vec![], finished: true, failed: true, paused: true,
            problems: true, offline: false, idle_heat: true, login: true, care: true, health: true, daily: true }
    }
}

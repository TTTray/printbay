// SPDX-License-Identifier: AGPL-3.0-or-later
pub mod bambu;
pub mod moonraker;
pub mod octoprint;

use crate::{app::{App, Printer}, config::*, model::*};
use anyhow::{Result, bail};
use std::{path::Path, sync::Arc};

pub struct PastJob {
    pub ext: String,
    pub file: String,
    pub status: String,
    pub started: i64,
    pub ended: Option<i64>,
    pub print_s: f64,
    pub filament_mm: f64,
    pub weight_g: f64,
    pub material: String,
}

#[async_trait::async_trait]
pub trait Driver: Send + Sync {
    /// Stay connected and keep the printer state current. Dropped when the printer is removed.
    async fn run(&self, app: Arc<App>, p: Arc<Printer>);
    fn caps(&self) -> Caps;
    async fn command(&self, p: &Printer, c: &Cmd) -> Result<()>;
    /// Send a file from the library, optionally starting it.
    async fn send_file(&self, p: &Printer, path: &Path, name: &str, start: bool, o: &StartOpts) -> Result<()>;
    /// True when this printer can print a file with this name.
    fn accepts(&self, name: &str) -> bool;

    async fn files(&self, _root: &str) -> Result<Vec<RemoteFile>> { bail!("This printer does not list its files.") }
    async fn delete(&self, _root: &str, _path: &str) -> Result<()> { bail!("Not supported on this printer.") }
    /// Read something from the printer: a file, picture or video.
    async fn fetch(&self, _path: &str, _range: Option<&str>) -> Result<reqwest::Response> { bail!("Not supported on this printer.") }
    /// Printers that keep their own print history. None: we record it ourselves.
    async fn history(&self) -> Option<Result<Vec<PastJob>>> { None }
}

pub fn build(c: &PrinterCfg) -> Arc<dyn Driver> {
    match c.kind {
        Kind::Klipper => Arc::new(moonraker::Moonraker::new(c)),
        Kind::Bambu => Arc::new(bambu::Bambu::new(c)),
        Kind::Octoprint => Arc::new(octoprint::OctoPrint::new(c)),
    }
}

pub fn base_url(addr: &str, port: u16) -> String {
    let a = addr.trim().trim_end_matches('/');
    if a.contains("://") {
        return a.to_owned();
    }
    let has_port = a.rsplit_once(':').is_some_and(|(h, p)| !h.contains(':') && p.parse::<u16>().is_ok());
    if has_port { format!("http://{a}") } else { format!("http://{a}:{port}") }
}

/// Values that end up inside G-code must stay on one line.
pub fn word(s: &str) -> Result<&str> {
    if s.is_empty() || s.len() > 200 || s.chars().any(|c| c.is_control() || matches!(c, ';' | '"')) {
        bail!("That name or value is not allowed here.");
    }
    Ok(s)
}
pub fn finite(v: f64, lo: f64, hi: f64) -> Result<f64> {
    if !v.is_finite() || v < lo || v > hi {
        bail!("Value must be between {lo} and {hi}.");
    }
    Ok(v)
}
pub fn axis(a: &str) -> Result<char> {
    match a.to_ascii_lowercase().as_str() {
        "x" => Ok('X'),
        "y" => Ok('Y'),
        "z" => Ok('Z'),
        _ => bail!("Unknown axis."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn urls() {
        assert_eq!(base_url("192.168.1.50", 7125), "http://192.168.1.50:7125");
        assert_eq!(base_url("k1.lan:80/", 7125), "http://k1.lan:80");
        assert_eq!(base_url("https://x.y/", 7125), "https://x.y");
    }
    #[test]
    fn injection() {
        assert!(word("A\nM112").is_err() && word("a;b").is_err() && word("PLA CF").is_ok());
        assert!(finite(f64::NAN, 0.0, 1.0).is_err());
    }
}

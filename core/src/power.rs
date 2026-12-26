// SPDX-License-Identifier: AGPL-3.0-or-later
//! Smart plugs. Turning a hot printer off stops its fans too, so that takes an explicit "now".
use crate::{alerts::{self, Kind}, app::{App, Printer}, config::{PowerCfg, PrinterCfg}, model::*};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::{sync::{Arc, atomic::Ordering}, time::Duration};

const COOL: f64 = 50.0;

fn base(p: &PowerCfg) -> String { crate::driver::base_url(&p.address, 80).trim_end_matches(":80").to_owned() }
async fn json_of(r: reqwest::RequestBuilder) -> Result<Value> {
    let r = r.timeout(Duration::from_secs(6)).send().await.map_err(|_| anyhow!("The smart plug did not answer."))?;
    if !r.status().is_success() { bail!("The smart plug refused ({}).", r.status().as_u16()) }
    r.json().await.map_err(|_| anyhow!("That address is not the kind of plug you picked."))
}
/// A saved password goes only to the place it was saved for. For a new address it has to be typed again.
pub fn keep_secret(new: &mut crate::config::PowerCfg, old: &crate::config::PowerCfg) {
    if new.secret.is_empty() && new.kind == old.kind && new.address.trim() == old.address.trim() { new.secret = old.secret.clone() }
}
/// Read the plug, or switch it when `on` is given. Returns whether it is on.
pub async fn plug(http: &reqwest::Client, c: &PrinterCfg, on: Option<bool>) -> Result<bool> {
    let p = &c.power;
    let word = |v: &Value| match v.as_str().map(|s| s.to_lowercase()) { Some(s) if s == "on" => Ok(true), Some(s) if s == "off" => Ok(false), _ => Err(anyhow!("The smart plug gave no usable answer.")) };
    match p.kind.as_str() {
        "tasmota" => {
            let mut q = vec![("cmnd", match on { None => "Power", Some(true) => "Power On", Some(false) => "Power Off" }.to_owned())];
            if !p.secret.is_empty() { q.extend([("user", "admin".to_owned()), ("password", p.secret.clone())]) }
            let v = json_of(http.get(format!("{}/cm", base(p))).query(&q)).await?;
            word(if v["POWER"].is_string() { &v["POWER"] } else { &v["POWER1"] })
        }
        "shelly" => {
            if let Some(on) = on { json_of(http.post(format!("{}/rpc/Switch.Set", base(p))).json(&json!({"id":0,"on":on}))).await?; }
            json_of(http.get(format!("{}/rpc/Switch.GetStatus?id=0", base(p)))).await?["output"].as_bool().ok_or_else(|| anyhow!("The smart plug gave no usable answer."))
        }
        "moonraker" => {
            let b = crate::driver::base_url(if p.address.is_empty() { &c.address } else { &p.address }, 7125);
            let u = format!("{b}/machine/device_power/device");
            let r = match on { None => http.get(u).query(&[("device", &p.device)]), Some(on) => http.post(u).query(&[("device", p.device.as_str()), ("action", if on { "on" } else { "off" })]) };
            // The printer's key goes only to the printer.
            let own = b == crate::driver::base_url(&c.address, 7125);
            word(&json_of(if c.secret.is_empty() || !own { r } else { r.header("X-Api-Key", &c.secret) }).await?["result"][&p.device])
        }
        "homeassistant" => {
            let b = crate::driver::base_url(&p.address, 8123);
            let kind = p.device.split('.').next().unwrap_or("switch");
            if !p.device.contains('.') || !p.device.chars().all(|c| c.is_ascii_alphanumeric() || "._".contains(c)) { bail!("Enter the plug's entity, like switch.k1.") }
            if let Some(on) = on { json_of(http.post(format!("{b}/api/services/{kind}/turn_{}", if on { "on" } else { "off" })).bearer_auth(&p.secret).json(&json!({"entity_id":p.device}))).await?; return Ok(on) }
            word(&json_of(http.get(format!("{b}/api/states/{}", p.device)).bearer_auth(&p.secret)).await?["state"])
        }
        _ => bail!("No smart plug is set up for this printer."),
    }
}
fn hot(p: &Printer) -> Option<f64> { p.state.lock().heaters.iter().filter(|h| h.kind == "nozzle").map(|h| h.temp).filter(|t| *t > COOL).reduce(f64::max) }

pub async fn command(app: &Arc<App>, p: &Arc<Printer>, on: bool, when: &str) -> Result<()> {
    let c = p.cfg.read().clone();
    if on { p.off_soon.store(false, Ordering::Relaxed); }
    else {
        let busy = p.state.lock().status.active();
        match when {
            "cool" => {
                if busy { bail!("A print is running.") }
                if hot(p).is_some() {
                    p.driver.command(p, &Cmd::HeatersOff).await?;
                    p.off_soon.store(true, Ordering::Relaxed);
                    p.update(|s| s.cooling_off = true);
                    return Ok(());
                }
            }
            "now" => {}
            _ if busy => bail!("A print is running."),
            _ => if let Some(t) = hot(p) { bail!("The nozzle is still {t:.0}°. Turning off now stops its fan and can clog it. Use \"Off when cool\".") }
        }
    }
    let r = plug(&app.http, &c, Some(on)).await?;
    p.off_soon.store(false, Ordering::Relaxed);
    p.update(|s| { s.power = Some(r); s.cooling_off = false });
    Ok(())
}
/// After a print, if the printer is set to turn itself off.
pub fn after_print(app: &App, p: &Printer) {
    if p.cfg.read().power_off_after && !p.cfg.read().power.kind.is_empty() && !crate::queue::list(app).unwrap_or_default().iter().any(|i| i.printer == p.id || i.printer == crate::queue::ANY) {
        p.off_soon.store(true, Ordering::Relaxed);
        p.update(|s| s.cooling_off = true);
    }
}
pub async fn run(app: Arc<App>) {
    loop {
        for p in app.list().into_iter().filter(|p| !p.cfg.read().power.kind.is_empty()) {
            let app = app.clone();
            tokio::spawn(async move {
                let c = p.cfg.read().clone();
                let now = plug(&app.http, &c, None).await.ok();
                if p.state.lock().power != now { p.update(|s| s.power = now) }
                if !p.off_soon.load(Ordering::Relaxed) { return }
                // Already off, so the wish is met. Kept, it would cut the power when someone turns it on again.
                if now == Some(false) { p.off_soon.store(false, Ordering::Relaxed); p.update(|s| s.cooling_off = false); return }
                let (st, warm) = { let s = p.state.lock(); (s.status, s.heaters.iter().any(|h| h.target > 0.0)) };
                if st.active() || warm {
                    // Someone started using it again.
                    if st.active() { p.off_soon.store(false, Ordering::Relaxed); p.update(|s| s.cooling_off = false) }
                    return;
                }
                if st == Status::Offline || hot(&p).is_some() { return }
                let r = command(&app, &p, false, "now").await;
                app.db.audit("auto off", "", &p.id, "power off", r.is_ok());
                if let Err(e) = r { alerts::send(&app, Kind::Problem, None, &format!("{} has cooled, but could not be turned off: {}", p.name(), crate::api::plain(&e))).await }
            });
        }
        tokio::time::sleep(Duration::from_secs(if cfg!(debug_assertions) { 2 } else { 15 })).await;
    }
}

// SPDX-License-Identifier: AGPL-3.0-or-later
//! Messages out: Telegram, Discord, Slack, ntfy, Pushover, Gotify, any webhook, and phone notifications.
use crate::{app::{App, Printer}, config::{AlertCfg, Channel}, webpush};
use anyhow::{Result, anyhow, bail};
use reqwest::{RequestBuilder, multipart::{Form, Part}};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Finished, Failed, Paused, Problem, Offline, IdleHeat, Login, Care, Health, Fine, Daily }

/// A button and the bot command it stands for.
pub type Button = (String, String);

pub async fn send(app: &Arc<App>, k: Kind, p: Option<&Arc<Printer>>, text: &str) {
    if k != Kind::Daily { app.push(json!({"t":"toast","bad": !matches!(k, Kind::Finished | Kind::Login | Kind::Care | Kind::Fine | Kind::Daily),"text":text})); }
    let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
    let on = match k { Kind::Finished => c.finished, Kind::Failed => c.failed, Kind::Paused => c.paused, Kind::Problem => c.problems, Kind::Offline => c.offline, Kind::IdleHeat => c.idle_heat, Kind::Login => c.login, Kind::Care => c.care, Kind::Health | Kind::Fine => c.health, Kind::Daily => c.daily };
    if !on { return }
    let (a2, t2, to) = (app.clone(), text.to_owned(), p.map(|p| format!("/p/{}", p.id)).unwrap_or_else(|| "/".into()));
    tokio::spawn(async move { webpush::send(&a2, None, k == Kind::Login, &t2, &to).await });
    let l: Vec<Channel> = c.channels.into_iter().filter(|c| c.on).collect();
    if l.is_empty() { return }
    let pic = match p { Some(p) if p.cam.present() => p.cam.snapshot(Duration::from_secs(5)).await.ok().map(|b| b.to_vec()), _ => None };
    let b = p.map(|p| buttons(k, p)).unwrap_or_default();
    // One slow service must not hold up the others.
    futures_util::future::join_all(l.iter().map(|c| { let (pic, b) = (pic.clone(), &b); async move {
        if let Err(e) = deliver(app, c, text, pic, if c.commands { b } else { &[] }).await { tracing::warn!("{} alert: {e:#}", c.kind) }
    }})).await;
}
fn buttons(k: Kind, p: &Printer) -> Vec<Button> {
    let n = p.name();
    let b = |t: &str, c: &str| (t.to_owned(), format!("{c} {n}"));
    let live = p.state.lock().status.active();
    match k {
        Kind::Finished => vec![("Bed is clear".into(), format!("clear {n} at-{:x}", crate::model::now()))],
        Kind::Failed if live => vec![b("Pause", "pause"), b("Cancel", "cancel"), b("New photo", "photo")],
        Kind::Paused => vec![b("Resume", "resume"), b("Cancel", "cancel"), b("New photo", "photo")],
        Kind::Problem => vec![b("Photo", "photo")],
        _ => vec![],
    }
}
fn api(var: &str, real: &str) -> String { std::env::var(var).unwrap_or_else(|_| real.into()) }
pub fn telegram_url(c: &Channel, m: &str) -> String { format!("{}/bot{}/{m}", api("PB_TELEGRAM_API", "https://api.telegram.org"), c.token) }
pub fn discord_url(path: &str) -> String { format!("{}/api/v10/{path}", api("PB_DISCORD_API", "https://discord.com")) }
fn photo(b: Vec<u8>) -> Result<Part> { Ok(Part::bytes(b).file_name("printer.jpg").mime_str("image/jpeg")?) }
/// Addresses hold secrets, so the library's own error text is never passed on.
async fn go(r: RequestBuilder, who: &str) -> Result<Value> {
    let r = r.timeout(Duration::from_secs(30)).send().await.map_err(|_| anyhow!("{who} could not be reached."))?;
    let (ok, code) = (r.status().is_success(), r.status().as_u16());
    let v: Value = r.json().await.unwrap_or_default();
    if ok && v["ok"] != false { return Ok(v) }
    let why = ["description", "message", "error", "errorDescription"].iter().find_map(|k| v[*k].as_str()).map(|s| s.chars().take(200).collect()).or_else(|| v["errors"][0].as_str().map(str::to_owned)).unwrap_or_else(|| format!("code {code}"));
    bail!("{who} refused: {why}")
}
pub async fn deliver(app: &App, c: &Channel, text: &str, pic: Option<Vec<u8>>, b: &[Button]) -> Result<()> {
    let h = &app.http;
    let need = |v: &str, what: &str| if v.is_empty() { Err(anyhow!("Enter the {what}.")) } else { Ok(()) };
    match c.kind.as_str() {
        "telegram" => {
            need(&c.token, "bot token")?;
            need(&c.to, "chat ID")?;
            let mut f = Form::new().text("chat_id", c.to.clone());
            // Telegram allows 64 bytes behind a button.
            let row: Vec<Value> = b.iter().filter(|x| x.1.len() <= 64).map(|x| json!({"text":x.0,"callback_data":x.1})).collect();
            if !row.is_empty() { f = f.text("reply_markup", json!({"inline_keyboard": row.chunks(3).collect::<Vec<_>>()}).to_string()) }
            let (m, f) = match pic { Some(b) => ("sendPhoto", f.text("caption", clip(text, 1000)).part("photo", photo(b)?)), None => ("sendMessage", f.text("text", clip(text, 4000))) };
            go(h.post(telegram_url(c, m)).multipart(f), "Telegram").await?;
        }
        "discord" => {
            let mut t = clip(text, 1700);
            if !b.is_empty() { t += &format!("\nYou can answer: {}", b.iter().map(|x| format!("`!{}`", typed(&x.1))).collect::<Vec<_>>().join(" ")) }
            // Names in a message must never ping anyone.
            let mut f = Form::new().text("payload_json", json!({"content":t,"allowed_mentions":{"parse":[]}}).to_string());
            if let Some(b) = pic { f = f.part("files[0]", photo(b)?) }
            let r = if !c.token.is_empty() { need(&c.to, "channel ID")?; h.post(discord_url(&format!("channels/{}/messages", c.to))).header("authorization", format!("Bot {}", c.token)) } else { need(&c.url, "webhook address or bot token")?; h.post(&c.url) };
            go(r.multipart(f), "Discord").await?;
        }
        "slack" => { need(&c.url, "webhook address")?; go(h.post(&c.url).json(&json!({"text": text})), "Slack").await?; }
        "ntfy" => {
            need(&c.to, "topic")?;
            let base = if c.url.is_empty() { "https://ntfy.sh" } else { c.url.trim_end_matches('/') };
            let hv = |s: &str| reqwest::header::HeaderValue::from_bytes(clip(&s.replace(['\n', '\r'], " "), 1000).as_bytes());
            let mut r = h.post(format!("{base}/{}", c.to)).header("title", "Print Bay");
            if !c.token.is_empty() { r = r.bearer_auth(&c.token) }
            if let Some(u) = &app.env.public_url { r = r.header("click", u.as_str()) }
            go(match pic { Some(b) => r.header("message", hv(text)?).header("filename", "printer.jpg").body(b), None => r.body(text.to_owned()) }, "ntfy").await?;
        }
        "pushover" => {
            need(&c.token, "app token")?;
            need(&c.user, "user key")?;
            let mut f = Form::new().text("token", c.token.clone()).text("user", c.user.clone()).text("title", "Print Bay").text("message", clip(text, 1000));
            if let Some(b) = pic { f = f.part("attachment", photo(b)?) }
            go(h.post(format!("{}/1/messages.json", api("PB_PUSHOVER_API", "https://api.pushover.net"))).multipart(f), "Pushover").await?;
        }
        "gotify" => { need(&c.url, "server address")?; need(&c.token, "app token")?; go(h.post(format!("{}/message", c.url.trim_end_matches('/'))).header("x-gotify-key", &c.token).json(&json!({"title":"Print Bay","message":text,"priority":5})), "Gotify").await?; }
        "webhook" => {
            need(&c.url, "address")?;
            let mut r = h.post(&c.url).json(&json!({"source":"printbay","text":text,"at":crate::model::now()}));
            if !c.token.is_empty() { r = r.bearer_auth(&c.token) }
            go(r, "The webhook").await?;
        }
        _ => bail!("Unknown service."),
    }
    Ok(())
}
/// A button's command as a person would type it, without the time stamp.
fn typed(c: &str) -> &str {
    if let Some((a, _)) = c.rsplit_once(" at-") { return a }
    match c.rfind(" yes-") { Some(i) => &c[..i + 4], None => c }
}
fn clip(s: &str, n: usize) -> String { if s.chars().count() <= n { s.to_owned() } else { s.chars().take(n - 1).chain(['…']).collect() } }

/// Check and tidy what the settings page sent. Secrets left blank keep their old value.
pub fn tidy(c: &mut AlertCfg, old: &AlertCfg) -> Result<()> {
    if c.channels.len() > 20 { bail!("That is a lot of services. Remove some first.") }
    for x in &mut c.channels {
        for s in [&mut x.url, &mut x.token, &mut x.to, &mut x.user] { *s = s.trim().to_owned() }
        if x.id.is_empty() { x.id = crate::auth::random_token(6) }
        if let Some(o) = old.channels.iter().find(|o| o.id == x.id && o.kind == x.kind) {
            if x.url.is_empty() { x.url = o.url.clone() }
            // A saved token goes only to the address it was saved for.
            if x.token.is_empty() && x.url == o.url { x.token = o.token.clone() }
        }
        let word = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || ":_-.@".contains(c));
        if !word(&x.token) || !word(&x.to) || !word(&x.user) { bail!("A token or ID has characters that do not belong there.") }
        if !x.url.is_empty() && !url::Url::parse(&x.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some()) { bail!("Addresses start with https:// or http://") }
        if x.commands {
            match x.kind.as_str() {
                "telegram" if x.to.parse::<i64>().is_ok() => {}
                "telegram" => bail!("Enter your chat ID as a number, so only you can send commands."),
                "discord" if x.token.is_empty() || x.to.is_empty() => bail!("Discord commands need a bot token and a channel ID."),
                "discord" if x.user.parse::<u64>().is_err() => bail!("Enter your own Discord user ID, so only you can send commands."),
                "discord" => {}
                _ => bail!("Only Telegram and Discord can take commands."),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_commands() { assert_eq!(["cancel K1 yes-694af", "clear K1 at-1f", "pause Ender 3"].map(super::typed), ["cancel K1 yes", "clear K1", "pause Ender 3"]); }
}

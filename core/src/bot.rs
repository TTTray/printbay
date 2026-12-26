// SPDX-License-Identifier: AGPL-3.0-or-later
//! Commands from Telegram and Discord. Only the person set up for the bot is obeyed.
use crate::{alerts::{self, Button}, app::{App, Printer}, config::{AlertCfg, Channel}, library, model::*, power, queue, shop};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};

#[derive(Default)]
pub struct Reply { pub text: String, pub pic: Option<Vec<u8>>, pub buttons: Vec<Button> }
/// Buttons stay in the chat for ever, so they carry the time they were made.
fn stamp() -> String { format!("{:x}", now()) }
fn age(s: &str) -> i64 { now() - i64::from_str_radix(s, 16).unwrap_or(0) }
fn sure(x: &str) -> Result<bool> {
    match x.strip_prefix("yes-") { Some(t) if age(t) > 300 => bail!("That button is too old. Ask me again."), Some(_) => Ok(true), None => Ok(x == "yes") }
}
fn say(t: impl Into<String>) -> Reply { Reply { text: t.into(), ..Default::default() } }

pub async fn run(app: Arc<App>) {
    let mut live: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    loop {
        let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
        let want: HashMap<String, Channel> = c.channels.into_iter().filter(|c| c.on && c.commands).map(|c| (format!("{}|{}|{}|{}", c.id, c.token, c.to, c.user), c)).collect();
        live.retain(|k, h| { let keep = want.contains_key(k); if !keep { h.abort() } keep });
        app.bots.lock().retain(|id, _| want.values().any(|c| c.id == *id));
        for (k, c) in want {
            if live.contains_key(&k) { continue }
            let app = app.clone();
            live.insert(k, tokio::spawn(async move {
                loop {
                    let e = match c.kind.as_str() { "telegram" => telegram(&app, &c).await, _ => discord(&app, &c).await }.err().map(|e| format!("{e:#}")).unwrap_or_default();
                    tracing::warn!("{} commands: {e}", c.kind);
                    app.bots.lock().insert(c.id.clone(), e);
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }));
        }
        let _ = tokio::time::timeout(Duration::from_secs(300), app.alerts_changed.notified()).await;
    }
}
const OLD: i64 = 90; // a command that waited out a restart must not fire late

async fn tg(app: &App, c: &Channel, m: &str, v: Value, secs: u64) -> Result<Value> {
    let r = app.http.post(alerts::telegram_url(c, m)).json(&v).timeout(Duration::from_secs(secs)).send().await.map_err(|_| anyhow!("Telegram could not be reached."))?;
    let v: Value = r.json().await.unwrap_or_default();
    if v["ok"] == true { return Ok(v["result"].clone()) }
    if v["error_code"] == 409 { bail!("Another program is already reading this bot. Make a separate bot for Print Bay.") }
    bail!("Telegram refused: {}", v["description"].as_str().unwrap_or("unknown reason"))
}
/// Who has written to a new bot, so nobody has to look up their own ID.
pub async fn find(app: &App, token: &str) -> Result<Value> {
    let ok = token.split_once(':').is_some_and(|(a, b)| a.len() >= 6 && a.bytes().all(|c| c.is_ascii_digit()) && b.len() >= 3 && b.len() < 80 && b.bytes().all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c)));
    if !ok { bail!("That is not a bot token. Paste the whole message BotFather sent you.") }
    let c = Channel { kind: "telegram".into(), token: token.into(), ..Default::default() };
    let me = tg(app, &c, "getMe", json!({}), 15).await?;
    let l = tg(app, &c, "getUpdates", json!({"timeout":0,"allowed_updates":["message","callback_query"]}), 15).await?;
    let mut people: Vec<Value> = vec![];
    for u in l.as_array().into_iter().flatten().rev() {
        let (m, f) = (&u["message"], &u["message"]["from"]);
        // Only private chats: in a group, anyone could be the last to speak.
        if m["chat"]["type"] != "private" || f["id"] != m["chat"]["id"] || f["is_bot"] == true || !f["id"].is_i64() || people.iter().any(|p| p["id"] == f["id"].to_string()) { continue }
        let name = [&f["first_name"], &f["last_name"]].iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ").chars().take(60).collect::<String>();
        people.push(json!({"id": f["id"].to_string(), "name": name, "user": f["username"].as_str().unwrap_or("").chars().take(40).collect::<String>()}));
        if people.len() == 5 { break }
    }
    Ok(json!({"bot": me["username"].as_str().unwrap_or(""), "people": people}))
}
async fn telegram(app: &Arc<App>, c: &Channel) -> Result<()> {
    let menu: Vec<Value> = MENU.iter().map(|(k, d)| json!({"command":k,"description":d})).collect();
    tg(app, c, "setMyCommands", json!({"commands": menu, "scope":{"type":"chat","chat_id":c.to}}), 20).await?;
    let mut next = 0i64;
    loop {
        let l = tg(app, c, "getUpdates", json!({"offset":next,"timeout":50,"allowed_updates":["message","callback_query"]}), 70).await?;
        app.bots.lock().insert(c.id.clone(), String::new());
        let l = l.as_array().cloned().unwrap_or_default();
        if l.is_empty() && cfg!(debug_assertions) { tokio::time::sleep(Duration::from_millis(200)).await }
        for u in l {
            next = next.max(u["update_id"].as_i64().unwrap_or(0) + 1);
            let tap = u["callback_query"].is_object();
            let (from, chat, text, at) = if tap { let q = &u["callback_query"]; (&q["from"], &q["message"]["chat"], q["data"].as_str(), now()) } else { let m = &u["message"]; (&m["from"], &m["chat"], m["text"].as_str(), m["date"].as_i64().unwrap_or(0)) };
            if tap { let _ = tg(app, c, "answerCallbackQuery", json!({"callback_query_id": u["callback_query"]["id"]}), 10).await; }
            if chat["id"].as_i64().map(|i| i.to_string()).as_deref() != Some(&c.to) || now() - at > OLD { continue }
            // In a group anyone could type, so there it only answers questions.
            let mine = chat["type"] == "private" && from["id"] == chat["id"];
            let Some(t) = text else { continue };
            let r = answer(app, &format!("Telegram ({})", from["first_name"].as_str().unwrap_or("bot")), t, mine).await;
            if let Err(e) = alerts::deliver(app, c, &r.text, r.pic, &r.buttons).await { tracing::warn!("telegram answer: {e:#}") }
        }
    }
}
async fn discord(app: &Arc<App>, c: &Channel) -> Result<()> {
    let get = async |q: &str| -> Result<Vec<Value>> {
        let r = app.http.get(alerts::discord_url(&format!("channels/{}/messages{q}", c.to))).header("authorization", format!("Bot {}", c.token)).timeout(Duration::from_secs(20)).send().await.map_err(|_| anyhow!("Discord could not be reached."))?;
        if r.status() == 429 { tokio::time::sleep(Duration::from_secs(10)).await; return Ok(vec![]) }
        let code = r.status().as_u16();
        let v: Value = r.json().await.unwrap_or_default();
        match v { Value::Array(l) => Ok(l), v => bail!("Discord refused: {}", v["message"].as_str().map(str::to_owned).unwrap_or(format!("code {code}"))) }
    };
    let id = |m: &Value| m["id"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let mut last = get("?limit=1").await?.first().map(id).unwrap_or(0);
    app.bots.lock().insert(c.id.clone(), String::new());
    loop {
        tokio::time::sleep(Duration::from_millis(if cfg!(debug_assertions) { 300 } else { 4000 })).await;
        let mut l = get(&format!("?after={last}&limit=20")).await?;
        l.sort_by_key(id);
        for m in l {
            last = last.max(id(&m));
            // Discord message numbers hold their own time.
            let at = ((id(&m) >> 22) as i64 + 1_420_070_400_000) / 1000;
            if m["author"]["id"].as_str() != Some(&c.user) || m["author"]["bot"] == true || now() - at > OLD { continue }
            let t = m["content"].as_str().unwrap_or("");
            let r = if t.is_empty() { say("I cannot read your messages. In the Discord developer page, turn on Message Content Intent for this bot.") } else if t.starts_with(['!', '/']) { answer(app, "Discord", t, true).await } else { continue };
            if let Err(e) = alerts::deliver(app, c, &r.text, r.pic, &r.buttons).await { tracing::warn!("discord answer: {e:#}") }
        }
    }
}

const MENU: [(&str, &str); 16] = [("status", "How every printer is doing"), ("health", "Check that everything works"), ("photo", "Picture from the camera"), ("pause", "Pause a print"), ("resume", "Carry on"), ("cancel", "Cancel a print"), ("speed", "Print speed, like: speed 75"), ("clear", "The bed is clear, start the next one"), ("files", "Newest files, ready to print"), ("queue", "What is up next"), ("light", "Light on or off"), ("cool", "Turn the heaters off"), ("power", "Smart plug on or off"), ("spools", "Filament left"), ("stop", "Emergency stop"), ("help", "What I can do")];

fn left(s: f64) -> String { let m = (s / 60.0).round() as i64; if m < 60 { format!("{} min", m.max(1)) } else { format!("{} h {} min", m / 60, m % 60) } }
fn line(p: &Printer) -> String {
    let s = p.state.lock();
    let n = p.name();
    let heat = s.heaters.iter().filter(|h| h.target > 0.0).map(|h| format!("{} {:.0}/{:.0}°", h.name.to_lowercase(), h.temp, h.target)).collect::<Vec<_>>().join(", ");
    let heat = if heat.is_empty() { String::new() } else { format!(" ({heat})") };
    let f = s.job.file.trim_end_matches(".gcode");
    match s.status {
        Status::Printing | Status::Paused => format!("{n}: {} {f}, {}%{}{heat}", if s.status == Status::Paused { "PAUSED on" } else { "printing" }, (s.job.progress * 100.0).floor(), s.job.remaining.map(|r| format!(", {} left", left(r))).unwrap_or_default()),
        Status::Offline => format!("{n}: offline{}{}", s.offline_since.map(|t| format!(" for {}", left((now() - t) as f64))).unwrap_or_default(), if s.cut_print { format!(". It was printing {f}, {}%", (s.job.progress * 100.0).floor()) } else { String::new() }),
        Status::Error => format!("{n}: stopped. {}", s.message),
        Status::Complete if !s.bed_clear => format!("{n}: finished {f}. Bed not cleared yet{heat}"),
        Status::Busy => format!("{n}: busy{heat}"),
        _ => format!("{n}: ready{heat}"),
    }
}
/// Find the printer named at the start of the text, or the only one that makes sense.
fn pick(app: &App, cmd: &str, rest: &str, fits: impl Fn(&Printer) -> bool, none: &str) -> std::result::Result<(Arc<Printer>, String), Reply> {
    let mut l = app.list();
    l.sort_by_key(|p| std::cmp::Reverse(p.name().len()));
    let low = rest.trim().to_lowercase();
    for p in &l {
        let n = p.name().to_lowercase();
        if low == n || low.starts_with(&format!("{n} ")) { return Ok((p.clone(), low[n.len()..].trim().to_owned())) }
    }
    let ok: Vec<_> = app.list().into_iter().filter(|p| fits(p)).collect();
    match ok.as_slice() {
        [p] => Ok((p.clone(), low)),
        [] => Err(say(none)),
        l => Err(Reply { text: "Which printer?".into(), buttons: l.iter().map(|p| (p.name(), format!("{cmd} {} {low}", p.name()).trim().to_owned())).collect(), ..Default::default() }),
    }
}
pub async fn answer(app: &Arc<App>, who: &str, text: &str, control: bool) -> Reply {
    let t = text.trim().trim_start_matches(['/', '!']);
    let (cmd, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    let cmd = cmd.split('@').next().unwrap_or("").to_lowercase();
    if !control && !matches!(cmd.as_str(), "status" | "health" | "photo" | "queue" | "spools" | "files" | "help" | "start") { return say("In a group I only answer questions. Message me directly to control printers.") }
    match act(app, who, &cmd, rest.trim()).await { Ok(r) => r, Err(e) => say(crate::api::plain(&e)) }
}
async fn act(app: &Arc<App>, who: &str, cmd: &str, rest: &str) -> Result<Reply> {
    macro_rules! pick { ($f:expr, $none:expr) => { match pick(app, cmd, rest, $f, $none) { Ok(x) => x, Err(r) => return Ok(r) } } }
    let on = |p: &Printer| p.state.lock().status != Status::Offline;
    let log = |p: &Printer, what: &str, ok: bool| app.db.audit(who, "", &p.id, what, ok);
    let run = async |p: &Arc<Printer>, c: Cmd, ok: &str| -> Result<Reply> {
        let r = p.driver.command(p, &c).await;
        log(p, &c.name(), r.is_ok());
        r?;
        Ok(say(format!("{}: {ok}", p.name())))
    };
    Ok(match cmd {
        "start" | "help" | "" => say(format!("Print Bay commands:\n{}\n\nAdd a printer's name when you have more than one, like: pause K1", MENU.iter().map(|(k, d)| format!("/{k}: {d}")).collect::<Vec<_>>().join("\n"))),
        "status" => {
            let l = app.list();
            let mut r = say(if l.is_empty() { "No printers are set up yet.".into() } else { l.iter().map(|p| line(p)).collect::<Vec<_>>().join("\n") });
            let n = crate::health::open(app);
            if n > 0 { r.text += &format!("\n\nHealth: {n} {} attention. Send /health", if n == 1 { "thing needs" } else { "things need" }) }
            r.buttons = l.iter().filter(|p| p.cam.present() && on(p)).take(6).map(|p| (format!("Photo {}", p.name()), format!("photo {}", p.name()))).collect();
            r
        }
        "health" => say(crate::health::report(&crate::health::look(app).await)),
        "photo" => {
            let (p, _) = pick!(|p| p.cam.present(), "No printer here has a camera.");
            let live = if on(&p) { p.cam.snapshot(Duration::from_secs(8)).await } else { Err(anyhow!("{} is offline.", p.name())) };
            let b = match live { Ok(b) => b, Err(e) => { let (at, b) = p.cam.newest().ok_or(e)?; return Ok(Reply { text: format!("{}\nLast picture, taken {} ago.", line(&p), left((now() - at) as f64)), pic: Some(b.to_vec()), ..Default::default() }) } };
            Reply { text: line(&p), pic: Some(b.to_vec()), buttons: match p.state.lock().status { Status::Printing => vec![("Pause".into(), format!("pause {}", p.name())), ("Cancel".into(), format!("cancel {}", p.name()))], Status::Paused => vec![("Resume".into(), format!("resume {}", p.name())), ("Cancel".into(), format!("cancel {}", p.name()))], _ => vec![] } }
        }
        "pause" => { let (p, _) = pick!(|p| p.state.lock().status == Status::Printing, "Nothing is printing."); let mut r = run(&p, Cmd::Pause, "pausing").await?; r.buttons = vec![("Resume".into(), format!("resume {}", p.name()))]; r }
        "resume" => { let (p, _) = pick!(|p| p.state.lock().status == Status::Paused, "Nothing is paused."); run(&p, Cmd::Resume, "carrying on").await? }
        "cancel" => {
            let (p, x) = pick!(|p| p.state.lock().status.active(), "Nothing is printing.");
            if !sure(&x)? { return Ok(Reply { text: format!("Cancel this print? It cannot be continued.\n{}", line(&p)), buttons: vec![("Yes, cancel it".into(), format!("cancel {} yes-{}", p.name(), stamp()))], ..Default::default() }) }
            run(&p, Cmd::Cancel, "print cancelled").await?
        }
        "speed" => {
            let (p, x) = pick!(|p| p.state.lock().status.active() && p.state.lock().caps.speed, "Nothing is printing.");
            let is = p.state.lock().speed;
            let Ok(n) = x.trim_end_matches('%').trim().parse::<f64>() else {
                return Ok(Reply { text: format!("{} is at {:.0}% speed.", p.name(), is * 100.0), buttons: [50, 75, 100, 125].iter().map(|n| (format!("{n}%"), format!("speed {} {n}", p.name()))).collect(), ..Default::default() })
            };
            if !(30.0..=150.0).contains(&n) { bail!("Pick a speed from 30 to 150%.") }
            run(&p, Cmd::Speed { factor: n / 100.0 }, &format!("speed set to {n:.0}%")).await?
        }
        "stop" => {
            let (p, x) = pick!(|p| on(p) && p.state.lock().caps.estop, "No printer here has an emergency stop.");
            if !sure(&x)? { return Ok(Reply { text: format!("Emergency stop {}? It halts at once and has to be restarted.", p.name()), buttons: vec![("Yes, stop now".into(), format!("stop {} yes-{}", p.name(), stamp()))], ..Default::default() }) }
            run(&p, Cmd::Estop, "EMERGENCY STOP sent").await?
        }
        "cool" => { let (p, _) = pick!(|p| p.state.lock().heaters.iter().any(|h| h.target > 0.0) && !p.state.lock().status.active(), "No idle printer has its heaters on."); if p.state.lock().status.active() { bail!("A print is running.") } run(&p, Cmd::HeatersOff, "heaters off").await? }
        "light" => {
            let (p, x) = pick!(|p| on(p) && !p.state.lock().lights.is_empty(), "No printer has a light I can switch.");
            let l = p.state.lock().lights.first().cloned().ok_or_else(|| anyhow!("{} has no light I can switch.", p.name()))?;
            let v = match x.as_str() { "on" => 1.0, "off" => 0.0, _ => if l.value > 0.0 { 0.0 } else { 1.0 } };
            run(&p, Cmd::Light { id: l.id, value: v }, if v > 0.0 { "light on" } else { "light off" }).await?
        }
        "power" => {
            let (p, x) = pick!(|p| !p.cfg.read().power.kind.is_empty(), "No smart plug is set up.");
            let is = p.state.lock().power;
            if x != "on" && x != "off" { return Ok(Reply { text: format!("{} is {}.", p.name(), match is { Some(true) => "on", Some(false) => "off", None => "not answering" }), buttons: vec![("Turn on".into(), format!("power {} on", p.name())), ("Off when cool".into(), format!("power {} off", p.name()))], ..Default::default() }) }
            let r = power::command(app, &p, x == "on", if x == "on" { "" } else { "cool" }).await;
            log(&p, &format!("power {x}"), r.is_ok());
            r?;
            let wait = p.state.lock().cooling_off;
            say(format!("{}: {}", p.name(), if wait { "will turn off once the nozzle is cool" } else if x == "on" { "power on" } else { "power off" }))
        }
        "clear" => {
            let (p, x) = pick!(|p| p.state.lock().status.ready() && !p.state.lock().bed_clear, "Every bed is already marked clear.");
            // A button under an older message must not clear the bed of a newer print.
            if let Some(t) = x.strip_prefix("at-") {
                let newer: bool = app.db.0.lock().query_row("SELECT COALESCE(MAX(started),0)>?1 FROM history WHERE printer=?2", rusqlite::params![now() - age(t), p.id], |r| r.get(0))?;
                if newer || age(t) > 86400 { bail!("That button was for an earlier print. Send: clear {}", p.name()) }
            }
            if p.state.lock().status.active() { bail!("A print is running.") }
            app.set_bed_clear(&p, true);
            log(&p, "bed marked clear", true);
            let n = queue::list(app)?.into_iter().find(|i| i.state == "waiting" && i.not_before <= now() && (i.printer == p.id || i.printer == queue::ANY));
            say(format!("{}: bed marked clear. {}", p.name(), n.map(|i| format!("Next up: {}", i.file)).unwrap_or_else(|| "Nothing is queued.".into())))
        }
        "queue" => {
            let l = queue::list(app)?;
            if l.is_empty() { return Ok(say("The queue is empty.")) }
            say(l.iter().take(15).enumerate().map(|(i, q)| format!("{}. {} on {}{}{}", i + 1, q.file, app.printer(&q.printer).map(|p| p.name()).unwrap_or_else(|| "any free printer".into()), if q.copies > 1 { format!(", {} times", q.copies) } else { String::new() }, if q.state == "failed" { ", FAILED to start" } else { "" })).collect::<Vec<_>>().join("\n"))
        }
        "spools" => {
            let l: Vec<String> = shop::spools(app)?.into_iter().filter(|s| !s.archived).take(20).map(|s| format!("{}{}: {:.0} g left{}", s.material, if s.name.is_empty() { String::new() } else { format!(" {}", s.name) }, (s.weight_g - s.used_g).max(0.0), app.printer(&s.printer).map(|p| format!(", on {}", p.name())).unwrap_or_default())).collect();
            say(if l.is_empty() { "No spools are listed yet.".into() } else { l.join("\n") })
        }
        "files" => {
            let l: Vec<_> = library::list(app)?.into_iter().filter(|f| f.meta.kind == "print").take(6).collect();
            if l.is_empty() { return Ok(say("There are no files to print yet.")) }
            Reply { text: l.iter().map(|f| format!("{}. {} ({})", f.id, f.name, left(f.meta.est_s))).collect::<Vec<_>>().join("\n") + "\n\nTo print one: print and its number.", buttons: l.iter().map(|f| (f.name.chars().take(24).collect(), format!("print {}", f.id))).collect(), ..Default::default() }
        }
        "print" => {
            let (id, more) = rest.split_once(' ').unwrap_or((rest, ""));
            let f = library::get(app, id.parse().map_err(|_| anyhow!("Send: print and the file's number. See /files."))?)?;
            let head = format!("print {id}");
            let (p, x) = match pick(app, &head, more, |p| p.state.lock().status.ready() && p.state.lock().caps.start && p.driver.accepts(&f.name), "No printer is free for that file.") { Ok(x) => x, Err(r) => return Ok(r) };
            let plate = f.meta.plates.first().map(|p| p.n).unwrap_or(0);
            let o = shop::fit(app, &p, &f, &StartOpts { plate, level: true, flow_cali: true, ..Default::default() }).unwrap_or(StartOpts { plate, level: true, flow_cali: true, ..Default::default() });
            if !sure(&x)? {
                let w = shop::precheck(app, &p, &f, &o);
                return Ok(Reply { text: format!("Print {} on {}? {}{}", f.name, p.name(), left(f.meta.est_s), w.iter().map(|c| format!("\n{} {}", if c.bad { "CHECK:" } else { "Note:" }, c.text)).collect::<String>()), pic: p.cam.snapshot(Duration::from_secs(5)).await.ok().map(|b| b.to_vec()), buttons: vec![("Yes, print it".into(), format!("print {id} {} yes-{}", p.name(), stamp()))] });
            }
            let r = queue::launch(app, &p, &f, &o).await;
            log(&p, &format!("print {}", f.name), r.is_ok());
            r?;
            say(format!("{}: starting {}", p.name(), f.name))
        }
        _ => say("I don't know that one. Send /help to see what I can do."),
    })
}

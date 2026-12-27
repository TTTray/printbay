// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lets AI agents use Print Bay over the Model Context Protocol, at /mcp.
//! Speaks the 2026-07-28 revision (no handshake) and the ones before it (with `initialize`), and keeps no sessions.
//! Each tool is passed on to the same web route the page uses, so checks and the activity log are the same too.
use crate::{api::{E, plain}, app::App, auth::{self, User}, library, model::*};
use anyhow::{Result, anyhow, bail};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Path, Query, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, delete, get, put},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, net::{IpAddr, Ipv4Addr, SocketAddr}, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
use tower::ServiceExt;

type A = State<Arc<App>>;
const TOOLS: &str = include_str!("mcp_tools.json");
const NEW: &str = "2026-07-28";
const OLD: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const ABOUT: &str = "Print Bay runs the owner's 3D printers. Start with list_printers. Then use printer_command to control one, list_files and start_print to print, slice for models, and queue_print to line prints up.";
const MAX_BODY: usize = 12 << 20;
/// Agents give up on slow answers, so say what is going on instead. The work itself carries on.
const PATIENCE: Duration = Duration::from_secs(45);

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/mcp", any(endpoint))
        .route("/mcp/files/{name}", put(send_file).layer(axum::extract::DefaultBodyLimit::disable()))
        // Agents look here for a sign-in service. There is none: they use a key.
        .route("/.well-known/{*rest}", any(|| async { (StatusCode::NOT_FOUND, "Not found") }))
        .route("/api/agents", get(shown).put(change).post(new_key))
        .route("/api/agents/{id}", delete(drop_key))
}

// ---- who may come in ----
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Agents {
    pub on: bool,
    /// No key needed from `home` and over Tailscale.
    pub open: bool,
    /// Agents may also manage accounts, passwords, keys and alerts.
    pub admin: bool,
    /// Networks like 192.168.1.0/24, with commas.
    pub home: String,
}
fn parse_net(s: &str) -> Option<(Ipv4Addr, u32)> { let (a, n) = s.trim().split_once('/')?; Some((a.parse().ok()?, n.parse().ok().filter(|n| *n <= 32)?)) }
fn inside(ip: Ipv4Addr, (net, bits): (Ipv4Addr, u32)) -> bool { let m = u32::MAX.checked_shl(32 - bits).unwrap_or(0); u32::from(ip) & m == u32::from(net) & m }
fn tailscale(ip: IpAddr) -> bool {
    match ip { IpAddr::V4(v) => inside(v, (Ipv4Addr::new(100, 64, 0, 0), 10)), IpAddr::V6(v) => v.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] }
}
/// The printers' own network, as a first guess.
fn guess_home(app: &App) -> String {
    app.list().iter().find_map(|p| {
        let a = p.cfg.read().address.clone();
        let a = a.split("://").last().unwrap_or("").split([':', '/']).next().unwrap_or("").parse::<Ipv4Addr>().ok()?;
        let o = a.octets();
        (a.is_private()).then(|| format!("{}.{}.{}.0/24", o[0], o[1], o[2]))
    }).unwrap_or_default()
}
fn cfg(app: &App) -> Agents { app.db.get("agents").unwrap_or_default() }

/// Is this somebody at home or on the tailnet, without a doubt?
/// A public proxy can be talked into passing on a made-up address, so its own name never counts, whatever it says.
fn near(c: &Agents, proxies: &[IpAddr], h: &HeaderMap, peer: IpAddr, ip: &str) -> bool {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_lowercase();
    let host = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|x| x.0).unwrap_or(&host);
    // Web pages always say where they come from when they post. Agents do not.
    if h.contains_key(header::ORIGIN) { return false }
    let (peer, Ok(ip)) = (peer.to_canonical(), ip.parse::<IpAddr>()) else { return false };
    let ip = ip.to_canonical();
    if proxies.contains(&peer) { return host.ends_with(".ts.net") && ip != peer && tailscale(ip) }
    let home = |ip| matches!(ip, IpAddr::V4(v) if c.home.split(',').filter_map(parse_net).any(|n| inside(v, n)));
    (host.parse::<Ipv4Addr>().is_ok() || host == "localhost" || host.ends_with(".ts.net")) && (home(ip) || tailscale(ip))
}
fn enter(app: &App, h: &HeaderMap, peer: IpAddr) -> std::result::Result<User, Response> {
    let c = cfg(app);
    if !c.on { return Err((StatusCode::NOT_FOUND, "Not found").into_response()) }
    if h.contains_key(header::ORIGIN) && !auth::same_origin(h) { return Err((StatusCode::FORBIDDEN, "Request came from another site.").into_response()) }
    let ip = auth::client_ip(app, h, peer);
    let me = |name: String| User { id: 0, name, role: "full".into(), ip: ip.clone(), session: String::new() };
    let no = |m: String| (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], m).into_response();
    let Some(v) = h.get(header::AUTHORIZATION) else {
        if c.open && near(&c, &app.env.trusted_proxies, h, peer, &ip) { return Ok(me("Agent without a key".into())) }
        return Err(no("Add a key from Print Bay, Settings, AI agents: Authorization: Bearer KEY".into()));
    };
    // Counted apart from sign-ins, so an agent with an old key cannot lock its owner out.
    let count = format!("agent:{ip}");
    app.auth.gate(&count).map_err(|e| (StatusCode::TOO_MANY_REQUESTS, e.to_string()).into_response())?;
    let key = v.to_str().ok().and_then(|v| v.split_once(' ')).filter(|(k, _)| k.eq_ignore_ascii_case("bearer")).map(|x| x.1.trim()).unwrap_or("");
    let row = {
        let d = app.db.0.lock();
        let row: Option<(i64, String, i64)> = d.query_row("SELECT id,name,seen FROM agents WHERE hash=?1", [auth::sha(key)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        if let Some((id, _, seen)) = &row { if now() - seen > 60 { let _ = d.execute("UPDATE agents SET seen=?1 WHERE id=?2", params![now(), id]); } }
        row
    };
    match row { Some((_, n, _)) => Ok(me(format!("Agent {n}"))), None => { app.auth.failed(&count, 20); Err(no("Unknown key.".into())) } }
}

// ---- settings page ----
async fn shown(State(app): A, _u: User) -> Json<Value> {
    let c = cfg(&app);
    let d = app.db.0.lock();
    let l: Vec<Value> = d.prepare("SELECT id,name,created,seen FROM agents ORDER BY id").and_then(|mut s| Ok(s.query_map([], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?,"seen":r.get::<_,i64>(3)?})))?.flatten().collect())).unwrap_or_default();
    drop(d);
    Json(json!({"on": c.on, "open": c.open, "admin": c.admin, "home": if c.home.is_empty() { guess_home(&app) } else { c.home }, "keys": l}))
}
async fn change(State(app): A, u: User, Json(mut c): Json<Agents>) -> Result<Json<Value>, E> {
    let l: Vec<&str> = c.home.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    for s in &l {
        let n = parse_net(s).ok_or_else(|| anyhow!("Write your home network like 192.168.1.0/24."))?;
        if !n.0.is_private() || n.1 < 16 { return Err(anyhow!("{s} is not a home network. It looks like 192.168.1.0/24.").into()) }
        if app.env.trusted_proxies.iter().any(|p| matches!(p, IpAddr::V4(p) if inside(*p, n))) { return Err(anyhow!("{s} contains your proxy, so everyone on the internet would count as at home.").into()) }
    }
    c.home = l.join(", ");
    app.db.set("agents", &c)?;
    app.db.audit(&u.name, &u.ip, "", &format!("AI agents {}{}{}", if c.on { "on" } else { "off" }, if c.on && c.admin { ", accounts and alerts included" } else { "" }, if c.on && c.open { ", no key needed at home and over Tailscale" } else { "" }), true);
    Ok(Json(json!({})))
}
#[derive(Deserialize)]
struct NewKey { name: String }
async fn new_key(State(app): A, u: User, Json(k): Json<NewKey>) -> Result<Json<Value>, E> {
    let name: String = k.name.trim().chars().filter(|c| !c.is_control()).take(40).collect();
    if name.is_empty() { return Err(anyhow!("Give the agent a name.").into()) }
    let key = format!("pb_{}", auth::random_token(32));
    app.db.0.lock().execute("INSERT INTO agents(name,hash,created,seen) VALUES(?1,?2,?3,0)", params![name, auth::sha(&key), now()])?;
    app.db.audit(&u.name, &u.ip, "", &format!("made a key for agent {name}"), true);
    Ok(Json(json!({"key": key})))
}
async fn drop_key(State(app): A, u: User, Path(id): Path<i64>) -> Result<Json<Value>, E> {
    app.db.0.lock().execute("DELETE FROM agents WHERE id=?1", [id])?;
    app.db.audit(&u.name, &u.ip, "", "removed an agent's key", true);
    Ok(Json(json!({})))
}

// ---- protocol ----
fn fail(s: StatusCode, id: &Value, code: i64, m: &str, data: Option<Value>) -> Response {
    let mut e = json!({"code": code, "message": m});
    if let Some(d) = data { e["data"] = d }
    (s, Json(json!({"jsonrpc": "2.0", "id": id, "error": e}))).into_response()
}
fn says<'a>(h: &'a HeaderMap, k: &str) -> &'a str { h.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").trim() }
/// Names that do not fit in a header arrive as =?base64?...?=
fn plain_name(s: &str) -> String {
    s.strip_prefix("=?base64?").and_then(|x| x.strip_suffix("?=")).and_then(|x| STANDARD.decode(x).ok()).and_then(|b| String::from_utf8(b).ok()).unwrap_or_else(|| s.to_owned())
}
async fn endpoint(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, r: Request) -> Response {
    let (p, body) = r.into_parts();
    let u = match enter(&app, &p.headers, a.ip()) { Ok(u) => u, Err(r) => return r };
    if p.method != Method::POST { return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response() }
    // Read only now that we know who it is.
    let Ok(b) = axum::body::to_bytes(body, MAX_BODY).await else { return fail(StatusCode::PAYLOAD_TOO_LARGE, &Value::Null, -32600, "Too big. Send files with PUT /mcp/files/NAME.", None) };
    let Ok(mut q) = serde_json::from_slice::<Value>(&b) else { return fail(StatusCode::BAD_REQUEST, &Value::Null, -32700, "Not valid JSON", None) };
    drop(b);
    let odd = || fail(StatusCode::BAD_REQUEST, &Value::Null, -32600, "Send one JSON-RPC request at a time", None);
    if !q.is_object() { return odd() }
    let (id, m) = (q["id"].take(), q["method"].as_str().unwrap_or("").to_owned());
    let mut par = q["params"].take();
    if m.is_empty() || !(id.is_null() || id.is_string() || id.is_number()) || !(par.is_null() || par.is_object()) { return odd() }
    let meta = &par["_meta"];
    let modern = meta["io.modelcontextprotocol/protocolVersion"].as_str().map(str::to_owned);
    let head = says(&p.headers, "mcp-protocol-version");
    let all = || { let mut v = vec![NEW]; v.extend(OLD); v };
    let name = par["name"].as_str().unwrap_or("").to_owned();
    if let Some(v) = &modern {
        if v != head { return fail(StatusCode::BAD_REQUEST, &id, -32020, "MCP-Protocol-Version header does not match the request", None) }
        if v != NEW { return fail(StatusCode::BAD_REQUEST, &id, -32022, "Unsupported protocol version", Some(json!({"supported": all(), "requested": v}))) }
        if says(&p.headers, "mcp-method") != m { return fail(StatusCode::BAD_REQUEST, &id, -32020, "Mcp-Method header does not match the request", None) }
        if m == "tools/call" && plain_name(says(&p.headers, "mcp-name")) != name { return fail(StatusCode::BAD_REQUEST, &id, -32020, "Mcp-Name header does not match the request", None) }
        if !meta["io.modelcontextprotocol/clientCapabilities"].is_object() { return fail(StatusCode::BAD_REQUEST, &id, -32602, "_meta has no clientCapabilities", None) }
    } else if head == NEW {
        return fail(StatusCode::BAD_REQUEST, &id, -32020, "The request has no protocolVersion in _meta", None);
    } else if !head.is_empty() && !OLD.contains(&head) && m != "initialize" {
        return fail(StatusCode::BAD_REQUEST, &id, -32022, "Unsupported protocol version", Some(json!({"supported": all(), "requested": head})));
    }
    if id.is_null() { return StatusCode::ACCEPTED.into_response() }
    let me = json!({"name": "print-bay", "title": "Print Bay", "version": env!("CARGO_PKG_VERSION")});
    let mut out = match (m.as_str(), modern.is_some()) {
        ("server/discover", true) => json!({"supportedVersions": all(), "capabilities": {"tools": {}}, "instructions": ABOUT, "ttlMs": 3_600_000, "cacheScope": "private"}),
        ("initialize", false) => {
            let v = par["protocolVersion"].as_str().filter(|v| OLD.contains(v)).unwrap_or(OLD[0]);
            json!({"protocolVersion": v, "capabilities": {"tools": {}}, "serverInfo": me, "instructions": ABOUT})
        }
        ("ping", false) => json!({}),
        ("tools/list", new) => {
            let mut v = json!({"tools": serde_json::from_str::<Value>(TOOLS).unwrap_or_default()});
            if new { v["ttlMs"] = json!(3_600_000); v["cacheScope"] = json!("private"); }
            v
        }
        ("tools/call", _) => {
            if !known(&name) { return fail(if modern.is_some() { StatusCode::BAD_REQUEST } else { StatusCode::OK }, &id, -32602, &format!("Unknown tool: {name}"), None) }
            match call(&app, u, &name, par["arguments"].take()).await {
                Ok(c) => json!({"content": c}),
                Err(e) => json!({"content": [{"type": "text", "text": plain(&e)}], "isError": true}),
            }
        }
        (_, new) => return fail(if new { StatusCode::NOT_FOUND } else { StatusCode::OK }, &id, -32601, "Method not found", None),
    };
    if modern.is_some() { out["resultType"] = json!("complete"); out["_meta"] = json!({"io.modelcontextprotocol/serverInfo": me}); }
    Json(json!({"jsonrpc": "2.0", "id": id, "result": out})).into_response()
}
fn known(n: &str) -> bool { !n.is_empty() && n.chars().all(|c| c.is_ascii_lowercase() || c == '_') && TOOLS.contains(&format!("{{\"name\":\"{n}\",")) }

// ---- tools ----
fn text(v: &Value) -> Value { json!({"type": "text", "text": match v { Value::String(s) => s.clone(), v => v.to_string() }}) }
fn printer(app: &App, a: &Value) -> Result<Arc<crate::app::Printer>> {
    let w = a["printer"].as_str().unwrap_or("").trim();
    let l = app.list();
    let mut hit = l.iter().filter(|p| p.id == w || p.name().eq_ignore_ascii_case(w));
    match (hit.next(), hit.next()) {
        (Some(p), None) => Ok(p.clone()),
        (Some(_), _) => bail!("Two printers are called {w}. Use the id."),
        _ => bail!("There is no printer called {w:?}. There are: {}.", l.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")),
    }
}
fn num(a: &Value, k: &str) -> Result<i64> { a[k].as_i64().ok_or_else(|| anyhow!("{k} has to be a whole number.")) }
/// The settings for one print. Without a tray map, Bambu slots are matched by material and colour.
fn opts(app: &App, p: Option<&crate::app::Printer>, f: &library::FileRow, a: &Value) -> Result<StartOpts> {
    let yes = |k: &str, d: bool| a[k].as_bool().unwrap_or(d);
    let plate = a["plate"].as_u64().map(|n| n as u32);
    let mut o = match (a["tray_map"].as_array(), p) {
        (Some(m), _) => StartOpts { plate: plate.unwrap_or(1), use_ams: true, ams_map: m.iter().map(|x| x.as_i64().unwrap_or(-1) as i32).collect(), ..Default::default() },
        (None, Some(p)) if !yes("external_spool", false) => crate::api::orca_opts(app, p, f, &plate.map(|n| n.to_string()).unwrap_or_default())?,
        _ => StartOpts { plate: plate.unwrap_or(1), ..Default::default() },
    };
    (o.level, o.flow_cali, o.timelapse) = (yes("bed_leveling", true), yes("flow_calibration", true), yes("timelapse", false));
    Ok(o)
}
/// Use one of the page's own routes in the agent's name.
async fn ask(app: &Arc<App>, u: &User, m: Method, path: String, body: Option<Value>) -> Result<(String, Bytes)> {
    let mut r = Request::builder().method(m).uri(&path);
    if body.is_some() { r = r.header(header::CONTENT_TYPE, "application/json") }
    let r = r.extension(u.clone()).body(body.map(|b| Body::from(b.to_string())).unwrap_or_default())?;
    // On its own, so that an agent that hangs up does not cut off a print being sent.
    let app = app.clone();
    let work = tokio::spawn(async move {
        let r = crate::api::router(app).oneshot(r).await.unwrap_or_else(|e| match e {});
        let kind = says(r.headers(), "content-type").to_owned();
        let (ok, b) = (r.status().is_success(), axum::body::to_bytes(r.into_body(), 24 << 20).await?);
        if ok { return Ok((kind, b)) }
        let t = String::from_utf8_lossy(&b).into_owned();
        bail!("{}", serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().map(str::to_owned)).unwrap_or(t))
    });
    match tokio::time::timeout(PATIENCE, work).await { Ok(r) => r?, Err(_) => bail!("Still working on it. Look at the printer or the list again in a minute before you repeat this.") }
}
fn enc(s: &str) -> String { url::form_urlencoded::byte_serialize(s.as_bytes()).collect() }

const ADMIN: [&str; 13] = ["list_accounts", "invite", "set_access", "remove_account", "set_password", "sign_out", "upload_key", "list_agent_keys", "make_agent_key", "remove_agent_key", "get_alert_settings", "change_alert_settings", "test_alerts"];
/// An account by its name: number, name, access.
fn account(app: &App, a: &Value) -> Result<(i64, String, String)> {
    let w = a["account"].as_str().unwrap_or("").trim();
    app.db.0.lock().query_row("SELECT id,name,role FROM users WHERE name=?1", [w], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|_| anyhow!("There is no account called {w:?}."))
}
/// Without one of these nobody could open Print Bay's settings again.
fn not_last(app: &App, who: &(i64, String, String)) -> Result<()> {
    let n: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM users WHERE role='full' AND id!=?1", [who.0], |r| r.get(0))?;
    if who.2 == "full" && n == 0 { bail!("{} is the last account with full access.", who.1) }
    Ok(())
}
/// Tell the owner, on the page and wherever sign-ins are reported.
fn tell(app: &Arc<App>, m: String) { let app = app.clone(); tokio::spawn(async move { crate::alerts::send(&app, crate::alerts::Kind::Login, None, &m).await }); }

async fn call(app: &Arc<App>, u: User, tool: &str, a: Value) -> Result<Vec<Value>> {
    if ADMIN.contains(&tool) && !cfg(app).admin { bail!("This is switched off in Print Bay, under Settings, AI agents.") }
    use Method as M;
    let a = if a.is_null() { json!({}) } else { a };
    if !a.is_object() { bail!("arguments has to be an object.") }
    let find = |v: &mut Value, k: &str| if let (Some(s), Some(l)) = (a["search"].as_str().map(str::to_lowercase).filter(|s| !s.is_empty()), v.as_array_mut()) { l.retain(|x| x[k].as_str().is_some_and(|n| n.to_lowercase().contains(&s))) };
    let go = async |m: M, path: String, body: Option<Value>| -> Result<Value> { let b = ask(app, &u, m, path, body).await?.1; Ok(serde_json::from_slice(&b).unwrap_or_default()) };
    let done = |v: Value| if v.as_object().is_some_and(|o| o.is_empty()) { json!("Done.") } else { v };
    let only = |keys: &[&str]| -> Value { Value::Object(keys.iter().filter(|k| !a[**k].is_null()).map(|k| (k.to_string(), a[*k].clone())).collect::<Map<_, _>>()) };
    let v = match tool {
        "list_printers" => json!(app.list().iter().map(|p| {
            let (c, s) = (p.cfg.read(), p.state.lock());
            json!({"id": p.id, "name": c.name, "model": c.model, "kind": c.kind, "status": s.status, "message": s.message, "job": s.job, "heaters": s.heaters, "problems": s.problems,
                "bed_clear": s.bed_clear, "camera": s.camera, "can_control": s.caps.control, "connection": s.route, "offline_since": s.offline_since})
        }).collect::<Vec<_>>()),
        "get_printer" => { let p = printer(app, &a)?; let mut v = json!(*p.state.lock()); v["name"] = json!(p.name()); v["id"] = json!(p.id); v }
        "get_camera" => {
            let p = printer(app, &a)?;
            let (note, b) = match ask(app, &u, M::GET, format!("/api/printers/{}/snap.jpg", p.id), None).await {
                Ok((k, b)) if k == "image/jpeg" => (format!("{} now.", p.name()), b.to_vec()),
                r => match p.cam.newest() {
                    Some((at, b)) => (format!("No live picture. This one is {} minutes old.", (now() - at).max(0) / 60), b.to_vec()),
                    None => return Err(r.err().unwrap_or_else(|| anyhow!("No picture."))),
                },
            };
            return Ok(vec![text(&json!(note)), json!({"type": "image", "mimeType": "image/jpeg", "data": STANDARD.encode(b)})]);
        }
        "get_console" => {
            let mut v = go(M::GET, format!("/api/printers/{}/console", printer(app, &a)?.id), None).await?;
            let n = a["lines"].as_u64().unwrap_or(60) as usize;
            if let Some(l) = v.as_array_mut() { let k = l.len().saturating_sub(n); l.drain(..k); }
            v
        }
        "get_temperatures" => go(M::GET, format!("/api/printers/{}/temps", printer(app, &a)?.id), None).await?,
        "printer_command" => { let mut c = a.clone(); if let Some(o) = c.as_object_mut() { o.remove("printer"); }
            let v = go(M::POST, format!("/api/printers/{}/cmd", printer(app, &a)?.id), Some(c)).await?;
            // Printers report a moment later. Agents are quick enough to act on the old state.
            tokio::time::sleep(Duration::from_millis(400)).await;
            done(v)
        }
        "set_bed_clear" => done(go(M::POST, format!("/api/printers/{}/bed", printer(app, &a)?.id), Some(only(&["clear"]))).await?),
        "list_files" => { let mut v = go(M::GET, "/api/files".into(), None).await?; find(&mut v, "name"); v }
        "upload_file" => {
            let b = match (a["text"].as_str(), a["base64"].as_str()) { (Some(t), None) => t.as_bytes().to_vec(), (None, Some(b)) => STANDARD.decode(b.trim()).map_err(|_| anyhow!("That is not valid base64."))?, _ => bail!("Give the content as text or as base64.") };
            keep(app, &u, a["name"].as_str().unwrap_or(""), a["folder"].as_str(), Body::from(b)).await?
        }
        "rename_file" => done(go(M::PATCH, format!("/api/files/{}", num(&a, "file")?), Some(only(&["name"]))).await?),
        "delete_file" => done(go(M::DELETE, format!("/api/files/{}", num(&a, "file")?), None).await?),
        "check_print" | "start_print" | "copy_to_printer" => {
            let (p, f) = (printer(app, &a)?, library::get(app, num(&a, "file")?)?);
            crate::queue::check(&p, &f)?;
            if tool == "copy_to_printer" { done(go(M::POST, format!("/api/printers/{}/copy", p.id), Some(json!({"file_id": f.id}))).await?) } else {
                let clear = p.state.lock().bed_clear;
                let o = opts(app, Some(&p), &f, &a)?;
                let seen: Vec<String> = crate::shop::precheck(app, &p, &f, &o).into_iter().filter(|c| c.bad).map(|c| c.text).collect();
                if tool == "start_print" { go(M::POST, format!("/api/printers/{}/print", p.id), Some(json!({"file_id": f.id, "opts": o}))).await?; }
                json!({"printer": p.name(), "file": f.name, "started": tool == "start_print", "bed_was_clear": clear, "warnings": seen, "settings": o})
            }
        }
        "list_printer_files" => go(M::GET, format!("/api/printers/{}/files", printer(app, &a)?.id), None).await?,
        "delete_printer_file" => done(go(M::DELETE, format!("/api/printers/{}/files?path={}", printer(app, &a)?.id, enc(a["path"].as_str().unwrap_or(""))), None).await?),
        "list_folder" => go(M::GET, format!("/api/folder?path={}&search={}", enc(a["path"].as_str().unwrap_or("")), enc(a["search"].as_str().unwrap_or(""))), None).await?,
        "open_from_folder" => go(M::POST, "/api/folder/open".into(), Some(only(&["path"]))).await?,
        "make_folder" => go(M::POST, "/api/folder".into(), Some(only(&["path"]))).await?,
        "move_in_folder" => go(M::PATCH, "/api/folder".into(), Some(only(&["from", "to"]))).await?,
        "delete_from_folder" => done(go(M::DELETE, format!("/api/folder?path={}", enc(a["path"].as_str().unwrap_or(""))), None).await?),
        "list_queue" => go(M::GET, "/api/queue".into(), None).await?,
        "queue_print" => {
            let f = library::get(app, num(&a, "file")?)?;
            let p = if a["printer"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("any")) { None } else { Some(printer(app, &a)?) };
            let mut b = only(&["copies", "not_before"]);
            b["printer"] = json!(p.as_ref().map(|p| p.id.as_str()).unwrap_or(crate::queue::ANY));
            b["file_id"] = json!(f.id);
            b["opts"] = json!(opts(app, p.as_deref(), &f, &a)?);
            go(M::POST, "/api/queue".into(), Some(b)).await?
        }
        "change_queue" => done(go(M::PATCH, format!("/api/queue/{}", num(&a, "id")?), Some(only(&["not_before", "copies", "retry"]))).await?),
        "order_queue" => done(go(M::POST, "/api/queue/order".into(), Some(a["ids"].clone())).await?),
        "remove_from_queue" => done(go(M::DELETE, format!("/api/queue/{}", num(&a, "id")?), None).await?),
        "slicer_profiles" => {
            let mut v = go(M::GET, format!("/api/slice/profiles?machine={}", enc(a["machine"].as_str().unwrap_or(""))), None).await?;
            if let Some(o) = v.as_object_mut() { for l in o.values_mut() { if l[0].is_object() { find(l, "name") } } }
            v
        }
        "slice" => {
            let set = only(&["machine", "process", "filaments", "plate", "infill", "walls", "layer", "supports", "brim", "scale", "copies", "orient"]);
            go(M::POST, "/api/slice".into(), Some(json!({"file_id": num(&a, "file")?, "set": set}))).await?
        }
        "slicing_jobs" => go(M::GET, "/api/slice".into(), None).await?,
        "print_history" => {
            let p = if a["printer"].is_null() { String::new() } else { printer(app, &a)?.id.clone() };
            let mut v = go(M::GET, format!("/api/history?printer={p}"), None).await?;
            if let Some(l) = v["rows"].as_array_mut() { l.truncate(a["limit"].as_u64().unwrap_or(20) as usize) }
            v
        }
        "note_print" => done(go(M::PATCH, format!("/api/history/{}", num(&a, "id")?), Some(only(&["reason", "note"]))).await?),
        "insights" => go(M::GET, format!("/api/insights?printer={}", if a["printer"].is_null() { String::new() } else { printer(app, &a)?.id.clone() }), None).await?,
        "list_timelapses" => go(M::GET, "/api/timelapses".into(), None).await?,
        "delete_timelapse" => done(go(M::DELETE, format!("/api/timelapses/{}", num(&a, "id")?), None).await?),
        "list_spools" => go(M::GET, "/api/spools".into(), None).await?,
        "save_spool" => {
            let old = match a["id"].as_i64().filter(|n| *n > 0) { Some(n) => Some(crate::shop::spools(app)?.into_iter().find(|s| s.id == n).ok_or_else(|| anyhow!("There is no spool {n}."))?), None => None };
            let mut b = old.map(|s| json!(s)).unwrap_or_else(|| json!({"weight_g": 1000.0}));
            if let Some(o) = a.as_object() { for (k, v) in o { b[k] = v.clone() } }
            if a["printer"].as_str().is_some_and(|s| !s.is_empty()) { b["printer"] = json!(printer(app, &a)?.id) }
            go(M::POST, "/api/spools".into(), Some(b)).await?
        }
        "delete_spool" => done(go(M::DELETE, format!("/api/spools/{}", num(&a, "id")?), None).await?),
        "maintenance" => go(M::GET, "/api/care".into(), None).await?,
        "maintenance_done" => done(go(M::POST, format!("/api/care/{}", num(&a, "id")?), None).await?),
        "get_printer_settings" => go(M::GET, format!("/api/printers/{}/config", printer(app, &a)?.id), None).await?,
        "change_printer_settings" => {
            let at = format!("/api/printers/{}/config", printer(app, &a)?.id);
            let mut b = go(M::GET, at.clone(), None).await?;
            if let Some(o) = a.as_object() { for (k, v) in o.iter().filter(|x| x.0 != "printer") { if let (Some(d), Some(n)) = (b[k].as_object_mut(), v.as_object()) { d.extend(n.clone()) } else { b[k] = v.clone() } } }
            done(go(M::PUT, at, Some(b)).await?)
        }
        "find_printers" => go(M::POST, "/api/discover".into(), Some(only(&["net"]))).await?,
        "add_printer" => go(M::POST, "/api/printers".into(), Some(a.clone())).await?,
        "remove_printer" => done(go(M::DELETE, format!("/api/printers/{}/config", printer(app, &a)?.id), None).await?),
        "list_settings_copies" => go(M::GET, format!("/api/printers/{}/backups", printer(app, &a)?.id), None).await?,
        "copy_settings" => go(M::POST, format!("/api/printers/{}/backups", printer(app, &a)?.id), None).await?,
        "activity" => { let mut v = go(M::GET, "/api/audit".into(), None).await?; if let Some(l) = v.as_array_mut() { l.truncate(a["limit"].as_u64().unwrap_or(50) as usize) } v }
        "list_accounts" => {
            let c = app.db.0.lock();
            let mut s = c.prepare("SELECT name,role,created,(SELECT json_group_array(json_object('device',agent,'ip',ip,'seen',seen)) FROM sessions WHERE user_id=users.id) FROM users ORDER BY id")?;
            json!(s.query_map([], |r| Ok(json!({"name": r.get::<_, String>(0)?, "access": r.get::<_, String>(1)?, "created": r.get::<_, i64>(2)?, "devices": serde_json::from_str::<Value>(&r.get::<_, String>(3)?).unwrap_or_default()})))?.flatten().collect::<Vec<_>>())
        }
        "invite" => {
            let v = go(M::POST, "/api/users/invite".into(), Some(json!({"view": a["view_only"] == true}))).await?;
            tell(app, format!("{} made a setup code for a new Print Bay account", u.name));
            v
        }
        "set_access" => {
            let (w, to) = (account(app, &a)?, a["access"].as_str().unwrap_or(""));
            if to != "full" { not_last(app, &w)? }
            let v = go(M::POST, format!("/api/users/{}/role", w.0), Some(json!({"role": to}))).await?;
            tell(app, format!("{} changed the access of {} to {to}", u.name, w.1));
            done(v)
        }
        "remove_account" => {
            let w = account(app, &a)?;
            not_last(app, &w)?;
            let v = go(M::DELETE, format!("/api/users/{}", w.0), None).await?;
            tell(app, format!("{} removed the account {}", u.name, w.1));
            done(v)
        }
        "set_password" => {
            let (w, p) = (account(app, &a)?, a["password"].as_str().unwrap_or("").to_owned());
            if p.chars().count() < 10 { bail!("Use a password of at least 10 characters.") }
            let h = app.auth.new_hash(p).await?;
            {
                let c = app.db.0.lock();
                c.execute("UPDATE users SET pass=?1 WHERE id=?2", params![h, w.0])?;
                c.execute("DELETE FROM sessions WHERE user_id=?1", [w.0])?;
            }
            app.db.audit(&u.name, &u.ip, "", &format!("changed the password of {}", w.1), true);
            tell(app, format!("{} changed the password of {}", u.name, w.1));
            json!("Done.")
        }
        "sign_out" => {
            let w = account(app, &a)?;
            app.db.0.lock().execute("DELETE FROM sessions WHERE user_id=?1", [w.0])?;
            app.db.audit(&u.name, &u.ip, "", &format!("signed {} out everywhere", w.1), true);
            json!("Done.")
        }
        "upload_key" => {
            let w = account(app, &a)?;
            let renew = a["renew"] == true;
            if renew { app.db.0.lock().execute("UPDATE users SET api_key=?1 WHERE id=?2", params![auth::random_token(24), w.0])?; }
            app.db.audit(&u.name, &u.ip, "", &format!("{} the upload key of {}", if renew { "renewed" } else { "read" }, w.1), true);
            let k: String = app.db.0.lock().query_row("SELECT api_key FROM users WHERE id=?1", [w.0], |r| r.get(0))?;
            json!({"key": k})
        }
        "list_agent_keys" => go(M::GET, "/api/agents".into(), None).await?["keys"].take(),
        "make_agent_key" => go(M::POST, "/api/agents".into(), Some(only(&["name"]))).await?,
        "remove_agent_key" => done(go(M::DELETE, format!("/api/agents/{}", num(&a, "id")?), None).await?),
        "get_alert_settings" => go(M::GET, "/api/alerts".into(), None).await?,
        "change_alert_settings" => {
            let mut b = go(M::GET, "/api/alerts".into(), None).await?;
            if let Some(o) = a.as_object() { for (k, v) in o { b[k] = v.clone() } }
            done(go(M::PUT, "/api/alerts".into(), Some(b)).await?)
        }
        "test_alerts" => done(go(M::POST, "/api/alerts/test".into(), Some(only(&["id"]))).await?),
        "health" => go(M::GET, "/api/health".into(), None).await?,
        _ => bail!("Unknown tool."),
    };
    Ok(vec![text(&v)])
}

// ---- files ----
async fn keep(app: &Arc<App>, u: &User, name: &str, folder: Option<&str>, body: Body) -> Result<Value> {
    use futures_util::StreamExt;
    if name.trim().is_empty() { bail!("Give the file a name.") }
    let tmp = app.env.data.join("tmp").join(auth::random_token(12));
    let r = async {
        let (mut o, mut n, mut s) = (tokio::fs::File::create(&tmp).await?, 0usize, body.into_data_stream());
        while let Some(c) = s.next().await { let c = c?; n += c.len(); if n > app.env.max_upload { bail!("That file is too big.") } o.write_all(&c).await?; }
        o.flush().await?;
        Ok(())
    }.await;
    if let Err(e) = r { let _ = tokio::fs::remove_file(&tmp).await; return Err(e) }
    if let Some(d) = folder {
        let r = crate::folder::put(app, &tmp, d, name).await;
        let _ = tokio::fs::remove_file(&tmp).await;
        let p = r?;
        app.db.audit(&u.name, &u.ip, "", &format!("uploaded {p} to the folder"), true);
        return Ok(json!({"path": p}))
    }
    let f = library::add(app, tmp, name).await?;
    app.db.audit(&u.name, &u.ip, "", &format!("uploaded {}", f.name), true);
    Ok(json!(f))
}
async fn send_file(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, Path(name): Path<String>, Query(q): Query<HashMap<String, String>>, h: HeaderMap, body: Body) -> Response {
    let u = match enter(&app, &h, a.ip()) { Ok(u) => u, Err(r) => return r };
    match keep(&app, &u, &name, q.get("folder").map(|s| s.as_str()), body).await { Ok(v) => Json(v).into_response(), Err(e) => E::from(e).into_response() }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn at(host: &str, peer: &str, ip: &str, origin: bool) -> bool {
        let c = Agents { on: true, open: true, admin: false, home: "192.168.1.0/24".into() };
        let mut h = HeaderMap::new();
        h.insert(header::HOST, host.parse().unwrap());
        if origin { h.insert(header::ORIGIN, format!("https://{host}").parse().unwrap()); }
        near(&c, &["172.27.90.1".parse().unwrap(), "172.20.0.2".parse().unwrap()], &h, peer.parse().unwrap(), ip)
    }
    #[test]
    fn who_is_near() {
        assert!(at("box.x.ts.net:8450", "172.27.90.1", "100.101.102.103", false)); // Tailscale
        assert!(at("192.168.1.20:8090", "192.168.1.30", "192.168.1.30", false)); // straight from home
        assert!(!at("box.x.ts.net:8450", "172.27.90.1", "100.101.102.103", true)); // a web page
        assert!(!at("print.example.com", "172.20.0.2", "192.168.1.5", false)); // a faked address through the public proxy
        assert!(!at("print.example.com", "172.20.0.2", "100.101.102.103", false));
        assert!(!at("box.x.ts.net", "172.20.0.2", "192.168.1.5", false));
        assert!(!at("box.x.ts.net:8450", "172.27.90.1", "172.27.90.1", false)); // no address passed on
        assert!(!at("evil.example", "192.168.1.30", "192.168.1.30", false)); // a name pointed at us
        assert!(!at("192.168.1.20", "172.27.90.5", "172.27.90.5", false));
        assert!(!at("192.168.1.20", "203.0.113.5", "203.0.113.5", false));
        assert!(!at("192.168.1.20", "100.128.0.1", "100.128.0.1", false)); // just past Tailscale's range
    }
    #[test]
    fn tools_file() {
        let v: Value = serde_json::from_str(TOOLS).unwrap();
        assert!(ADMIN.iter().all(|t| known(t)));
        for t in v.as_array().unwrap() { assert!(known(t["name"].as_str().unwrap()), "{}", t["name"]); }
        assert!(!known("nope") && !known("") && !known("list_printer") && !known("a\",\"b"));
        assert_eq!(plain_name("=?base64?c2xpY2U=?="), "slice");
    }
}

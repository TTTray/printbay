// SPDX-License-Identifier: AGPL-3.0-or-later
use crate::{alerts, app::App, auth::{self, User}, config::*, driver, library, model::*, queue, slice};
use anyhow::{Context, anyhow, bail};
use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Multipart, Path, Query, State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{any, delete, get, post},
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, net::{IpAddr, SocketAddr}, path::Path as FsPath, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

type A = State<Arc<App>>;
pub struct E(anyhow::Error);
impl<T: Into<anyhow::Error>> From<T> for E { fn from(e: T) -> Self { E(e.into()) } }
impl IntoResponse for E {
    fn into_response(self) -> Response { (StatusCode::BAD_REQUEST, Json(json!({"error": plain(&self.0)}))).into_response() }
}
type R<T> = Result<T, E>;
/// Error text for people. The web library adds the address it called, and that can hold a password or token.
pub fn plain(e: &anyhow::Error) -> String {
    let mut s = format!("{e:#}");
    while let Some(i) = s.find(" for url (") {
        let end = s[i..].find("): ").map(|x| i + x + 1).unwrap_or(s.len());
        s.replace_range(i..end, "");
    }
    s
}
fn done() -> R<Json<Value>> { Ok(Json(json!({}))) }
fn pr(app: &App, id: &str) -> anyhow::Result<Arc<crate::app::Printer>> { app.printer(id).ok_or_else(|| anyhow!("That printer no longer exists.")) }

pub fn router(app: Arc<App>) -> Router {
    let big = DefaultBodyLimit::max(app.env.max_upload);
    // What people who are not signed in may send.
    let small = DefaultBodyLimit::max(32 << 10);
    Router::new()
        .route("/api/session", get(session))
        .route("/api/enrol", post(enrol).layer(small.clone()))
        .route("/api/enrol/finish", post(enrol_finish).layer(small.clone()))
        .route("/api/login", post(login).layer(small.clone()))
        .route("/api/login/passkey", post(pk_login).layer(small.clone()))
        .route("/api/login/passkey/finish", post(pk_login_finish).layer(small.clone()))
        .route("/api/logout", post(logout))
        .route("/ws", any(ws))
        .route("/ws/cam/{id}", any(ws_cam))
        .route("/api/printers", post(add_printer))
        .route("/api/printers/order", post(order_printers))
        .route("/api/printers/test", post(test_printer))
        .route("/api/discover", post(discover))
        .route("/api/printers/{id}/config", get(get_cfg).put(put_cfg).delete(del_cfg))
        .route("/api/printers/{id}/snap.jpg", get(snap))
        .route("/api/printers/{id}/last.jpg", get(last_shot))
        .route("/api/printers/{id}/temps", get(temps))
        .route("/api/printers/{id}/console", get(console))
        .route("/api/printers/{id}/cmd", post(cmd))
        .route("/api/printers/{id}/bed", post(bed))
        .route("/api/printers/{id}/print", post(print))
        .route("/api/printers/{id}/copy", post(copy_to))
        .route("/api/printers/{id}/files", get(pfiles).delete(pfile_del))
        .route("/api/printers/{id}/file", get(pfile))
        .route("/api/files", get(files).post(upload).layer(big))
        .route("/api/files/{id}", delete(file_del).patch(file_rename))
        .route("/api/files/{id}/thumb", get(thumb))
        .route("/api/files/{id}/download", get(download))
        .route("/api/queue", get(q_list).post(q_add))
        .route("/api/queue/order", post(q_order))
        .route("/api/queue/{id}", delete(q_del).patch(q_edit))
        .route("/api/history", get(history))
        .route("/api/timelapses", get(lapses))
        .route("/api/timelapses/{id}", get(lapse).delete(lapse_del))
        .route("/api/alerts", get(alerts_get).put(alerts_put))
        .route("/api/alerts/test", post(alerts_test))
        .route("/api/alerts/telegram", post(alerts_find))
        .route("/api/account", get(account))
        .route("/api/account/password", post(password))
        .route("/api/account/key", post(new_key))
        .route("/api/account/sessions/{n}", delete(end_session))
        .route("/api/account/passkeys", post(pk_add))
        .route("/api/account/passkeys/finish", post(pk_add_finish))
        .route("/api/account/passkeys/{id}", delete(pk_del))
        .route("/api/users", get(users))
        .route("/api/users/invite", post(invite))
        .route("/api/users/{id}", delete(user_del))
        .route("/api/audit", get(audit))
        .route("/api/helper", get(helper))
        .route("/api/bambu/{what}", get(bambu_get).post(bambu_post))
        .route("/api/slice", get(slices).post(slice_start))
        .route("/api/slice/profiles", get(profiles).post(profiles_add).layer(DefaultBodyLimit::max(64 << 20)))
        // OrcaSlicer sends files here with its "OctoPrint" printer type.
        .route("/orca/{id}/api/version", get(orca_version))
        .route("/orca/{id}/api/files/local", post(orca_upload).layer(big))
        .route("/health", get(|| async { "ok" }))
        .merge(crate::more::routes())
        .merge(crate::mcp::routes())
        .merge(crate::folder::routes(&app))
        .route("/api/{*rest}", any(|| async { (StatusCode::NOT_FOUND, "Not found") }))
        .fallback(crate::assets::serve)
        .layer(axum::middleware::from_fn(headers))
        .with_state(app)
}
async fn headers(r: axum::extract::Request, n: Next) -> Response {
    let api = r.uri().path().starts_with("/api/");
    let mut r = n.run(r).await;
    let h = r.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    if api { h.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store")); }
    r
}

// ---- sign in ----
#[derive(Deserialize)]
struct Creds { #[serde(default)] name: String, #[serde(default)] password: String, #[serde(default)] code: String, #[serde(default)] totp: String }
fn agent(h: &HeaderMap) -> String { h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").into() }
fn origin(h: &HeaderMap) -> anyhow::Result<()> { if !auth::same_origin(h) { bail!("Request came from another site.") } Ok(()) }

async fn session(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap) -> Json<Value> {
    let ip = auth::client_ip(&app, &h, a.ip());
    Json(json!({"user": auth::session_user(&app, &h, &ip), "setup": auth::user_count(&app) == 0, "passkeys": app.auth.passkeys_on(), "helper": app.worker.on(), "folder": app.env.folder.as_ref().map(|_| &app.env.folder_name), "version": env!("CARGO_PKG_VERSION")}))
}
async fn enrol(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap, Json(c): Json<Creds>) -> R<impl IntoResponse> {
    origin(&h)?;
    let ip = auth::client_ip(&app, &h, a.ip());
    app.auth.attempt(&ip, 6)?;
    let r = auth::enrol_start(&app, &c.code, &c.name, c.password).await;
    if !r.as_ref().is_err_and(|e| e.to_string().contains("setup code")) { app.auth.passed(&ip) }
    Ok(Json(r?))
}
async fn enter(app: &Arc<App>, h: &HeaderMap, peer: IpAddr, ip: &str, user: i64, how: &str, extra: Value) -> R<Response> {
    let name: String = app.db.0.lock().query_row("SELECT name FROM users WHERE id=?1", [user], |r| r.get(0))?;
    let fresh = app.db.0.lock().query_row("SELECT 1 FROM sessions WHERE user_id=?1 AND ip=?2", params![user, ip], |_| Ok(())).is_err();
    let t = auth::open_session(app, user, ip, &agent(h))?;
    app.db.audit(&name, ip, "", &format!("signed in with {how}"), true);
    if fresh {
        let (app, m) = (app.clone(), format!("New sign-in to Print Bay as {name} from {ip}"));
        tokio::spawn(async move { alerts::send(&app, alerts::Kind::Login, None, &m).await });
    }
    Ok(([(header::SET_COOKIE, auth::session_cookie(app, h, peer, &t))], Json(extra)).into_response())
}
async fn enrol_finish(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap, Json(c): Json<Creds>) -> R<Response> {
    origin(&h)?;
    let ip = auth::client_ip(&app, &h, a.ip());
    app.auth.attempt(&ip, 10)?;
    match auth::enrol_finish(&app, &c.code, &c.totp) {
        Ok((id, codes)) => { app.auth.passed(&ip); enter(&app, &h, a.ip(), &ip, id, "a setup code", json!({"recovery": codes})).await }
        Err(e) => Err(e.into()),
    }
}
async fn login(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap, Json(c): Json<Creds>) -> R<Response> {
    origin(&h)?;
    let ip = auth::client_ip(&app, &h, a.ip());
    if c.password.len() > 1000 || c.name.len() > 200 || c.totp.len() > 100 { return Err(anyhow!("Name, password or code is wrong.").into()) }
    let id = auth::login(&app, &ip, c.name.trim(), c.password, &c.totp).await?;
    enter(&app, &h, a.ip(), &ip, id, "password and code", json!({})).await
}
async fn pk_login(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap, Json(c): Json<Creds>) -> R<Json<Value>> {
    origin(&h)?;
    let (t, o) = auth::passkey_login_start(&app, &auth::client_ip(&app, &h, a.ip()), c.name.trim())?;
    Ok(Json(json!({"token": t, "options": o})))
}
#[derive(Deserialize)]
struct PkFin { token: String, cred: webauthn_rs::prelude::PublicKeyCredential }
async fn pk_login_finish(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, h: HeaderMap, Json(c): Json<PkFin>) -> R<Response> {
    origin(&h)?;
    let ip = auth::client_ip(&app, &h, a.ip());
    let id = auth::passkey_login_finish(&app, &ip, &c.token, &c.cred)?;
    enter(&app, &h, a.ip(), &ip, id, "a passkey", json!({})).await
}
async fn logout(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, u: User, h: HeaderMap) -> R<Response> {
    app.db.0.lock().execute("DELETE FROM sessions WHERE hash=?1", [&u.session])?;
    Ok(([(header::SET_COOKIE, auth::cookie(&app, &h, a.ip(), "", 0))], Json(json!({}))).into_response())
}

// ---- live ----
async fn ws(State(app): A, u: User, h: HeaderMap, up: WebSocketUpgrade) -> Response {
    if !auth::same_origin(&h) { return StatusCode::FORBIDDEN.into_response() }
    up.max_message_size(4096).on_upgrade(move |mut s| async move {
        let (mut rx, all) = app.join();
        if s.send(Message::text(all.to_string())).await.is_err() { return }
        let mut t = tokio::time::interval(Duration::from_secs(25));
        loop {
            tokio::select! {
                r = rx.recv() => match r {
                    Ok(m) => if s.send(Message::text(m.to_string())).await.is_err() { return },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return, // the page reconnects and starts clean
                    Err(_) => return,
                },
                m = s.recv() => if !matches!(m, Some(Ok(_))) { return },
                _ = t.tick() => {
                    if !auth::session_alive(&app, &u) { return }
                    if s.send(Message::Ping(Default::default())).await.is_err() { return }
                }
            }
        }
    })
}
async fn ws_cam(State(app): A, u: User, h: HeaderMap, Path(id): Path<String>, up: WebSocketUpgrade) -> R<Response> {
    if !auth::same_origin(&h) { return Ok(StatusCode::FORBIDDEN.into_response()) }
    let p = pr(&app, &id)?;
    if !p.cam.present() { return Err(anyhow!("This printer has no camera.").into()) }
    Ok(up.max_message_size(4096).write_buffer_size(0).on_upgrade(move |s| async move { p.cam.clone().serve(s, || auth::session_alive(&app, &u)).await }))
}
async fn snap(State(app): A, _u: User, Path(id): Path<String>) -> R<Response> {
    let b = pr(&app, &id)?.cam.snapshot(Duration::from_secs(3)).await?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], b).into_response())
}
/// The newest picture however old it is, for a printer that dropped off.
async fn last_shot(State(app): A, _u: User, Path(id): Path<String>) -> R<Response> {
    let Some((at, b)) = pr(&app, &id)?.cam.newest() else { return Ok(StatusCode::NO_CONTENT.into_response()) };
    Ok(([(header::CONTENT_TYPE, "image/jpeg".to_owned()), (header::CACHE_CONTROL, "no-store".into()), (header::HeaderName::from_static("x-taken"), at.to_string())], b).into_response())
}
async fn temps(State(app): A, _u: User, Path(id): Path<String>) -> R<Json<Value>> {
    let p = pr(&app, &id)?;
    let h = p.temps.lock();
    Ok(Json(json!({"start": h.start, "step": crate::app::TEMP_STEP, "series": h.series})))
}
async fn console(State(app): A, _u: User, Path(id): Path<String>) -> R<Json<Value>> { Ok(Json(json!(*pr(&app, &id)?.console.lock()))) }

async fn cmd(State(app): A, u: User, Path(id): Path<String>, Json(c): Json<Cmd>) -> R<Json<Value>> {
    let p = pr(&app, &id)?;
    let r = match &c { Cmd::Power { on, when } => crate::power::command(&app, &p, *on, when).await, c => p.driver.command(&p, c).await };
    let mut what = serde_json::to_string(&c).unwrap_or_default();
    what.truncate(what.char_indices().nth(300).map(|x| x.0).unwrap_or(what.len()));
    app.db.audit(&u.name, &u.ip, &id, &what, r.is_ok());
    tracing::info!(who = %u.name, printer = %id, cmd = %c.name(), ok = r.is_ok(), "command");
    r?;
    done()
}
#[derive(Deserialize)]
struct Bed { clear: bool }
async fn bed(State(app): A, u: User, Path(id): Path<String>, Json(b): Json<Bed>) -> R<Json<Value>> {
    let p = pr(&app, &id)?;
    if b.clear && p.state.lock().status.active() { return Err(anyhow!("A print is running.").into()) }
    app.set_bed_clear(&p, b.clear);
    app.db.audit(&u.name, &u.ip, &id, if b.clear { "bed marked clear" } else { "bed marked in use" }, true);
    done()
}
#[derive(Deserialize)]
struct PrintReq { file_id: i64, #[serde(default)] opts: StartOpts }
async fn print(State(app): A, u: User, Path(id): Path<String>, Json(b): Json<PrintReq>) -> R<Json<Value>> {
    let (p, f) = (pr(&app, &id)?, library::get(&app, b.file_id)?);
    let r = queue::launch(&app, &p, &f, &b.opts).await;
    app.db.audit(&u.name, &u.ip, &id, &format!("print {}", f.name), r.is_ok());
    r?;
    done()
}
async fn copy_to(State(app): A, u: User, Path(id): Path<String>, Json(b): Json<PrintReq>) -> R<Json<Value>> {
    let (p, f) = (pr(&app, &id)?, library::get(&app, b.file_id)?);
    queue::check(&p, &f)?;
    crate::folder::steady(&app, &f)?;
    let r = p.driver.send_file(&p, &library::path(&app, &f), &f.name, false, &b.opts).await;
    app.db.audit(&u.name, &u.ip, &id, &format!("copy {} to printer", f.name), r.is_ok());
    r?;
    done()
}
#[derive(Deserialize)]
struct Fq { #[serde(default)] root: String, #[serde(default)] path: String, #[serde(default)] save: bool }
fn root(r: &str) -> anyhow::Result<&str> { match r { "" | "gcodes" => Ok("gcodes"), "timelapse" => Ok("timelapse"), _ => bail!("Unknown folder.") } }
async fn pfiles(State(app): A, _u: User, Path(id): Path<String>, Query(q): Query<Fq>) -> R<Json<Value>> { Ok(Json(json!(pr(&app, &id)?.driver.files(root(&q.root)?).await?))) }
async fn pfile_del(State(app): A, u: User, Path(id): Path<String>, Query(q): Query<Fq>) -> R<Json<Value>> {
    if q.path.is_empty() || q.path.split('/').any(|s| s.is_empty() || s == "..") { return Err(anyhow!("Bad path.").into()) }
    let r = pr(&app, &id)?.driver.delete(root(&q.root)?, &q.path).await;
    app.db.audit(&u.name, &u.ip, &id, &format!("delete {} from printer", q.path), r.is_ok());
    r?;
    done()
}
async fn pfile(State(app): A, _u: User, Path(id): Path<String>, Query(q): Query<Fq>, h: HeaderMap) -> R<Response> {
    if !(q.path.starts_with("gcodes/") || q.path.starts_with("timelapse/")) { return Err(anyhow!("Unknown folder.").into()) }
    let r = pr(&app, &id)?.driver.fetch(&q.path, h.get(header::RANGE).and_then(|v| v.to_str().ok())).await?;
    let mut o = Response::builder().status(r.status());
    for k in [header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ACCEPT_RANGES] { if let Some(v) = r.headers().get(&k) { o = o.header(k, v) } }
    // Type comes from the name, never from the printer, so nothing it holds can run as a page.
    o = o.header(header::CONTENT_TYPE, match q.path.rsplit('.').next() { Some("png") => "image/png", Some("jpg") => "image/jpeg", Some("mp4") => "video/mp4", _ => "application/octet-stream" })
        .header(header::CACHE_CONTROL, "private, max-age=86400");
    if q.save { o = o.header(header::CONTENT_DISPOSITION, attach(&q.path)) }
    Ok(o.body(Body::from_stream(r.bytes_stream()))?)
}
fn attach(name: &str) -> String {
    let n = name.rsplit('/').next().unwrap_or("file");
    let enc: String = n.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("attachment; filename*=UTF-8''{enc}")
}

// ---- printer settings ----
fn shown(c: &PrinterCfg) -> Value {
    let mut v = json!(c);
    v["secret"] = json!("");
    v["has_secret"] = json!(!c.secret.is_empty());
    v["power"]["secret"] = json!("");
    v["power"]["has_secret"] = json!(!c.power.secret.is_empty());
    v
}
async fn get_cfg(State(app): A, _u: User, Path(id): Path<String>) -> R<Json<Value>> { Ok(Json(shown(&pr(&app, &id)?.cfg.read()))) }
fn tidy(c: &mut PrinterCfg) -> anyhow::Result<()> {
    c.name = c.name.trim().chars().take(40).collect();
    if c.name.is_empty() { bail!("Give the printer a name.") }
    c.address = c.address.trim().to_owned();
    c.serial = c.serial.trim().to_owned();
    c.secret = c.secret.trim().to_owned();
    if c.address.is_empty() && !(c.kind == Kind::Bambu && c.route != BambuRoute::Direct && !c.serial.is_empty()) {
        bail!("{}", if c.kind == Kind::Bambu { "Enter an address, or pick the printer from your Bambu account." } else { "Enter the printer's address." })
    }
    if !c.serial.chars().all(|c| c.is_ascii_alphanumeric()) { bail!("That serial number does not look right.") }
    if !matches!(c.rotate, 0 | 90 | 180 | 270) { c.rotate = 0 }
    c.detect_sensitivity = c.detect_sensitivity.clamp(0.0, 1.0);
    c.idle_heat_minutes = c.idle_heat_minutes.min(1440);
    c.watts = if c.watts.is_finite() { c.watts.clamp(0.0, 5000.0) } else { 0.0 };
    if !matches!(c.power.kind.as_str(), "" | "tasmota" | "shelly" | "moonraker" | "homeassistant") { bail!("Unknown kind of smart plug.") }
    for s in [&mut c.power.address, &mut c.power.secret, &mut c.power.device] { *s = s.trim().to_owned() }
    Ok(())
}
/// One way to write each address, so the same place is recognised however it was typed.
fn place(c: &PrinterCfg) -> String {
    let port = match c.kind { Kind::Klipper => 7125, Kind::Bambu => 8883, Kind::Octoprint => 80 };
    let a = c.address.trim().trim_end_matches('/').to_lowercase();
    if a.is_empty() { return a }
    url::Url::parse(&crate::driver::base_url(&a, port)).ok().and_then(|u| {
        // Klipper's web page passes everything on to 7125, so both lead to the same printer.
        let p = match u.port_or_known_default()? { 80 if c.kind == Kind::Klipper => 7125, p => p };
        Some(format!("{}:{p}", u.host_str()?))
    }).unwrap_or(a)
}
/// The same machine twice would double its history, recordings and alerts.
fn no_twin(app: &App, c: &PrinterCfg) -> anyhow::Result<()> {
    let at = place(c);
    let twin = app.list().into_iter().find(|p| { let o = p.cfg.read(); o.id != c.id && o.kind == c.kind && ((!c.serial.is_empty() && o.serial == c.serial) || (!at.is_empty() && place(&o) == at)) });
    if let Some(p) = twin { bail!("That printer is already here, as {}. Change it under Settings, Printers, Edit.", p.name()) }
    Ok(())
}
async fn add_printer(State(app): A, u: User, Json(mut c): Json<PrinterCfg>) -> R<Json<Value>> {
    tidy(&mut c)?;
    no_twin(&app, &c)?;
    c.id = auth::random_token(6).replace(['-', '_'], "x").to_lowercase();
    c.cert.clear();
    app.save_printer(&c)?;
    app.db.audit(&u.name, &u.ip, &c.id, &format!("added printer {}", c.name), true);
    app.start_printer(c.clone());
    Ok(Json(json!({"id": c.id})))
}
async fn put_cfg(State(app): A, u: User, Path(id): Path<String>, Json(mut c): Json<PrinterCfg>) -> R<Json<Value>> {
    let old = pr(&app, &id)?.cfg.read().clone();
    c.id = id.clone();
    tidy(&mut c)?;
    no_twin(&app, &c)?;
    if c.secret.is_empty() { c.secret = old.secret.clone() }
    crate::power::keep_secret(&mut c.power, &old.power);
    // Saving with a new address forgets the old certificate; otherwise keep trusting only that one.
    c.cert = if c.address == old.address && c.kind == old.kind { old.cert } else { String::new() };
    app.save_printer(&c)?;
    app.db.audit(&u.name, &u.ip, &id, "changed printer settings", true);
    app.start_printer(c);
    done()
}
async fn del_cfg(State(app): A, u: User, Path(id): Path<String>) -> R<Json<Value>> {
    pr(&app, &id)?;
    app.remove_printer(&id)?;
    { let c = app.db.0.lock(); c.execute("UPDATE spools SET printer='', slot='' WHERE printer=?1", [&id])?; c.execute("DELETE FROM care WHERE printer=?1", [&id])?; }
    {
        let c = app.db.0.lock();
        c.execute("DELETE FROM queue WHERE printer=?1", [&id])?;
        // Nobody will see how a running print ends, so it must not stay open for ever.
        c.execute("DELETE FROM history WHERE printer=?1 AND ended IS NULL", [&id])?;
        for k in ["off", "bed_clear", "bed_job", "backup", "pace"] { c.execute("DELETE FROM kv WHERE k=?1", [format!("{k}:{id}")])?; }
    }
    let _ = std::fs::remove_file(app.env.data.join("last").join(format!("{id}.jpg")));
    for f in std::fs::read_dir(app.env.data.join("tmp"))?.flatten() { if f.file_name().to_string_lossy().starts_with(&format!("{id}-")) { let _ = std::fs::remove_file(f.path()); } }
    app.changed("history");
    app.db.audit(&u.name, &u.ip, &id, "removed printer", true);
    done()
}
async fn order_printers(State(app): A, _u: User, Json(ids): Json<Vec<String>>) -> R<Json<Value>> {
    { let c = app.db.0.lock(); for (i, id) in ids.iter().enumerate() { c.execute("UPDATE printers SET pos=?1 WHERE id=?2", params![i as i64, id])?; } }
    app.printers.write().sort_by_key(|p| ids.iter().position(|i| *i == p.id).unwrap_or(usize::MAX));
    app.resync();
    done()
}
async fn probe(http: &reqwest::Client, c: &PrinterCfg) -> anyhow::Result<Value> {
    match c.kind {
        Kind::Klipper => {
            let mut r = http.get(format!("{}/printer/info", driver::base_url(&c.address, 7125))).timeout(Duration::from_secs(6));
            if !c.secret.is_empty() { r = r.header("X-Api-Key", &c.secret) }
            let r = r.send().await.map_err(|_| anyhow!("Nothing answered at that address."))?;
            if r.status() == 401 { bail!("Moonraker wants an API key.") }
            let v: Value = r.json().await.context("That is not a Klipper printer.")?;
            Ok(json!({"name": v["result"]["hostname"], "state": v["result"]["state_message"]}))
        }
        Kind::Bambu => {
            let (_, cn) = tokio::time::timeout(Duration::from_secs(6), driver::bambu::peek_cert(&c.address, 8883)).await.map_err(|_| anyhow!("Nothing answered at that address."))?.map_err(|_| anyhow!("Nothing answered at that address."))?;
            Ok(json!({"name": "Bambu Lab", "serial": cn}))
        }
        Kind::Octoprint => {
            let r = http.get(format!("{}/api/version", driver::base_url(&c.address, 80))).header("X-Api-Key", &c.secret).timeout(Duration::from_secs(6)).send().await.map_err(|_| anyhow!("Nothing answered at that address."))?;
            if r.status() == 403 { bail!("OctoPrint refused the API key.") }
            let v: Value = r.json().await.context("That is not OctoPrint.")?;
            Ok(json!({"name": v["text"]}))
        }
    }
}
async fn test_printer(State(app): A, _u: User, Json(mut c): Json<PrinterCfg>) -> R<Json<Value>> {
    // The page never gets the saved key back, so use it here, but only at the address it was saved for.
    if let Some(p) = app.printer(&c.id).filter(|_| c.secret.is_empty()) { let o = p.cfg.read(); if o.kind == c.kind && place(&o) == place(&c) { c.secret = o.secret.clone() } }
    Ok(Json(probe(&app.http, &c).await?))
}
#[derive(Deserialize)]
struct Disc { #[serde(default)] net: String }
async fn discover(State(app): A, u: User, Json(d): Json<Disc>) -> R<Json<Value>> {
    let text = if d.net.trim().is_empty() { u.ip.clone() } else { d.net.trim().split('/').next().unwrap_or("").to_owned() };
    let ip: std::net::Ipv4Addr = text.parse().map_err(|_| anyhow!("Enter an address on the printers' network, like 192.168.1.1."))?;
    if !ip.is_private() { return Err(anyhow!("Enter an address on your home network, like 192.168.1.1.").into()) }
    let o = ip.octets();
    let mut set = tokio::task::JoinSet::new();
    for i in 1..255u8 {
        for (port, kind) in [(7125u16, Kind::Klipper), (8883, Kind::Bambu)] {
            let ip = std::net::Ipv4Addr::new(o[0], o[1], o[2], i);
            set.spawn(async move { tokio::time::timeout(Duration::from_millis(2500), tokio::net::TcpStream::connect((ip, port))).await.ok()?.ok().map(|_| (ip, kind)) });
        }
    }
    let mut found = vec![];
    while let Some(r) = set.join_next().await { if let Ok(Some(x)) = r { found.push(x) } }
    found.sort_by_key(|x| x.0);
    let have: Vec<String> = app.list().iter().map(|p| p.cfg.read().address.clone()).collect();
    let mut out = vec![];
    for (ip, kind) in found {
        let c = PrinterCfg { kind, address: ip.to_string(), ..Default::default() };
        if let Ok(v) = probe(&app.http, &c).await {
            out.push(json!({"address": c.address, "kind": c.kind, "name": v["name"], "serial": v["serial"], "added": have.iter().any(|h| h.starts_with(&c.address))}));
        }
    }
    Ok(Json(json!(out)))
}

// ---- library ----
async fn files(State(app): A, _u: User) -> R<Json<Value>> { Ok(Json(json!(library::list(&app)?))) }
pub struct Got { pub path: std::path::PathBuf, pub name: String, fields: HashMap<String, String> }
pub async fn receive(app: &App, mut m: Multipart) -> anyhow::Result<Got> {
    let path = app.env.data.join("tmp").join(auth::random_token(12));
    let mut name = None;
    let mut fields = HashMap::new();
    let r = async {
        while let Some(mut f) = m.next_field().await? {
            if let Some(n) = f.file_name().map(str::to_owned) {
                let mut o = tokio::fs::File::create(&path).await?;
                while let Some(c) = f.chunk().await? { o.write_all(&c).await? }
                o.flush().await?;
                name = Some(n);
            } else {
                let k = f.name().unwrap_or("").to_owned();
                let mut v = vec![];
                while let Some(c) = f.chunk().await? { v.extend_from_slice(&c); if v.len() > 65536 { bail!("Too much text.") } }
                fields.insert(k, String::from_utf8_lossy(&v).into_owned());
            }
        }
        Ok(())
    }.await;
    match (r, name) {
        (Ok(()), Some(name)) => Ok(Got { path, name, fields }),
        (r, _) => { let _ = tokio::fs::remove_file(&path).await; r.context("The upload was interrupted")?; bail!("No file was sent.") }
    }
}
async fn upload(State(app): A, u: User, m: Multipart) -> R<Json<Value>> {
    let g = receive(&app, m).await?;
    let f = library::add(&app, g.path, &g.name).await?;
    app.db.audit(&u.name, &u.ip, "", &format!("uploaded {}", f.name), true);
    Ok(Json(json!(f)))
}
async fn file_del(State(app): A, u: User, Path(id): Path<i64>) -> R<Json<Value>> {
    let n = library::get(&app, id)?.name;
    library::remove(&app, id)?;
    app.db.audit(&u.name, &u.ip, "", &format!("deleted {n}"), true);
    done()
}
#[derive(Deserialize)]
struct Rename { name: String }
async fn file_rename(State(app): A, _u: User, Path(id): Path<i64>, Json(r): Json<Rename>) -> R<Json<Value>> {
    let f = library::get(&app, id)?;
    if !f.folder.is_empty() { return Err(anyhow!("This file is in the {} folder. Rename it there.", app.env.folder_name).into()) }
    let ext = if f.name.to_lowercase().ends_with(".gcode.3mf") { ".gcode.3mf".into() } else { f.name.rfind('.').map(|i| f.name[i..].to_owned()).unwrap_or_default() };
    let mut n = library::clean_name(&r.name);
    if !n.to_lowercase().ends_with(&ext.to_lowercase()) { n += &ext }
    app.db.0.lock().execute("UPDATE files SET name=?1 WHERE id=?2", params![n, id])?;
    app.changed("files");
    done()
}
pub async fn send_file(p: &FsPath, ctype: &str, h: &HeaderMap, save: Option<&str>) -> anyhow::Result<Response> {
    let mut f = tokio::fs::File::open(p).await.map_err(|_| anyhow!("That file is missing."))?;
    let m = f.metadata().await?;
    let len = m.len();
    // Numbers get used again after a delete, but not the name on disk, its time and its size together. Browsers must ask before using their copy.
    let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let tag = format!("\"{}\"", &auth::sha(&format!("{} {at} {len}", p.display()))[..24]);
    let says = |k| h.get(k).and_then(|v| v.to_str().ok());
    if says(header::IF_NONE_MATCH).is_some_and(|v| v.contains(&tag)) { return Ok(Response::builder().status(304).header(header::ETAG, tag).header(header::CACHE_CONTROL, "private, no-cache").body(Body::empty())?) }
    let range = h.get(header::RANGE).filter(|_| says(header::IF_RANGE).is_none_or(|v| v == tag)).and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix("bytes=")).filter(|r| !r.contains(',')).and_then(|r| {
        let (a, b) = r.split_once('-')?;
        match (a.parse::<u64>(), b.parse::<u64>()) { (Ok(a), Ok(b)) => Some((a, b.min(len.checked_sub(1)?))), (Ok(a), _) => Some((a, len.checked_sub(1)?)), (_, Ok(n)) => Some((len.saturating_sub(n), len.checked_sub(1)?)), _ => None }
    });
    let mut r = Response::builder().header(header::CONTENT_TYPE, ctype).header(header::ACCEPT_RANGES, "bytes").header(header::ETAG, tag).header(header::CACHE_CONTROL, "private, no-cache");
    if let Some(n) = save { r = r.header(header::CONTENT_DISPOSITION, attach(n)) }
    let (a, n) = match range {
        Some((a, b)) if a <= b => { r = r.status(206).header(header::CONTENT_RANGE, format!("bytes {a}-{b}/{len}")); (a, b - a + 1) }
        Some(_) => return Ok(Response::builder().status(416).header(header::CONTENT_RANGE, format!("bytes */{len}")).body(Body::empty())?),
        None => (0, len),
    };
    f.seek(std::io::SeekFrom::Start(a)).await?;
    Ok(r.header(header::CONTENT_LENGTH, n).body(Body::from_stream(tokio_util::io::ReaderStream::with_capacity(f.take(n), 64 * 1024)))?)
}
async fn thumb(State(app): A, _u: User, Path(id): Path<i64>, h: HeaderMap) -> R<Response> {
    let f = library::get(&app, id)?;
    Ok(send_file(&library::thumb_path(&app, &f), "image/png", &h, None).await?)
}
async fn download(State(app): A, _u: User, Path(id): Path<i64>, h: HeaderMap) -> R<Response> {
    let f = library::get(&app, id)?;
    Ok(send_file(&library::path(&app, &f), "application/octet-stream", &h, Some(&f.name)).await?)
}

// ---- queue ----
async fn q_list(State(app): A, _u: User) -> R<Json<Value>> { Ok(Json(json!(queue::list(&app)?))) }
#[derive(Deserialize)]
struct QAdd { printer: String, file_id: i64, #[serde(default)] not_before: i64, #[serde(default = "one")] copies: i64, #[serde(default)] opts: StartOpts }
fn one() -> i64 { 1 }
async fn q_add(State(app): A, u: User, Json(q): Json<QAdd>) -> R<Json<Value>> {
    let id = queue::add(&app, &q.printer, q.file_id, q.not_before, q.copies, &q.opts)?;
    app.db.audit(&u.name, &u.ip, if q.printer == queue::ANY { "" } else { &q.printer }, "added to queue", true);
    Ok(Json(json!({"id": id})))
}
async fn q_del(State(app): A, _u: User, Path(id): Path<i64>) -> R<Json<Value>> {
    let n = app.db.0.lock().execute("DELETE FROM queue WHERE id=?1 AND state!='sending'", [id])?;
    app.changed("queue");
    if n == 0 { return Err(anyhow!("That job is already being sent.").into()) }
    done()
}
#[derive(Deserialize)]
struct QEdit { not_before: Option<i64>, copies: Option<i64>, #[serde(default)] retry: bool }
async fn q_edit(State(app): A, _u: User, Path(id): Path<i64>, Json(q): Json<QEdit>) -> R<Json<Value>> {
    {
        let c = app.db.0.lock();
        if let Some(t) = q.not_before { c.execute("UPDATE queue SET not_before=?1 WHERE id=?2", params![t.max(0), id])?; }
        if let Some(n) = q.copies { if !(1..=99).contains(&n) { return Err(anyhow!("Copies must be between 1 and 99.").into()) } c.execute("UPDATE queue SET copies=?1 WHERE id=?2", params![n, id])?; }
        if q.retry { c.execute("UPDATE queue SET state='waiting', note='' WHERE id=?1 AND state='failed'", [id])?; }
    }
    app.changed("queue");
    app.queue_wake.notify_one();
    done()
}
async fn q_order(State(app): A, _u: User, Json(ids): Json<Vec<i64>>) -> R<Json<Value>> {
    { let c = app.db.0.lock(); for (i, id) in ids.iter().enumerate() { c.execute("UPDATE queue SET pos=?1 WHERE id=?2", params![i as i64, id])?; } }
    app.changed("queue");
    done()
}

// ---- history and timelapses ----
#[derive(Deserialize)]
struct Hq { #[serde(default)] printer: String, #[serde(default)] before: i64 }
async fn history(State(app): A, _u: User, Query(q): Query<Hq>) -> R<Json<Value>> {
    let c = app.db.0.lock();
    let before = if q.before > 0 { q.before } else { i64::MAX };
    let costs: crate::shop::Costs = app.db.get_with(&c, "costs").unwrap_or_default();
    let watts: HashMap<String, f64> = app.list().iter().map(|p| (p.id.clone(), p.cfg.read().watts)).collect();
    let mut s = c.prepare("SELECT id,printer,file,status,started,ended,print_s,filament_mm,weight_g,material,reason,note,layer,layers,progress,temps,snap!='',price_kg FROM history WHERE (?1='' OR printer=?1) AND started<?2 ORDER BY started DESC LIMIT 100")?;
    let rows: Vec<Value> = s.query_map(params![q.printer, before], |r| {
        let (p, secs, g): (String, f64, f64) = (r.get(1)?, r.get(6)?, r.get(8)?);
        let cost = costs.of(g, r.get(17)?, secs, watts.get(&p).copied().unwrap_or(0.0));
        Ok(json!({"id":r.get::<_,i64>(0)?,"printer":p,"file":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?,
        "started":r.get::<_,i64>(4)?,"ended":r.get::<_,Option<i64>>(5)?,"print_s":secs,"mm":r.get::<_,f64>(7)?,"g":g,"cost":cost,"material":r.get::<_,String>(9)?,"reason":r.get::<_,String>(10)?,"note":r.get::<_,String>(11)?,
        "layer":r.get::<_,Option<i64>>(12)?,"layers":r.get::<_,Option<i64>>(13)?,"progress":r.get::<_,Option<f64>>(14)?,"temps":r.get::<_,String>(15)?,"snap":r.get::<_,bool>(16)?}))
    })?.flatten().collect();
    let mut s = c.prepare("SELECT printer,SUM(print_s),SUM(weight_g*COALESCE(price_kg,?2))/1000.0 FROM history WHERE (?1='' OR printer=?1) AND status!='printing' GROUP BY printer")?;
    let cost: f64 = s.query_map(params![q.printer, costs.price_kg], |r| Ok(r.get::<_,f64>(2)? + costs.kwh * watts.get(&r.get::<_,String>(0)?).copied().unwrap_or(0.0) / 1000.0 * r.get::<_,f64>(1)? / 3600.0))?.flatten().sum();
    let tot = c.query_row("SELECT COUNT(*),COALESCE(SUM(status='complete'),0),COALESCE(SUM(print_s),0),COALESCE(SUM(filament_mm),0),COALESCE(SUM(weight_g),0) FROM history WHERE (?1='' OR printer=?1) AND status!='printing'", [&q.printer],
        |r| Ok(json!({"jobs":r.get::<_,i64>(0)?,"ok":r.get::<_,i64>(1)?,"print_s":r.get::<_,f64>(2)?,"mm":r.get::<_,f64>(3)?,"g":r.get::<_,f64>(4)?})))?;
    let mut s = c.prepare("SELECT strftime('%Y-%W',started,'unixepoch','localtime') w, MIN(started), SUM(print_s) FROM history WHERE (?1='' OR printer=?1) AND started>?2 GROUP BY w ORDER BY w")?;
    let weeks: Vec<Value> = s.query_map(params![q.printer, now() - 26 * 7 * 86400], |r| Ok(json!({"at":r.get::<_,i64>(1)?,"s":r.get::<_,f64>(2)?})))?.flatten().collect();
    Ok(Json(json!({"rows":rows,"total":tot,"weeks":weeks,"cost": (cost > 0.0).then(|| r2(cost)),"currency":costs.currency})))
}
async fn lapses(State(app): A, _u: User) -> R<Json<Value>> {
    let c = app.db.0.lock();
    let mut s = c.prepare("SELECT id,printer,title,created,frames,size FROM timelapses ORDER BY created DESC")?;
    Ok(Json(json!(s.query_map([], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"printer":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?,"frames":r.get::<_,i64>(4)?,"size":r.get::<_,i64>(5)?})))?.flatten().collect::<Vec<_>>())))
}
async fn lapse(State(app): A, _u: User, Path(id): Path<i64>, Query(q): Query<Fq>, h: HeaderMap) -> R<Response> {
    let (p, t): (String, String) = app.db.0.lock().query_row("SELECT path,title FROM timelapses WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let name = format!("{}.mp4", t.trim_end_matches(".gcode"));
    Ok(send_file(&app.env.data.join("timelapse").join(p), "video/mp4", &h, q.save.then_some(name.as_str())).await?)
}
async fn lapse_del(State(app): A, _u: User, Path(id): Path<i64>) -> R<Json<Value>> {
    let p: String = app.db.0.lock().query_row("SELECT path FROM timelapses WHERE id=?1", [id], |r| r.get(0))?;
    app.db.0.lock().execute("DELETE FROM timelapses WHERE id=?1", [id])?;
    let _ = tokio::fs::remove_file(app.env.data.join("timelapse").join(p)).await;
    app.changed("timelapses");
    done()
}

// ---- alerts ----
async fn alerts_get(State(app): A, _u: User) -> Json<Value> {
    let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
    let mut v = json!(c);
    let bots = app.bots.lock();
    for (x, o) in v["channels"].as_array_mut().into_iter().flatten().zip(&c.channels) {
        x["token"] = json!("");
        x["has_token"] = json!(!o.token.is_empty());
        x["has_url"] = json!(!o.url.is_empty());
        if !matches!(o.kind.as_str(), "ntfy" | "gotify") { x["url"] = json!("") } // these addresses are secrets themselves
        x["trouble"] = json!(bots.get(&o.id));
    }
    Json(v)
}
async fn alerts_put(State(app): A, u: User, Json(mut c): Json<AlertCfg>) -> R<Json<Value>> {
    alerts::tidy(&mut c, &app.db.get("alerts").unwrap_or_default())?;
    app.db.set("alerts", &c)?;
    app.alerts_changed.notify_one();
    app.db.audit(&u.name, &u.ip, "", "changed alert settings", true);
    done()
}
#[derive(Deserialize, Default)]
struct Which { #[serde(default)] id: String }
#[derive(Deserialize)]
struct Tok { token: String }
async fn alerts_find(State(app): A, _u: User, Json(t): Json<Tok>) -> R<Json<Value>> { Ok(Json(crate::bot::find(&app, t.token.trim()).await?)) }
async fn alerts_test(State(app): A, _u: User, Json(w): Json<Which>) -> R<Json<Value>> {
    let c: AlertCfg = app.db.get("alerts").unwrap_or_default();
    let l: Vec<_> = c.channels.iter().filter(|c| w.id.is_empty() || c.id == w.id).collect();
    if l.is_empty() { return Err(anyhow!("Add a service first, then save.").into()) }
    for c in l { alerts::deliver(&app, c, if c.commands { "Print Bay can reach you here. Send /help to see what you can ask." } else { "Print Bay can reach you here." }, None, &[]).await?; }
    done()
}

// ---- account ----
async fn account(State(app): A, u: User) -> R<Json<Value>> {
    let c = app.db.0.lock();
    let (key, rec): (String, String) = c.query_row("SELECT api_key,recovery FROM users WHERE id=?1", [u.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut s = c.prepare("SELECT rowid,created,seen,ip,agent,hash=?2 FROM sessions WHERE user_id=?1 ORDER BY seen DESC")?;
    let ses: Vec<Value> = s.query_map(params![u.id, u.session], |r| Ok(json!({"n":r.get::<_,i64>(0)?,"created":r.get::<_,i64>(1)?,"seen":r.get::<_,i64>(2)?,"ip":r.get::<_,String>(3)?,"agent":r.get::<_,String>(4)?,"here":r.get::<_,bool>(5)?})))?.flatten().collect();
    let mut s = c.prepare("SELECT id,label,created FROM passkeys WHERE user_id=?1")?;
    let pk: Vec<Value> = s.query_map([u.id], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"label":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?})))?.flatten().collect();
    Ok(Json(json!({"name":u.name,"api_key": if u.role == "full" { key } else { String::new() },"recovery_left":serde_json::from_str::<Vec<String>>(&rec).map(|v| v.len()).unwrap_or(0),"sessions":ses,"passkeys":pk})))
}
#[derive(Deserialize)]
struct Pw { password: String, totp: String, new: String }
async fn password(State(app): A, u: User, Json(p): Json<Pw>) -> R<Json<Value>> {
    if p.new.chars().count() < 10 { return Err(anyhow!("Use a password of at least 10 characters.").into()) }
    auth::login(&app, &u.ip, &u.name, p.password, &p.totp).await.map_err(|_| anyhow!("Current password or code is wrong."))?;
    let h = app.auth.new_hash(p.new).await?;
    let c = app.db.0.lock();
    c.execute("UPDATE users SET pass=?1 WHERE id=?2", params![h, u.id])?;
    c.execute("DELETE FROM sessions WHERE user_id=?1 AND hash!=?2", params![u.id, u.session])?;
    drop(c);
    app.db.audit(&u.name, &u.ip, "", "changed password, other devices signed out", true);
    done()
}
async fn new_key(State(app): A, u: User) -> R<Json<Value>> {
    app.db.0.lock().execute("UPDATE users SET api_key=?1 WHERE id=?2", params![auth::random_token(24), u.id])?;
    app.db.audit(&u.name, &u.ip, "", "new upload key", true);
    done()
}
async fn end_session(State(app): A, u: User, Path(n): Path<i64>) -> R<Json<Value>> { app.db.0.lock().execute("DELETE FROM sessions WHERE rowid=?1 AND user_id=?2", params![n, u.id])?; done() }
async fn pk_add(State(app): A, u: User) -> R<Json<Value>> { Ok(Json(json!(auth::passkey_add_start(&app, &u)?))) }
#[derive(Deserialize)]
struct PkAdd { #[serde(default)] label: String, cred: webauthn_rs::prelude::RegisterPublicKeyCredential }
async fn pk_add_finish(State(app): A, u: User, Json(p): Json<PkAdd>) -> R<Json<Value>> {
    auth::passkey_add_finish(&app, &u, &p.label, &p.cred)?;
    app.db.audit(&u.name, &u.ip, "", "added a passkey", true);
    done()
}
async fn pk_del(State(app): A, u: User, Path(id): Path<i64>) -> R<Json<Value>> { app.db.0.lock().execute("DELETE FROM passkeys WHERE id=?1 AND user_id=?2", params![id, u.id])?; done() }
async fn users(State(app): A, u: User) -> R<Json<Value>> {
    let c = app.db.0.lock();
    let mut s = c.prepare("SELECT id,name,created,role FROM users ORDER BY id")?;
    Ok(Json(json!(s.query_map([], |r| Ok(json!({"id":r.get::<_,i64>(0)?,"name":r.get::<_,String>(1)?,"created":r.get::<_,i64>(2)?,"role":r.get::<_,String>(3)?,"you":r.get::<_,i64>(0)?==u.id})))?.flatten().collect::<Vec<_>>())))
}
#[derive(Deserialize, Default)]
struct Inv { #[serde(default)] view: bool }
async fn invite(State(app): A, u: User, Json(i): Json<Inv>) -> R<Json<Value>> {
    let c = auth::make_invite(&app, i.view)?;
    app.db.audit(&u.name, &u.ip, "", "created a setup code", true);
    Ok(Json(json!({"code": c})))
}
async fn user_del(State(app): A, u: User, Path(id): Path<i64>) -> R<Json<Value>> {
    if id == u.id { return Err(anyhow!("You cannot remove yourself.").into()) }
    app.db.0.lock().execute("DELETE FROM users WHERE id=?1", [id])?;
    app.db.audit(&u.name, &u.ip, "", "removed a user", true);
    done()
}
async fn audit(State(app): A, _u: User) -> R<Json<Value>> {
    let c = app.db.0.lock();
    let mut s = c.prepare("SELECT at,who,ip,printer,action,ok FROM audit ORDER BY id DESC LIMIT 200")?;
    Ok(Json(json!(s.query_map([], |r| Ok(json!({"at":r.get::<_,i64>(0)?,"who":r.get::<_,String>(1)?,"ip":r.get::<_,String>(2)?,"printer":r.get::<_,String>(3)?,"action":r.get::<_,String>(4)?,"ok":r.get::<_,bool>(5)?})))?.flatten().collect::<Vec<_>>())))
}

// ---- helper ----
async fn helper(State(app): A, _u: User) -> Json<Value> {
    if !app.worker.on() { return Json(json!({"on": false})) }
    match app.worker.json(&app.http, reqwest::Method::GET, "/status", None).await {
        Ok(mut v) => { v["on"] = json!(true); Json(v) }
        Err(e) => Json(json!({"on": true, "error": plain(&e)})),
    }
}
async fn bambu_get(State(app): A, _u: User, Path(w): Path<String>) -> R<Json<Value>> {
    if !matches!(w.as_str(), "status" | "devices" | "signin") { return Err(anyhow!("Unknown request.").into()) }
    let mut v = app.worker.json(&app.http, reqwest::Method::GET, &format!("/bambu/{w}"), None).await?;
    if w == "devices" {
        let have: Vec<String> = app.list().iter().map(|p| p.cfg.read().serial.clone()).collect();
        for d in v.as_array_mut().into_iter().flatten() { d["added"] = json!(d["serial"].as_str().is_some_and(|s| have.iter().any(|h| h == s))) }
    }
    Ok(Json(v))
}
async fn bambu_post(State(app): A, u: User, Path(w): Path<String>, Json(b): Json<Value>) -> R<Json<Value>> {
    if !matches!(w.as_str(), "install" | "signin" | "signout") { return Err(anyhow!("Unknown request.").into()) }
    let mut r = app.worker.req(&app.http, reqwest::Method::POST, &format!("/bambu/{w}"))?.timeout(Duration::from_secs(300));
    r = r.json(&b);
    let r = app.worker.go(r).await;
    app.db.audit(&u.name, &u.ip, "", &format!("Bambu account: {w}"), r.is_ok());
    let v: Value = r?.json().await.unwrap_or_default();
    Ok(Json(v))
}
async fn slices(State(app): A, _u: User) -> Json<Value> { Json(json!(*app.slices.lock())) }
#[derive(Deserialize)]
struct SliceReq { file_id: i64, set: Value }
async fn slice_start(State(app): A, u: User, Json(s): Json<SliceReq>) -> R<Json<Value>> {
    let id = slice::start(&app, s.file_id, s.set)?;
    app.db.audit(&u.name, &u.ip, "", "started slicing", true);
    Ok(Json(json!({"id": id})))
}
async fn profiles(State(app): A, _u: User, Query(q): Query<HashMap<String, String>>) -> R<Json<Value>> {
    let r = app.worker.req(&app.http, reqwest::Method::GET, "/profiles")?.query(&[("machine", q.get("machine").map(|s| s.as_str()).unwrap_or(""))]).timeout(Duration::from_secs(60));
    Ok(Json(app.worker.go(r).await?.json().await?))
}
async fn profiles_add(State(app): A, u: User, m: Multipart) -> R<Json<Value>> {
    let g = receive(&app, m).await?;
    let b = tokio::fs::read(&g.path).await?;
    let _ = tokio::fs::remove_file(&g.path).await;
    let r = app.worker.go(app.worker.req(&app.http, reqwest::Method::POST, "/profiles")?.header("x-name", library::clean_name(&g.name).chars().filter(|c| c.is_ascii_graphic()).collect::<String>()).body(b).timeout(Duration::from_secs(60))).await?;
    app.db.audit(&u.name, &u.ip, "", "added slicer profiles", true);
    Ok(Json(r.json().await?))
}

// ---- OrcaSlicer ----
fn orca_user(app: &App, h: &HeaderMap, peer: IpAddr) -> anyhow::Result<User> {
    let ip = auth::client_ip(app, h, peer);
    app.auth.gate(&ip)?;
    auth::api_key_user(app, h, &ip).ok_or_else(|| { app.auth.failed(&ip, 10); anyhow!("Wrong API key.") })
}
async fn orca_version(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, Path(id): Path<String>, h: HeaderMap) -> Response {
    if orca_user(&app, &h, a.ip()).is_err() { return (StatusCode::FORBIDDEN, "Wrong API key.").into_response() }
    if app.printer(&id).is_none() { return (StatusCode::NOT_FOUND, "No such printer.").into_response() }
    Json(json!({"api":"0.1","server":"1.10.0","text":"OctoPrint 1.10.0 (Print Bay)"})).into_response()
}
/// OrcaSlicer names no filament slots, so match them by material and colour. Never guess: a wrong slot ruins a print.
pub fn orca_opts(app: &App, p: &crate::app::Printer, f: &library::FileRow, plate: &str) -> anyhow::Result<StartOpts> {
    let o = StartOpts { level: true, flow_cali: true, ..Default::default() };
    if p.cfg.read().kind != Kind::Bambu { return Ok(o) }
    let have: Vec<u32> = f.meta.plates.iter().map(|x| x.n).collect();
    let plate = match plate.trim().parse::<u32>() {
        Ok(n) if have.contains(&n) || have.is_empty() => n,
        Ok(n) => bail!("The file has no plate {n}."),
        Err(_) => have.first().copied().unwrap_or(1),
    };
    let o = StartOpts { plate, ..o };
    if let Some(o) = crate::shop::fit(app, p, f, &o) { return Ok(o) }
    let why: Vec<String> = crate::shop::precheck(app, p, f, &o).into_iter().filter(|c| c.bad).map(|c| c.text).collect();
    bail!("{}", if why.is_empty() { "No loaded filament matches the file. Start it from Print Bay and pick the slot.".to_owned() } else { why.join(" ") })
}
async fn orca_upload(State(app): A, ConnectInfo(a): ConnectInfo<SocketAddr>, Path(id): Path<String>, h: HeaderMap, m: Multipart) -> Response {
    let u = match orca_user(&app, &h, a.ip()) { Ok(u) => u, Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response() };
    let r: anyhow::Result<String> = async {
        let p = pr(&app, &id)?;
        let g = receive(&app, m).await?;
        let f = library::add(&app, g.path, &g.name).await?;
        app.db.audit(&u.name, &u.ip, &id, &format!("OrcaSlicer sent {}", f.name), true);
        if g.fields.get("print").is_some_and(|v| v == "true") {
            let kept = |e: anyhow::Error| anyhow!("The file is saved in Print Bay, but the print did not start. {}", plain(&e));
            let o = orca_opts(&app, &p, &f, g.fields.get("plateindex").map(|s| s.as_str()).unwrap_or("")).map_err(kept)?;
            queue::launch(&app, &p, &f, &o).await.map_err(kept)?;
            app.db.audit(&u.name, &u.ip, &id, &format!("print {}", f.name), true);
        }
        Ok(f.name)
    }.await;
    match r {
        Ok(n) => (StatusCode::CREATED, Json(json!({"done":true,"files":{"local":{"name":n,"origin":"local"}}}))).into_response(),
        Err(e) => (StatusCode::CONFLICT, plain(&e)).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::plain;
    #[test]
    fn errors_hide_addresses() {
        let e = anyhow::anyhow!("error sending request for url (http://cam/x?token=SECRET): connection refused").context("Camera did not answer");
        assert_eq!(plain(&e), "Camera did not answer: error sending request: connection refused");
        assert_eq!(plain(&anyhow::anyhow!("status 404 for url (http://a/?token=S(1))")), "status 404");
        assert_eq!(plain(&anyhow::anyhow!("Nothing here")), "Nothing here");
    }
}

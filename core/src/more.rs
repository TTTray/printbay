// SPDX-License-Identifier: AGPL-3.0-or-later
//! Web routes for the workshop features.
use crate::{api::E, app::App, auth::{self, User}, backup, library, model::StartOpts, power, shop, webpush};
use anyhow::anyhow;
use axum::{Json, Router, body::Body, extract::{Path, Query, State}, http::header, response::{IntoResponse, Response}, routing::{delete, get, patch, post}};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
type A = State<Arc<App>>;
type R<T> = Result<T, E>;
fn done() -> R<Json<Value>> { Ok(Json(json!({}))) }
fn pr(app: &App, id: &str) -> anyhow::Result<Arc<crate::app::Printer>> { app.printer(id).ok_or_else(|| anyhow!("That printer no longer exists.")) }

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/todo", get(|State(app): A, _u: User| async move { R::Ok(Json(shop::todo(&app)?)) }))
        .route("/api/health", get(|State(app): A, _u: User| async move { Json(crate::health::shown(crate::health::look(&app).await)) }))
        .route("/api/spools", get(|State(app): A, _u: User| async move { R::Ok(Json(json!(shop::spools(&app)?))) }).post(|State(app): A, _u: User, Json(s): Json<shop::Spool>| async move { R::Ok(Json(json!({"id": shop::save_spool(&app, s)?}))) }))
        .route("/api/spools/{id}", delete(spool_del))
        .route("/api/printers/{id}/precheck", post(precheck))
        .route("/api/printers/{id}/plug", post(plug_test))
        .route("/api/printers/{id}/backups", get(backups).post(backup_now))
        .route("/api/printers/{id}/backups/{at}", get(backup_get))
        .route("/api/history/{id}", patch(explain))
        .route("/api/history/{id}/snap.jpg", get(snap))
        .route("/api/insights", get(|State(app): A, _u: User, Query(q): Query<HashMap<String, String>>| async move { R::Ok(Json(shop::insights(&app, q.get("printer").map(|s| s.as_str()).unwrap_or(""))?)) }))
        .route("/api/costs", get(|State(app): A, _u: User| async move { Json(app.db.get::<shop::Costs>("costs").unwrap_or_default()) }).put(costs))
        .route("/api/care", get(|State(app): A, _u: User| async move { R::Ok(Json(json!(shop::care(&app)?))) }).post(care_add))
        .route("/api/care/{id}", post(|State(app): A, _u: User, Path(id): Path<i64>| async move { shop::care_done(&app, id)?; done() }).delete(care_del))
        .route("/api/push", get(push_info).post(push_add).delete(push_del))
        .route("/api/push/test", post(push_test))
        .route("/api/users/{id}/role", post(role))
}
async fn spool_del(State(app): A, u: User, Path(id): Path<i64>) -> R<Json<Value>> {
    app.db.0.lock().execute("DELETE FROM spools WHERE id=?1", [id])?;
    app.db.audit(&u.name, &u.ip, "", "deleted a spool", true);
    app.changed("spools");
    done()
}
#[derive(Deserialize)]
struct Pre { file_id: i64, #[serde(default)] opts: StartOpts }
async fn precheck(State(app): A, _u: User, Path(id): Path<String>, Json(b): Json<Pre>) -> R<Json<Value>> { Ok(Json(json!(shop::precheck(&app, &*pr(&app, &id)?, &library::get(&app, b.file_id)?, &b.opts)))) }
/// Try the plug settings on screen without switching anything.
async fn plug_test(State(app): A, _u: User, Path(id): Path<String>, Json(mut w): Json<crate::config::PowerCfg>) -> R<Json<Value>> {
    let mut c = pr(&app, &id)?.cfg.read().clone();
    power::keep_secret(&mut w, &c.power);
    c.power = w;
    Ok(Json(json!({"on": power::plug(&app.http, &c, None).await?})))
}
async fn backups(State(app): A, _u: User, Path(id): Path<String>) -> R<Json<Value>> { pr(&app, &id)?; Ok(Json(json!(backup::list(&app, &id)))) }
async fn backup_now(State(app): A, u: User, Path(id): Path<String>) -> R<Json<Value>> {
    let p = pr(&app, &id)?;
    if p.state.lock().status.active() { return Err(anyhow!("Wait until the print is done, so the printer is not slowed down.").into()) }
    let new = backup::make(&app, &p).await?;
    app.db.audit(&u.name, &u.ip, &id, "copied printer settings", true);
    Ok(Json(json!({"new": new})))
}
async fn backup_get(State(app): A, _u: User, Path((id, at)): Path<(String, i64)>) -> R<Response> {
    let p = pr(&app, &id)?;
    let b = tokio::fs::read(backup::path(&app, &p.id, at)).await.map_err(|_| anyhow!("That copy no longer exists."))?;
    let n: String = p.name().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    Ok(([(header::CONTENT_TYPE, "application/zip".to_owned()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{n}-settings-{at}.zip\""))], b).into_response())
}
#[derive(Deserialize)]
struct Why { #[serde(default)] reason: String, #[serde(default)] note: String }
async fn explain(State(app): A, _u: User, Path(id): Path<i64>, Json(w): Json<Why>) -> R<Json<Value>> { shop::explain(&app, id, &w.reason, &w.note)?; done() }
async fn snap(State(app): A, _u: User, Path(id): Path<i64>) -> R<Response> {
    let n: String = app.db.0.lock().query_row("SELECT snap FROM history WHERE id=?1 AND snap!=''", [id], |r| r.get(0)).map_err(|_| anyhow!("No picture was saved."))?;
    let b = tokio::fs::read(app.env.data.join("snaps").join(n)).await.map_err(|_| anyhow!("That picture is missing."))?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, max-age=86400")], Body::from(b)).into_response())
}
async fn costs(State(app): A, _u: User, Json(mut c): Json<shop::Costs>) -> R<Json<Value>> {
    if ![c.kwh, c.price_kg].iter().all(|v| v.is_finite() && (0.0..=10_000.0).contains(v)) { return Err(anyhow!("Check those prices.").into()) }
    c.currency = c.currency.trim().chars().take(4).collect();
    app.db.set("costs", &c)?;
    app.changed("history");
    done()
}
#[derive(Deserialize)]
struct NewCare { printer: String, name: String, every_h: f64 }
async fn care_add(State(app): A, _u: User, Json(c): Json<NewCare>) -> R<Json<Value>> { shop::care_add(&app, &c.printer, &c.name, c.every_h)?; done() }
async fn care_del(State(app): A, _u: User, Path(id): Path<i64>) -> R<Json<Value>> { app.db.0.lock().execute("DELETE FROM care WHERE id=?1", [id])?; app.changed("care"); done() }

async fn push_info(State(app): A, u: User) -> R<Json<Value>> {
    if !webpush::on(&app) { return Ok(Json(json!({"on": false}))) }
    let n: i64 = app.db.0.lock().query_row("SELECT COUNT(*) FROM push WHERE user_id=?1", [u.id], |r| r.get(0))?;
    Ok(Json(json!({"on": true, "key": webpush::public_key(&app)?, "devices": n})))
}
#[derive(Deserialize)]
struct NewPush { sub: webpush::Sub, #[serde(default)] label: String }
async fn push_add(State(app): A, u: User, Json(p): Json<NewPush>) -> R<Json<Value>> { webpush::subscribe(&app, u.id, &p.sub, &p.label)?; done() }
#[derive(Deserialize)]
struct End { endpoint: String }
async fn push_del(State(app): A, u: User, Json(e): Json<End>) -> R<Json<Value>> { app.db.0.lock().execute("DELETE FROM push WHERE endpoint=?1 AND user_id=?2", rusqlite::params![e.endpoint, u.id])?; done() }
async fn push_test(State(app): A, u: User) -> R<Json<Value>> {
    if webpush::send(&app, Some(u.id), false, "Print Bay can reach you here.", "/").await == 0 { return Err(anyhow!("The notification was not accepted. Turn it off and on again on this device.").into()) }
    done()
}
#[derive(Deserialize)]
struct Role { role: String }
async fn role(State(app): A, u: User, Path(id): Path<i64>, Json(r): Json<Role>) -> R<Json<Value>> {
    if id == u.id { return Err(anyhow!("You cannot change your own access.").into()) }
    auth::set_role(&app, id, &r.role)?;
    app.db.audit(&u.name, &u.ip, "", &format!("changed a user's access to {}", r.role), true);
    done()
}

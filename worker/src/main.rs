// SPDX-License-Identifier: AGPL-3.0-or-later
//! Optional helper. Holds everything heavy or closed-source, and is never reachable from outside.
#![allow(deprecated)]
mod bambu;
mod detect;
mod slice;

use axum::{Json, Router, body::Bytes, extract::{DefaultBodyLimit, Multipart, Path, Query, Request, State}, http::{HeaderMap, StatusCode}, middleware::Next, response::{IntoResponse, Response}, routing::{any, get, post}};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::io::AsyncWriteExt;

pub struct E(anyhow::Error);
impl<T: Into<anyhow::Error>> From<T> for E { fn from(e: T) -> Self { E(e.into()) } }
impl IntoResponse for E { fn into_response(self) -> Response { (StatusCode::BAD_REQUEST, format!("{:#}", self.0)).into_response() } }
type R<T> = Result<T, E>;

pub struct W { pub data: PathBuf, pub key: String, pub bambu: bambu::Bambu, pub slicer: slice::Slicer, pub detect: detect::Detect }

fn var(k: &str, d: &str) -> String { std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.into()) }

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let listen = var("PW_LISTEN", "127.0.0.1:8091");
    if std::env::args().nth(1).as_deref() == Some("health") {
        let port = listen.rsplit(':').next().unwrap_or("8091").to_owned();
        reqwest::get(format!("http://127.0.0.1:{port}/health")).await?.error_for_status()?;
        return Ok(());
    }
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tract_core=warn,tract_onnx=warn,tract_linalg=warn".into())).init();
    let data: PathBuf = var("PW_DATA", "./worker-data").into();
    for d in ["profiles", "bambu", "tmp"] { std::fs::create_dir_all(data.join(d))? }
    for f in std::fs::read_dir(data.join("tmp"))?.flatten() { let _ = std::fs::remove_dir_all(f.path()); }
    let key = var("PW_KEY", "");
    anyhow::ensure!(key.len() >= 16, "PW_KEY must be set to at least 16 characters, the same as PB_WORKER_KEY");
    let w = Arc::new(W {
        bambu: bambu::Bambu::new(&data), slicer: slice::Slicer::new(&data), detect: detect::Detect::new(var("PW_MODEL", "/app/model.onnx").into()), data, key,
    });
    let r = Router::new()
        .route("/status", get(status))
        .route("/detect", post(detect_one))
        .route("/slice", post(slice_one).layer(DefaultBodyLimit::max(1 << 30)))
        .route("/profiles", get(profiles).post(profiles_add).layer(DefaultBodyLimit::max(64 << 20)))
        .route("/bambu/status", get(b_status))
        .route("/bambu/signin", get(b_link).post(b_signin))
        .route("/bambu/signout", post(b_out))
        .route("/bambu/install", post(b_install))
        .route("/bambu/devices", get(b_devices))
        .route("/bambu/cmd", post(b_cmd))
        .route("/bambu/print", post(b_print).layer(DefaultBodyLimit::max(1 << 30)))
        .route("/bambu/events/{dev}", any(b_events))
        .route("/bambu/cam/{dev}", get(b_cam))
        .layer(axum::middleware::from_fn_with_state(w.clone(), guard))
        .route("/health", get(|| async { "ok" }))
        .with_state(w.clone());
    tokio::spawn(w.clone().janitor());
    let l = tokio::net::TcpListener::bind(&listen).await?;
    tracing::info!("helper on {listen}");
    let mut t = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! { r = axum::serve(l, r) => r?, _ = t.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    w.bambu.stop().await;
    Ok(())
}
impl W {
    /// Give memory back when nothing is happening.
    async fn janitor(self: Arc<Self>) {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            self.detect.rest();
            self.bambu.rest().await;
        }
    }
}
async fn guard(State(w): State<Arc<W>>, r: Request, n: Next) -> Response {
    let k = r.headers().get("x-worker-key").map(|v| v.as_bytes()).unwrap_or(b"");
    let ok = k.len() == w.key.len() && k.iter().zip(w.key.as_bytes()).fold(0, |a, (x, y)| a | (x ^ y)) == 0;
    if !ok { return StatusCode::UNAUTHORIZED.into_response() }
    n.run(r).await
}
type S = State<Arc<W>>;
async fn status(State(w): S) -> Json<Value> { Json(json!({"slicer": w.slicer.version(), "detect": w.detect.present(), "bambu": w.bambu.status()})) }
async fn detect_one(State(w): S, b: Bytes) -> R<Json<Value>> {
    let risk = tokio::task::spawn_blocking(move || w.detect.score(&b)).await??;
    Ok(Json(json!({"risk": risk})))
}
/// Save the upload into its own folder and hand back the settings sent with it.
async fn receive(w: &W, mut m: Multipart) -> anyhow::Result<(PathBuf, Value)> {
    let dir = w.data.join("tmp").join(format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
    tokio::fs::create_dir_all(&dir).await?;
    let mut meta = Value::Null;
    let r: anyhow::Result<()> = async {
        while let Some(mut f) = m.next_field().await? {
            if f.name() == Some("meta") { meta = serde_json::from_str(&f.text().await?)?; continue }
            let mut o = tokio::fs::File::create(dir.join("input")).await?;
            while let Some(c) = f.chunk().await? { o.write_all(&c).await? }
            o.flush().await?;
        }
        Ok(())
    }.await;
    if r.is_err() { let _ = tokio::fs::remove_dir_all(&dir).await; }
    r?;
    Ok((dir, meta))
}
async fn slice_one(State(w): S, m: Multipart) -> R<Response> {
    let (dir, meta) = receive(&w, m).await?;
    let r = w.slicer.run(&dir, &meta).await;
    let r = match r { Ok((p, ext)) => tokio::fs::File::open(p).await.map(|f| (f, ext)).map_err(Into::into), Err(e) => Err(e) };
    let _ = tokio::fs::remove_dir_all(&dir).await; // the open file stays readable
    let (f, ext) = r?;
    Ok(([("x-ext", ext)], axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(f))).into_response())
}
async fn profiles(State(w): S, Query(q): Query<HashMap<String, String>>) -> R<Json<Value>> { Ok(Json(tokio::task::spawn_blocking(move || w.slicer.list(q.get("machine").map(|s| s.as_str()))).await??)) }
async fn profiles_add(State(w): S, h: HeaderMap, b: Bytes) -> R<Json<Value>> {
    let n = h.get("x-name").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    Ok(Json(json!({"added": tokio::task::spawn_blocking(move || w.slicer.add(&n, &b)).await??})))
}
async fn b_status(State(w): S) -> Json<Value> { Json(w.bambu.status()) }
async fn b_link() -> Json<Value> { Json(json!({"url": bambu::signin_url()})) }
async fn b_signin(State(w): S, Json(v): Json<Value>) -> R<Json<Value>> { Ok(Json(w.bambu.signin(v["url"].as_str().unwrap_or("")).await?)) }
async fn b_out(State(w): S) -> R<Json<Value>> { w.bambu.signout().await?; Ok(Json(json!({}))) }
async fn b_install(State(w): S) -> R<Json<Value>> { w.bambu.install().await?; Ok(Json(w.bambu.status())) }
async fn b_devices(State(w): S) -> R<Json<Value>> { Ok(Json(w.bambu.devices().await?)) }
async fn b_cmd(State(w): S, Json(v): Json<Value>) -> R<Json<Value>> { w.bambu.cmd(v["dev"].as_str().unwrap_or(""), &v["payload"], v["renew"] == true).await?; Ok(Json(json!({}))) }
async fn b_print(State(w): S, m: Multipart) -> R<Json<Value>> {
    let (dir, meta) = receive(&w, m).await?;
    let r = w.bambu.print(&dir.join("input"), &meta).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    r?;
    Ok(Json(json!({})))
}
async fn b_cam(State(w): S, Path(dev): Path<String>) -> R<Response> { Ok(axum::body::Body::from_stream(w.bambu.camera(&dev).await?).into_response()) }
async fn b_events(State(w): S, Path(dev): Path<String>, up: axum::extract::WebSocketUpgrade) -> R<Response> {
    let sub = w.bambu.watch(&dev).await?;
    let w2 = w.clone();
    Ok(up.on_upgrade(move |s| async move { w2.bambu.serve(s, sub, dev).await }))
}

// SPDX-License-Identifier: AGPL-3.0-or-later
// The printers speak classic TLS, so the plain ring provider is the right one.
#![allow(deprecated)]
mod alerts;
mod backup;
mod bot;
mod more;
mod power;
mod shop;
mod webpush;
mod api;
mod app;
mod assets;
mod auth;
mod camera;
mod config;
mod db;
mod driver;
mod folder;
mod health;
mod library;
mod mcp;
mod model;
mod mp4;
mod queue;
mod slice;
mod tracker;
mod video;
mod worker;

use std::net::SocketAddr;

fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let env = config::Env::load()?;
    match std::env::args().nth(1).as_deref() {
        // Used by Docker's health check, so the image needs no curl.
        Some("health") => {
            use std::io::{Read, Write};
            let port = env.listen.rsplit(':').next().unwrap_or("8090");
            let mut s = std::net::TcpStream::connect(format!("127.0.0.1:{port}"))?;
            s.write_all(b"GET /health HTTP/1.0\r\n\r\n")?;
            let mut b = String::new();
            s.read_to_string(&mut b)?;
            anyhow::ensure!(b.contains("200 OK"), "unhealthy");
            return Ok(());
        }
        Some("invite") => {
            let (app, _) = app::App::new(env)?;
            println!("Setup code (24 hours, works once): {}", auth::make_invite(&app, false)?);
            return Ok(());
        }
        Some(x) => anyhow::bail!("Unknown command {x}. Use: health, invite"),
        None => {}
    }
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,retina=warn,openh264=warn".into())).init();
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(8).enable_all().build()?.block_on(serve(env))
}

async fn serve(env: config::Env) -> anyhow::Result<()> {
    let (app, rx) = app::App::new(env)?;
    for f in std::fs::read_dir(app.env.data.join("tmp"))?.flatten() {
        // A recording from before a restart is picked up again; the rest are broken uploads.
        // Its waiting pictures may be newer than the video part, so the newer of the two decides for both.
        let kin = f.path().extension().is_some_and(|e| e == "h264" || e == "pics");
        let lapse = kin && ["h264", "pics"].iter().any(|e| std::fs::metadata(f.path().with_extension(e)).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() < 2 * 86400)));
        if !lapse { let _ = std::fs::remove_file(f.path()); }
    }
    if auth::user_count(&app) == 0 {
        tracing::info!("No account yet. Open the page and enter this setup code: {}", auth::make_invite(&app, false)?);
    }
    tokio::spawn(app.clone().publisher());
    tokio::spawn(tracker::run(app.clone(), rx));
    tokio::spawn(queue::run(app.clone()));
    tokio::spawn(power::run(app.clone()));
    tokio::spawn(backup::run(app.clone()));
    tokio::spawn(bot::run(app.clone()));
    tokio::spawn(health::run(app.clone()));
    tokio::spawn(folder::run(app.clone()));
    app.load_printers();
    let l = tokio::net::TcpListener::bind(&app.env.listen).await?;
    tracing::info!("Print Bay {} on http://{}", env!("CARGO_PKG_VERSION"), l.local_addr()?);
    let stop = async {
        let mut t = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! { _ = t.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    };
    let srv = axum::serve(l, api::router(app).into_make_service_with_connect_info::<SocketAddr>());
    // Open live views never end by themselves, so stop at once instead of waiting for them.
    tokio::select! { r = srv => r?, _ = stop => tracing::info!("Stopping") }
    Ok(())
}

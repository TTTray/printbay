// SPDX-License-Identifier: AGPL-3.0-or-later
//! Slicing jobs. The work happens in the helper; results land in the file library.
use crate::{app::App, library, model::now};
use anyhow::{Result, bail};
use serde::Serialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize)]
pub struct Job { pub id: u64, pub name: String, pub state: &'static str, pub note: String, pub at: i64, pub file_id: Option<i64> }

pub fn start(app: &Arc<App>, file_id: i64, set: Value) -> Result<u64> {
    let f = library::get(app, file_id)?;
    if !app.worker.on() { bail!("Slicing needs the helper container.") }
    let id = {
        let mut l = app.slices.lock();
        if l.iter().filter(|j| j.state == "slicing").count() >= 4 { bail!("Four jobs are already slicing. Wait for one to finish.") }
        let id = l.last().map(|j| j.id + 1).unwrap_or(1);
        l.push(Job { id, name: f.name.clone(), state: "slicing", note: String::new(), at: now(), file_id: None });
        if l.len() > 20 { l.remove(0); }
        id
    };
    app.changed("slices");
    let app = app.clone();
    tokio::spawn(async move {
        let r = go(&app, &f, &set).await;
        if let Some(j) = app.slices.lock().iter_mut().find(|j| j.id == id) {
            match &r {
                Ok((n, note)) => (j.state, j.file_id, j.note) = ("done", Some(*n), note.clone()),
                Err(e) => (j.state, j.note) = ("failed", crate::api::plain(&e)),
            }
        }
        app.changed("slices");
    });
    Ok(id)
}
async fn go(app: &Arc<App>, f: &library::FileRow, set: &Value) -> Result<(i64, String)> {
    let file = tokio::fs::File::open(library::path(app, f)).await?;
    let len = file.metadata().await?.len();
    let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(file)), len).file_name(f.name.clone());
    let form = reqwest::multipart::Form::new().text("meta", json!({"name":f.name,"set":set}).to_string()).part("file", part);
    let mut r = app.worker.go(app.worker.req(&app.http, reqwest::Method::POST, "/slice")?.timeout(Duration::from_secs(1800)).multipart(form)).await?;
    let ext = r.headers().get("x-ext").and_then(|v| v.to_str().ok()).unwrap_or("gcode").to_owned();
    let tmp = app.env.data.join("tmp").join(crate::auth::random_token(12));
    let mut o = tokio::fs::File::create(&tmp).await?;
    while let Some(c) = r.chunk().await? { o.write_all(&c).await? }
    o.flush().await?;
    drop(o);
    let stem = f.name.rsplit_once('.').map(|x| x.0).unwrap_or(&f.name);
    let tag = set["filaments"][0].as_str().map(|s| s.split(" @").next().unwrap_or(s).to_owned()).unwrap_or_default();
    let name = format!("{stem} {tag}.{ext}");
    let mut note = String::new();
    if !f.folder.is_empty() {
        // Next to its model. If that does not work the result is still worth keeping.
        let dir = f.folder.rsplit_once('/').map(|x| x.0).unwrap_or("");
        match async { crate::folder::link(app, &crate::folder::put(app, &tmp, dir, &name).await?).await }.await {
            Ok(r) => { let _ = tokio::fs::remove_file(&tmp).await; return Ok((r.id, format!("Saved as {}.", r.folder))) }
            Err(e) => note = format!("{}. Print Bay kept it instead.", crate::api::plain(&e).trim_end_matches('.')),
        }
    }
    Ok((library::add(app, tmp, &name).await?.id, note))
}

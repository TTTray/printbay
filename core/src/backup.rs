// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copies of each Klipper printer's settings files, kept only when something changed.
use crate::{app::{App, Printer}, config::Kind, model::now};
use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use serde_json::{Value, json};
use std::{io::Write, path::PathBuf, sync::Arc, time::Duration};

const KEEP: usize = 20;
fn dir(app: &App, id: &str) -> PathBuf { app.env.data.join("backups").join(id) }
pub fn list(app: &App, id: &str) -> Vec<Value> {
    let mut l: Vec<(i64, u64)> = std::fs::read_dir(dir(app, id)).into_iter().flatten().flatten().filter_map(|f| Some((f.file_name().to_str()?.strip_suffix(".zip")?.parse().ok()?, f.metadata().ok()?.len()))).collect();
    l.sort_by_key(|x| -x.0);
    l.into_iter().map(|(at, size)| json!({"at":at,"size":size})).collect()
}
pub fn path(app: &App, id: &str, at: i64) -> PathBuf { dir(app, id).join(format!("{at}.zip")) }

/// Returns false when nothing changed since the last copy.
pub async fn make(app: &Arc<App>, p: &Arc<Printer>) -> Result<bool> {
    if p.cfg.read().kind != Kind::Klipper { bail!("Only Klipper printers have settings files to copy.") }
    let mut files = p.driver.files("config").await?;
    files.retain(|f| f.size < 1 << 20 && !f.path.split('/').any(|s| s == "..") && [".cfg", ".conf", ".txt", ".json", ".py", ".sh"].iter().any(|e| f.path.ends_with(e)));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.truncate(400);
    if files.is_empty() { bail!("The printer listed no settings files.") }
    let (mut sum, mut all, mut size) = (Sha256::new(), vec![], 0usize);
    for f in &files {
        // One at a time: these printers are small.
        let b = tokio::time::timeout(Duration::from_secs(30), async { p.driver.fetch(&format!("config/{}", f.path), None).await?.bytes().await.map_err(anyhow::Error::from) }).await.map_err(|_| anyhow::anyhow!("The printer took too long."))??;
        size += b.len();
        if size > 32 << 20 { bail!("The settings folder is unexpectedly large.") }
        sum.update(f.path.as_bytes());
        sum.update([0]);
        // Klipper rewrites saved values in place, so compare whole contents.
        sum.update(Sha256::digest(&b));
        all.push((f.path.clone(), b));
    }
    let sum = format!("{:x}", sum.finalize());
    let k = format!("backup:{}", p.id);
    let last: Option<(String, i64)> = app.db.get(&k);
    let have = !list(app, &p.id).is_empty();
    if have && last.is_some_and(|l| l.0 == sum) { app.db.set(&k, &(&sum, now()))?; return Ok(false) }
    let d = dir(app, &p.id);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join("new");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&tmp)?);
    for (n, b) in all { z.start_file(n, zip::write::SimpleFileOptions::default())?; z.write_all(&b)?; }
    z.finish()?;
    std::fs::rename(tmp, path(app, &p.id, now()))?;
    // Only now is there a copy to compare with.
    app.db.set(&k, &(&sum, now()))?;
    for old in list(app, &p.id).iter().skip(KEEP) { let _ = std::fs::remove_file(path(app, &p.id, old["at"].as_i64().unwrap_or(0))); }
    app.changed("backups");
    Ok(true)
}
/// Once a day, and only while the printer has nothing better to do.
pub async fn run(app: Arc<App>) {
    loop {
        tokio::time::sleep(Duration::from_secs(600)).await;
        for p in app.list() {
            if p.cfg.read().kind != Kind::Klipper || !p.state.lock().status.ready() { continue }
            if app.db.get::<(String, i64)>(&format!("backup:{}", p.id)).is_some_and(|l| now() - l.1 < 86400) { continue }
            match make(&app, &p).await { Ok(true) => tracing::info!(printer = %p.id, "settings copied"), Ok(false) => {} Err(e) => tracing::info!(printer = %p.id, "settings copy: {e:#}") }
        }
    }
}

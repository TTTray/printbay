// SPDX-License-Identifier: AGPL-3.0-or-later
//! A folder of the owner's that Print Bay looks after in place: browse, sort out, slice and print from it.
//! The disk is the only truth. The file list just points at what was opened from here, so nothing is stored twice.
use crate::{api::E, app::App, auth::User, library::{self, FileRow}, model::now};
use anyhow::{Context, Result, anyhow, bail};
use axum::{Json, Router, body::Body, extract::{DefaultBodyLimit, Multipart, Query, State}, http::{HeaderMap, StatusCode, header}, response::{IntoResponse, Response}, routing::{get, post}};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{os::unix::fs::{MetadataExt, PermissionsExt}, path::{Path, PathBuf}, sync::Arc, time::Duration};

type A = State<Arc<App>>;
/// Deleted things wait here, under the time they were deleted.
const BIN: &str = ".deleted";
const BIN_DAYS: i64 = 30;
const MOST: usize = 3000;
const FOUND: usize = 200;

pub fn routes(app: &App) -> Router<Arc<App>> {
    Router::new()
        .route("/api/folder", get(list).post(make).patch(shift).delete(bin))
        .route("/api/folder/open", post(open))
        .route("/api/folder/upload", post(upload).layer(DefaultBodyLimit::max(app.env.max_upload)))
        .route("/api/folder/file", get(download))
        .route("/api/folder/thumb", get(thumb))
}

fn root(app: &App) -> Result<PathBuf> {
    let r = app.env.folder.as_ref().ok_or_else(|| anyhow!("No folder is linked to Print Bay."))?;
    r.canonicalize().map_err(|_| anyhow!("The {} folder cannot be reached right now.", app.env.folder_name))
}
/// Paths come from the page and from agents. Only plain, visible names inside the folder are taken.
fn tidy(rel: &str) -> Result<String> {
    let rel = rel.trim_matches('/');
    if !rel.is_empty() && rel.split('/').any(|s| s.is_empty() || s.starts_with('.') || s.chars().any(char::is_control)) { bail!("Bad path.") }
    Ok(rel.to_owned())
}
fn up(rel: &str) -> &str { rel.rsplit_once('/').map(|x| x.0).unwrap_or("") }
fn under(dir: &str, name: &str) -> String { if dir.is_empty() { name.into() } else { format!("{dir}/{name}") } }
/// Something that exists. Links that lead out of the folder do not count.
fn find(root: &Path, rel: &str) -> Result<PathBuf> {
    let p = root.join(tidy(rel)?).canonicalize().map_err(|_| anyhow!("{} is no longer in the folder.", if rel.is_empty() { "That" } else { rel }))?;
    if !p.starts_with(root) { bail!("Bad path.") }
    Ok(p)
}
/// A place for something new: its folder has to exist, and the name has to work on every system.
fn spot(root: &Path, rel: &str) -> Result<(PathBuf, String)> {
    let rel = tidy(rel)?;
    if rel.is_empty() { bail!("Give it a name.") }
    let name = library::clean_name(&rel);
    let dir = find(root, up(&rel))?;
    if !dir.is_dir() { bail!("{} is not a folder.", up(&rel)) }
    Ok((dir.join(&name), under(up(&rel), &name)))
}
/// name.stl, name (2).stl and so on: nothing is ever written over.
fn free(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() { return name.into() }
    let cut = if name.to_lowercase().ends_with(".gcode.3mf") { name.len() - 10 } else { name.rfind('.').filter(|i| *i > 0).unwrap_or(name.len()) };
    (2..).map(|n| format!("{} ({n}){}", &name[..cut], &name[cut..])).find(|n| !dir.join(n).exists()).unwrap_or_default()
}
/// New things get the rights of the folder they are in, so whoever can use that can use them too.
fn rights(p: &Path, mask: u32) {
    if let Some(m) = p.parent().and_then(|d| d.metadata().ok()) { let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(m.mode() & mask)); }
}
async fn work<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> { tokio::task::spawn_blocking(f).await? }

#[derive(Serialize)]
struct Item { name: String, path: String, dir: bool, size: u64, at: i64, kind: &'static str, thumb: bool }
fn item(e: &std::fs::DirEntry, dir: &str) -> Option<Item> {
    let name = e.file_name().into_string().ok()?;
    let t = e.file_type().ok()?;
    if name.starts_with('.') || !(t.is_dir() || t.is_file()) { return None }
    let m = e.metadata().ok()?;
    Some(Item { path: under(dir, &name), dir: t.is_dir(), size: if t.is_dir() { 0 } else { m.len() }, at: m.mtime(),
        kind: if t.is_dir() { "" } else if name.to_lowercase().ends_with(".gcode.3mf") { "print" } else { library::kind_of(&name).unwrap_or("") }, thumb: t.is_file() && name.to_lowercase().ends_with(".3mf"), name })
}
fn look(root: &Path, path: &str, search: &str) -> Result<(Vec<Item>, bool)> {
    let (mut out, mut more, words) = (vec![], false, search.to_lowercase());
    let mut todo = vec![(find(root, path)?, path.to_owned())];
    'all: while let Some((d, rel)) = todo.pop() {
        let l = match std::fs::read_dir(&d) { Ok(l) => l, Err(_) if !words.is_empty() && rel != path => continue, Err(e) => return Err(e).context("That folder could not be opened") };
        for e in l.flatten() {
            let hit = words.is_empty() || e.file_name().to_string_lossy().to_lowercase().contains(&words);
            if hit {
                if out.len() >= if words.is_empty() { MOST } else { FOUND } { more = true; break 'all }
                out.extend(item(&e, &rel));
            }
            if !words.is_empty() && e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Some(n) = e.file_name().to_str().filter(|n| !n.starts_with('.')) { todo.push((e.path(), under(&rel, n))) }
            }
        }
    }
    out.sort_by_cached_key(|i| (!i.dir, i.name.to_lowercase()));
    Ok((out, more))
}

#[derive(Deserialize)]
struct Q { #[serde(default)] path: String, #[serde(default)] search: String }
async fn list(State(app): A, _u: User, Query(q): Query<Q>) -> Result<Json<Value>, E> {
    let (r, path) = (root(&app)?, tidy(&q.path)?);
    let p = path.clone();
    let (items, more) = work(move || look(&r, &p, q.search.trim())).await?;
    Ok(Json(json!({"name": app.env.folder_name, "path": path, "items": items, "more": more})))
}
#[derive(Deserialize)]
struct One { path: String }
async fn make(State(app): A, u: User, Json(b): Json<One>) -> Result<Json<Value>, E> {
    let r = root(&app)?;
    let rel = work(move || {
        let (p, rel) = spot(&r, &b.path)?;
        if p.exists() { bail!("There is already something called {}.", library::clean_name(&rel)) }
        std::fs::create_dir(&p).context("The folder could not be made")?;
        rights(&p, 0o777);
        Ok(rel)
    }).await?;
    app.db.audit(&u.name, &u.ip, "", &format!("made the folder {rel}"), true);
    app.changed("files");
    Ok(Json(json!({"path": rel})))
}
#[derive(Deserialize)]
struct Move { from: String, to: String }
/// Moves and renames.
async fn shift(State(app): A, u: User, Json(b): Json<Move>) -> Result<Json<Value>, E> {
    let (r, from) = (root(&app)?, tidy(&b.from)?);
    if from.is_empty() { return Err(anyhow!("The folder itself stays where it is.").into()) }
    let f = from.clone();
    let to = work(move || {
        let old = find(&r, &f)?;
        let (new, to) = spot(&r, &b.to)?;
        if new.starts_with(&old) && new != old { bail!("A folder cannot go inside itself.") }
        // Changing only capitals finds the thing itself on some disks.
        if new.exists() && !new.canonicalize().is_ok_and(|n| n == old) { bail!("There is already something called {} there.", library::clean_name(&to)) }
        std::fs::rename(&old, &new).context("It could not be moved")?;
        Ok(to)
    }).await?;
    {
        let c = app.db.0.lock();
        c.execute("UPDATE files SET folder=?2||substr(folder,length(?1)+1) WHERE folder=?1 OR substr(folder,1,length(?1)+1)=?1||'/'", params![from, to])?;
        c.execute("UPDATE files SET name=?2 WHERE folder=?1", params![to, library::clean_name(&to)])?;
    }
    app.db.audit(&u.name, &u.ip, "", &format!("moved {from} to {to}"), true);
    app.changed("files");
    Ok(Json(json!({"path": to})))
}
async fn bin(State(app): A, u: User, Query(q): Query<Q>) -> Result<Json<Value>, E> {
    let (r, rel) = (root(&app)?, tidy(&q.path)?);
    if rel.is_empty() { return Err(anyhow!("The folder itself cannot be deleted.").into()) }
    let gone: Vec<i64> = {
        let c = app.db.0.lock();
        let at = "folder=?1 OR substr(folder,1,length(?1)+1)=?1||'/'";
        if c.query_row(&format!("SELECT COUNT(*) FROM queue q JOIN files f ON f.id=q.file_id WHERE q.state='sending' AND ({at})"), [&rel], |r| r.get::<_, i64>(0))? > 0 { return Err(anyhow!("That is being sent to a printer.").into()) }
        let mut s = c.prepare(&format!("SELECT id FROM files WHERE {at}"))?;
        s.query_map([&rel], |r| r.get(0))?.flatten().collect()
    };
    let p = rel.clone();
    work(move || {
        let old = find(&r, &p)?;
        let to = r.join(BIN).join(now().to_string());
        std::fs::create_dir_all(&to).context("It could not be deleted")?;
        rights(&r.join(BIN), 0o777);
        rights(&to, 0o777);
        let name = free(&to, old.file_name().and_then(|n| n.to_str()).unwrap_or("deleted"));
        std::fs::rename(&old, to.join(name)).context("It could not be deleted")?;
        Ok(())
    }).await?;
    for id in gone { let _ = library::remove(&app, id); }
    app.db.audit(&u.name, &u.ip, "", &format!("deleted {rel} from the folder"), true);
    app.changed("files");
    Ok(Json(json!({})))
}
async fn open(State(app): A, _u: User, Json(b): Json<One>) -> Result<Json<Value>, E> { Ok(Json(json!(link(&app, &b.path).await?))) }
async fn upload(State(app): A, u: User, Query(q): Query<Q>, m: Multipart) -> Result<Json<Value>, E> {
    root(&app)?;
    let g = crate::api::receive(&app, m).await?;
    let r = put(&app, &g.path, &q.path, &g.name).await;
    let _ = tokio::fs::remove_file(&g.path).await;
    let rel = r?;
    app.db.audit(&u.name, &u.ip, "", &format!("uploaded {rel} to the folder"), true);
    Ok(Json(json!({"path": rel})))
}
async fn download(State(app): A, _u: User, Query(q): Query<Q>, h: HeaderMap) -> Result<Response, E> {
    let p = find(&root(&app)?, &q.path)?;
    if !p.is_file() { return Err(anyhow!("That is not a file.").into()) }
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_owned();
    Ok(crate::api::send_file(&p, "application/octet-stream", &h, Some(&n)).await?)
}
async fn thumb(State(app): A, _u: User, Query(q): Query<Q>) -> Result<Response, E> {
    let r = root(&app)?;
    let b = work(move || { let p = find(&r, &q.path)?; if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("3mf")) { library::picture(&p) } else { Ok(None) } }).await.ok().flatten();
    Ok(match b {
        Some(b) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "private, max-age=600")], Body::from(b)).into_response(),
        None => (StatusCode::NOT_FOUND, "No picture").into_response(),
    })
}

/// Copy a finished file into the folder. Gives its path there.
pub async fn put(app: &Arc<App>, tmp: &Path, dir: &str, name: &str) -> Result<String> {
    let (r, dir, tmp, name) = (root(app)?, tidy(dir)?, tmp.to_owned(), library::clean_name(name));
    let rel = work(move || {
        let d = find(&r, &dir)?;
        if !d.is_dir() { bail!("{dir} is not a folder.") }
        // Under another name until it is whole, so nobody opens half a file.
        let part = d.join(format!(".{}.part", crate::auth::random_token(8)));
        let done = std::fs::copy(&tmp, &part).map_err(anyhow::Error::from).and_then(|_| { rights(&part, 0o666); let n = free(&d, &name); std::fs::rename(&part, d.join(&n))?; Ok(n) });
        if done.is_err() { let _ = std::fs::remove_file(&part); }
        Ok(under(&dir, &done.context("It could not be saved in the folder")?))
    }).await?;
    app.changed("files");
    Ok(rel)
}
fn stamp(p: &Path) -> Result<(i64, i64)> { let m = p.metadata()?; if !m.is_file() { bail!("That is not a file.") } Ok((m.len() as i64, m.mtime())) }
/// Put a file of the folder on the list, where it can be sliced, printed and queued. It is not copied.
pub async fn link(app: &Arc<App>, rel: &str) -> Result<FileRow> {
    let (r, rel) = (root(app)?, tidy(rel)?);
    let p = find(&r, &rel)?;
    let (size, at) = stamp(&p)?;
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_owned();
    let have = || app.db.0.lock().query_row("SELECT id FROM files WHERE folder=?1", [&rel], |r| r.get::<_, i64>(0)).optional();
    let old = have()?.map(|id| library::get(app, id)).transpose()?;
    if let Some(f) = &old { if (f.size, f.mtime) == (size, at) { return Ok(f.clone()) } }
    let n = name.clone();
    let (meta, pic) = work(move || library::read(&p, &n)).await?;
    // Only the picture is kept, under a name of its own.
    let path = old.map(|f| f.path).unwrap_or_else(|| format!("{}.link", crate::auth::random_token(12)));
    let png = app.env.data.join("files").join(&path).with_extension("png");
    match pic { Some(b) => std::fs::write(&png, b)?, None => { let _ = std::fs::remove_file(&png); } }
    let id = {
        let was = have()?;
        let c = app.db.0.lock();
        let m = serde_json::to_string(&meta)?;
        match was {
            Some(id) => { c.execute("UPDATE files SET size=?2,mtime=?3,meta=?4,added=?5 WHERE id=?1", params![id, size, at, m, now()])?; id }
            None => { c.execute("INSERT INTO files(name,path,size,added,meta,folder,mtime) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![name, path, size, now(), m, rel, at])?; c.last_insert_rowid() }
        }
    };
    app.changed("files");
    library::get(app, id)
}
/// What was checked is what gets printed: say so when the file is gone or was saved again since.
pub fn steady(app: &App, f: &FileRow) -> Result<()> {
    if f.folder.is_empty() { return Ok(()) }
    if stamp(&find(&root(app)?, &f.folder)?)? != (f.size, f.mtime) { bail!("{} was changed after you opened it here. Open it again from the {} folder.", f.name, app.env.folder_name) }
    Ok(())
}

fn sweep(root: &Path, now: i64) {
    for e in std::fs::read_dir(root.join(BIN)).into_iter().flatten().flatten() {
        // Only what was put there by us: folders named after the time.
        if e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_str().and_then(|n| n.parse::<i64>().ok()).is_some_and(|t| t > 1_700_000_000 && now - t > BIN_DAYS * 86400) { let _ = std::fs::remove_dir_all(e.path()); }
    }
}
pub async fn run(app: Arc<App>) {
    if app.env.folder.is_none() { return }
    if let Err(e) = root(&app) { tracing::warn!("{e}") }
    loop {
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        if let Ok(r) = root(&app) { let _ = work(move || { sweep(&r, now()); Ok(()) }).await; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stays_inside() {
        let d = std::env::temp_dir().join(format!("pb-folder-{}", crate::auth::random_token(8)));
        let (r, out) = (d.join("in"), d.join("out"));
        std::fs::create_dir_all(r.join("a/b")).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("secret.stl"), "x").unwrap();
        std::fs::write(r.join("a/part.gcode.3mf"), "x").unwrap();
        std::os::unix::fs::symlink(&out, r.join("way-out")).unwrap();
        let r = r.canonicalize().unwrap();
        assert!(find(&r, "a/b").is_ok() && find(&r, "").is_ok() && find(&r, "/a/").is_ok());
        for p in ["..", "../out/secret.stl", "a/../../out", "way-out", "way-out/secret.stl", ".deleted", "a//b", "a/./b", "a\n"] { assert!(find(&r, p).is_err(), "{p}") }
        assert!(spot(&r, "way-out/new").is_err() && spot(&r, "").is_err() && spot(&r, "nope/new").is_err());
        assert_eq!(spot(&r, "a/what?").unwrap().1, "a/what_");
        assert_eq!(free(&r.join("a"), "part.gcode.3mf"), "part (2).gcode.3mf");
        assert_eq!(free(&r.join("a"), "b"), "b (2)");
        assert_eq!(free(&r.join("a"), "new.stl"), "new.stl");
        let l = look(&r, "", "PART").unwrap().0;
        assert!(l.len() == 1 && l[0].path == "a/part.gcode.3mf" && l[0].kind == "print");
        assert!(look(&r, "", "secret").unwrap().0.is_empty());
        assert!(!look(&r, "", "").unwrap().0.iter().any(|i| i.name == "way-out"));
        for n in ["1700000001", "1799999999", "mine"] { std::fs::create_dir_all(r.join(BIN).join(n)).unwrap() }
        sweep(&r, 1_800_000_000);
        assert!(!r.join(BIN).join("1700000001").exists() && r.join(BIN).join("1799999999").exists() && r.join(BIN).join("mine").exists());
        std::fs::remove_dir_all(d).unwrap();
    }
}

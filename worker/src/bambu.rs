// SPDX-License-Identifier: AGPL-3.0-or-later
//! Looks after Bambu's network plugin: fetch it, sign in, keep it running only while it is needed.
use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::{body::Bytes, extract::ws::{Message, WebSocket}};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{collections::HashMap, io::Read, path::{Path, PathBuf}, process::Stdio, sync::{Arc, atomic::{AtomicU64, Ordering}}, time::{Duration, Instant}};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, process::{Child, Command}, sync::{broadcast, mpsc, oneshot}};
use tokio_util::sync::CancellationToken;

const SERIES: &str = "02.08.04";
type Wait = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

struct Host { child: Child, tx: mpsc::UnboundedSender<String>, wait: Wait, online: bool, selected: String }
pub struct Bambu {
    dir: PathBuf,
    host: tokio::sync::Mutex<Option<Host>>,
    events: broadcast::Sender<Value>,
    watched: Mutex<HashMap<String, usize>>,
    idle: Mutex<Instant>,
    seq: AtomicU64,
    who: Mutex<Option<String>>,
    printing: tokio::sync::Mutex<()>,
    asking: tokio::sync::Mutex<()>,
    films: Arc<Mutex<HashMap<String, Film>>>,
    closing: CancellationToken,
}
/// One printer's running video, shared by everyone who wants it.
#[derive(Clone)]
struct Film { size: Arc<Mutex<Option<Bytes>>>, tx: broadcast::Sender<Bytes> }

pub fn signin_url() -> String {
    let mut inner = url::Url::parse("https://bambulab.com/sign-in/callback").unwrap();
    inner.query_pairs_mut().extend_pairs([("source", "portal"), ("locale", "en"), ("redirect_url", "http://localhost:13618"), ("openBy", "suite"), ("from", "studio"), ("slicerLoginType", "ticket")]);
    let mut u = url::Url::parse("https://bambulab.com/sign-in").unwrap();
    u.query_pairs_mut().extend_pairs([("from", "studio"), ("source", "portal"), ("to", inner.as_str())]);
    u.into()
}
fn ticket(s: &str) -> Result<String> {
    let u = url::Url::parse(s.trim()).map_err(|_| anyhow!("Paste the whole address, starting with http://localhost:13618"))?;
    ensure!(matches!(u.host_str(), Some("localhost" | "127.0.0.1")), "That is not the page Bambu sends you to after signing in. Its address starts with http://localhost:13618");
    let frag = u.fragment().map(|f| f.to_owned()).unwrap_or_default();
    u.query_pairs().chain(url::form_urlencoded::parse(frag.as_bytes())).find(|(k, _)| k == "ticket").map(|(_, v)| v.into_owned()).filter(|t| !t.is_empty()).ok_or_else(|| anyhow!("That address has no sign-in ticket in it. Sign in again and copy the new address."))
}
fn text(v: &Value, keys: &[&str]) -> Option<String> { keys.iter().find_map(|k| match &v[*k] { Value::String(s) if !s.is_empty() => Some(s.clone()), Value::Number(n) => Some(n.to_string()), _ => None }) }

impl Bambu {
    pub fn new(data: &Path) -> Self {
        let dir = data.join("bambu");
        let who = std::fs::read_to_string(dir.join("account")).ok();
        Self { dir, host: Default::default(), events: broadcast::channel(256).0, watched: Default::default(), idle: Mutex::new(Instant::now()), seq: AtomicU64::new(1), who: Mutex::new(who), printing: Default::default(), asking: Default::default(), films: Default::default(), closing: CancellationToken::new() }
    }
    fn lib(&self) -> PathBuf { std::env::var("PW_BAMBU_LIB").map(Into::into).unwrap_or_else(|_| self.dir.join(format!("plugin-{SERIES}.so"))) }
    pub fn status(&self) -> Value { json!({"installed": self.lib().exists(), "account": *self.who.lock(), "running": self.host.try_lock().map(|h| h.is_some()).unwrap_or(true)}) }

    fn video(&self) -> PathBuf { std::env::var("PW_BAMBU_LIB").map(Into::into).unwrap_or_else(|_| self.dir.join(format!("video-{SERIES}.so"))) }

    /// Fetch the plugin from Bambu, the same way OrcaSlicer does. Its video part comes in the same package.
    pub async fn install(&self) -> Result<()> {
        if self.lib().exists() && self.video().exists() { return Ok(()) }
        let c = reqwest::Client::builder().timeout(Duration::from_secs(240)).build()?;
        let v: Value = c.get(format!("https://api.bambulab.com/v1/iot-service/api/slicer/resource?slicer/plugins/cloud={SERIES}.00")).header("X-BBL-OS-Type", "linux").send().await.context("Bambu's server could not be reached")?.error_for_status()?.json().await?;
        let r = v["resources"].as_array().and_then(|a| a.iter().find(|r| r["type"].as_str().is_some_and(|t| t.contains("plugins")))).ok_or_else(|| anyhow!("Bambu offered no plugin"))?;
        ensure!(r["version"].as_str().is_some_and(|v| v.starts_with(SERIES)), "Bambu now offers plugin {}, and this version of Print Bay needs {SERIES}.", r["version"].as_str().unwrap_or("?"));
        let u = url::Url::parse(r["url"].as_str().unwrap_or(""))?;
        ensure!(u.scheme() == "https" && u.host_str().is_some_and(|h| h == "bambulab.com" || h.ends_with(".bambulab.com") || h.ends_with(".bblmw.com")), "The download address is not Bambu's.");
        let b = c.get(u).header("X-BBL-OS-Type", "linux").send().await?.error_for_status()?.bytes().await?;
        ensure!(b.len() < 200 << 20, "Unexpected download size");
        let parts = tokio::task::spawn_blocking(move || -> Result<Vec<Vec<u8>>> {
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(b))?;
            ["libbambu_networking.so", "libBambuSource.so"].iter().map(|n| {
                let mut v = vec![];
                z.by_name(n).with_context(|| format!("The download has no {n} in it"))?.read_to_end(&mut v)?;
                ensure!(v.starts_with(b"\x7fELF"), "The download is not a Linux plugin");
                Ok(v)
            }).collect()
        }).await??;
        for (v, to) in parts.into_iter().zip([self.lib(), self.video()]) {
            if to.exists() { continue }
            let tmp = to.with_extension("part");
            tokio::fs::write(&tmp, v).await?;
            tokio::fs::rename(&tmp, &to).await?;
        }
        Ok(())
    }

    async fn call_on(&self, h: &Host, m: &str, a: Value, secs: u64) -> Result<Value> {
        let id = self.seq.fetch_add(1, Ordering::Relaxed);
        let (t, r) = oneshot::channel();
        h.wait.lock().insert(id, t);
        h.tx.send(json!({"id": id, "m": m, "a": a}).to_string()).map_err(|_| anyhow!("Bambu's plugin stopped."))?;
        match tokio::time::timeout(Duration::from_secs(secs), r).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => bail!("Bambu's plugin stopped."),
            Err(_) => { h.wait.lock().remove(&id); bail!("Bambu's plugin did not answer.") }
        }
    }
    async fn spawn(&self) -> Result<Host> {
        ensure!(self.lib().exists(), "Bambu's plugin is not installed. Install it under Settings.");
        let mut child = Command::new(crate::var("PW_BAMBU_HOST", "/app/bambu-host")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().context("Bambu's plugin host is missing")?;
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let mut inp = child.stdin.take().unwrap();
        tokio::spawn(async move { while let Some(l) = rx.recv().await { if inp.write_all(format!("{l}\n").as_bytes()).await.is_err() || inp.flush().await.is_err() { break } } });
        let wait: Wait = Default::default();
        let (w, ev) = (wait.clone(), self.events.clone());
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        tokio::spawn(async move {
            while let Ok(Some(l)) = lines.next_line().await {
                let Ok(mut v) = serde_json::from_str::<Value>(&l) else { continue };
                if let Some(t) = v["id"].as_u64().and_then(|id| w.lock().remove(&id)) {
                    let _ = t.send(match v["error"].as_str() { Some(e) => Err(anyhow!("{e}")), None => Ok(v["ok"].take()) });
                } else if v["event"].is_string() { let _ = ev.send(v); }
            }
            w.lock().clear(); // everyone still waiting learns that it stopped
            let _ = ev.send(json!({"event": "stopped"}));
        });
        let h = Host { child, tx, wait, online: false, selected: String::new() };
        let idf = self.dir.join("device-id");
        let id = match std::fs::read_to_string(&idf) { Ok(s) => s, Err(_) => { let s = uuid()?; std::fs::write(&idf, &s)?; s } };
        let state = self.dir.join("state");
        std::fs::create_dir_all(&state)?;
        // The same identification OrcaSlicer passes to this plugin.
        self.call_on(&h, "start", json!({"lib": self.lib(), "dir": state, "cert_dir": crate::var("PW_BAMBU_CERTS", "/app/cert"), "cert_file": "slicer_base64.cer", "country": crate::var("PW_BAMBU_COUNTRY", "US"),
            "headers": {"X-BBL-Client-Type":"slicer","X-BBL-Client-Name":"BambuStudio","X-BBL-Client-Version":"02.08.04.60","X-BBL-OS-Type":"linux","X-BBL-OS-Version":"6.1.0","X-BBL-Device-ID":id,"X-BBL-Language":"en-US"}}), 30).await?;
        Ok(h)
    }
    /// The running plugin, started if needed.
    async fn up<'a>(&self, g: &'a mut Option<Host>) -> Result<&'a mut Host> {
        *self.idle.lock() = Instant::now();
        if g.as_mut().is_some_and(|h| !matches!(h.child.try_wait(), Ok(None))) { *g = None; }
        if g.is_none() { *g = Some(self.spawn().await?); }
        Ok(g.as_mut().unwrap())
    }
    async fn online<'a>(&self, g: &'a mut Option<Host>) -> Result<&'a mut Host> {
        let h = self.up(g).await?;
        if !h.online {
            if self.call_on(h, "logged_in", json!({}), 10).await?["in"] != true { bail!("Sign in to your Bambu account under Settings."); }
            self.call_on(h, "connect", json!({}), 30).await?;
            let t = Instant::now();
            while self.call_on(h, "connected", json!({}), 10).await?["yes"] != true {
                if t.elapsed() > Duration::from_secs(30) { bail!("Bambu's cloud did not answer."); }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            h.online = true;
        }
        Ok(h)
    }
    /// Open the command channel to one printer. The plugin serves one at a time.
    async fn select(&self, h: &mut Host, dev: &str) -> Result<()> {
        if h.selected == dev { return Ok(()) }
        let mut ev = self.events.subscribe();
        let r = self.call_on(h, "select", json!({"dev": dev}), 20).await?;
        ensure!(r["rc"] == 0, "Bambu's cloud refused this printer ({}).", r["rc"]);
        let _ = tokio::time::timeout(Duration::from_secs(8), async { while let Ok(v) = ev.recv().await { if v["event"] == "printer" && v["dev"].as_str().is_some_and(|d| d.ends_with(dev)) { break } } }).await;
        self.call_on(h, "cert", json!({"dev": dev}), 10).await?;
        // The certificate is confirmed by a plain text message; commands are refused before that.
        let _ = tokio::time::timeout(Duration::from_secs(4), async { while let Ok(v) = ev.recv().await { if v["event"] == "message" && v["text"].as_str().is_some_and(|t| t.contains("device_cert_installed")) { break } } }).await;
        h.selected = dev.to_owned();
        Ok(())
    }

    pub async fn signin(&self, pasted: &str) -> Result<Value> {
        let t = ticket(pasted)?;
        let mut g = self.host.lock().await;
        let h = self.up(&mut g).await?;
        let r = self.call_on(h, "token", json!({"ticket": t}), 40).await?;
        ensure!(r["rc"] == 0 || r["http"] != 0, "Bambu's plugin could not reach Bambu. Your sign-in was not used, so check the internet connection and try again.");
        ensure!(r["rc"] == 0, "Bambu did not accept that sign-in ({}). Tickets expire quickly, so try again.", r["http"]);
        let tok: Value = serde_json::from_str(r["body"].as_str().unwrap_or("")).context("Unexpected answer from Bambu")?;
        let (acc, rf) = (text(&tok, &["access_token", "accessToken", "token"]).ok_or_else(|| anyhow!("Bambu sent no access token"))?, text(&tok, &["refresh_token", "refreshToken"]).unwrap_or_default());
        let r = self.call_on(h, "profile", json!({"token": acc}), 40).await?;
        let pf: Value = serde_json::from_str(r["body"].as_str().unwrap_or("")).context("Bambu sent no profile")?;
        let uid = text(&pf, &["uidStr", "uid", "id"]).ok_or_else(|| anyhow!("Bambu sent no profile"))?;
        let name = text(&pf, &["name", "account"]).unwrap_or_else(|| "Bambu account".into());
        let user = json!({"command":"user_login","data":{"token":acc,"access_token":acc,"refresh_token":rf,"expires_in":text(&tok,&["expires_in","expiresIn"]).unwrap_or_default(),"refresh_expires_in":text(&tok,&["refresh_expires_in","refreshExpiresIn"]).unwrap_or_default(),
            "user_id":uid,"uidStr":uid,"user":{"id":uid,"uid":uid,"uidStr":uid,"name":name,"account":pf["account"],"avatar":pf["avatar"]}}});
        let r = self.call_on(h, "login", json!({"user": user.to_string()}), 40).await?;
        ensure!(r["rc"] == 0 && r["in"] == true, "Bambu's plugin did not accept the sign-in.");
        std::fs::write(self.dir.join("account"), &name)?;
        *self.who.lock() = Some(name.clone());
        h.online = false;
        Ok(json!({"account": name}))
    }
    pub async fn signout(&self) -> Result<()> {
        let mut g = self.host.lock().await;
        if let Ok(h) = self.up(&mut g).await { let _ = self.call_on(h, "logout", json!({}), 20).await; }
        *g = None;
        let _ = std::fs::remove_file(self.dir.join("account"));
        *self.who.lock() = None;
        Ok(())
    }
    pub async fn devices(&self) -> Result<Value> {
        let mut g = self.host.lock().await;
        let h = self.online(&mut g).await?;
        let r = self.call_on(h, "devices", json!({}), 40).await?;
        ensure!(r["rc"] == 0, "Bambu did not list your printers ({}).", r["http"]);
        let v: Value = serde_json::from_str(r["body"].as_str().unwrap_or("")).context("Unexpected answer from Bambu")?;
        Ok(v["devices"].as_array().into_iter().flatten().map(|d| json!({"serial": d["dev_id"], "name": text(d, &["dev_name", "name"]), "model": text(d, &["dev_product_name", "dev_model_name"]), "online": d["dev_online"]})).collect())
    }
    async fn send(&self, dev: &str, v: &Value) -> Result<()> {
        let mut g = self.host.lock().await;
        let h = self.online(&mut g).await?;
        self.select(h, dev).await?;
        for i in 0..2 {
            let r = self.call_on(h, "send", json!({"dev": dev, "text": v.to_string()}), 20).await?;
            if r["rc"] == 0 { return Ok(()) }
            if i == 1 { bail!("Bambu's cloud did not take the command ({}).", r["rc"]) }
            h.selected.clear();
            self.select(h, dev).await?;
        }
        Ok(())
    }
    /// `renew`: the printer did not recognise us, so open the channel anew and hand it our certificate again.
    pub async fn cmd(&self, dev: &str, v: &Value, renew: bool) -> Result<()> {
        ensure!(!dev.is_empty() && v.is_object(), "Bad command");
        if renew {
            let mut g = self.host.lock().await;
            let h = self.online(&mut g).await?;
            let _ = self.call_on(h, "select", json!({"dev": ""}), 20).await;
            h.selected.clear();
        }
        self.send(dev, v).await
    }
    pub async fn print(&self, file: &Path, m: &Value) -> Result<()> {
        let _p = self.printing.lock().await;
        let dev = m["dev"].as_str().unwrap_or("").to_owned();
        let o = &m["opts"];
        let mut name = m["name"].as_str().unwrap_or("print").trim_end_matches(".3mf").trim_end_matches(".gcode").to_owned();
        if name.is_empty() { name = "print".into() }
        let path = file.with_file_name("print.gcode.3mf");
        tokio::fs::rename(file, &path).await?;
        let mut ev = self.events.subscribe();
        {
            let mut g = self.host.lock().await;
            let h = self.online(&mut g).await?;
            self.select(h, &dev).await?;
            let map: Vec<i64> = o["ams_map"].as_array().into_iter().flatten().filter_map(|x| x.as_i64()).collect();
            let map2: Vec<Value> = map.iter().map(|t| if *t < 0 { json!({"ams_id":255,"slot_id":255}) } else { json!({"ams_id":t/4,"slot_id":t%4}) }).collect();
            self.call_on(h, "print", json!({"dev":dev,"name":name,"file":path,"plate":m["plate"],"use_ams":o["use_ams"],"level":o["level"],"flow":o["flow_cali"],"timelapse":o["timelapse"],
                "ams_mapping": if map.is_empty() { String::new() } else { json!(map).to_string() }, "ams_mapping2": if map.is_empty() { String::new() } else { json!(map2).to_string() }}), 20).await?;
        }
        let r = tokio::time::timeout(Duration::from_secs(840), async {
            loop {
                match ev.recv().await {
                    Ok(v) if v["event"] == "print_done" => return Ok(v["rc"].as_i64().unwrap_or(-1)),
                    Ok(v) if v["event"] == "stopped" => bail!("Bambu's plugin stopped while sending. Check the printer before trying again."),
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => *self.idle.lock() = Instant::now(),
                    Err(_) => bail!("Shutting down."),
                }
            }
        }).await.context("Sending took too long. Check the printer before trying again.")??;
        match r {
            0 => Ok(()),
            -3090 => bail!("The file is over Bambu's 1 GB limit."),
            -3130 => bail!("The file was uploaded, but the printer did not confirm it. Check its screen before trying again."),
            -3140 => bail!("Bambu's cloud is not ready for this printer yet. Wait a minute and try again."),
            c => bail!("Bambu's cloud did not take the print ({c})."),
        }
    }

    // ---- video ----
    /// Live H.264 through the account: no access code, and nothing to switch on at the printer.
    pub async fn camera(&self, dev: &str) -> Result<impl futures_util::Stream<Item = std::io::Result<Bytes>> + use<>> {
        ensure!(!dev.is_empty() && dev.len() <= 40 && dev.chars().all(|c| c.is_ascii_alphanumeric()), "Bad serial number");
        ensure!(self.lib().exists(), "Bambu's plugin is not installed. Install it under Settings.");
        let _one = self.asking.lock().await;
        let running = self.films.lock().get(dev).map(|f| (f.clone(), f.tx.subscribe()));
        if let Some((f, rx)) = running { return Ok(show(f, rx)) }
        let url = {
            if !self.video().exists() { self.install().await.context("Bambu's video part could not be downloaded")?; }
            let mut ev = self.events.subscribe();
            // The plugin gives no address before it has seen the printer's own report.
            self.send(dev, &json!({"info":{"sequence_id":"0","command":"get_version"}})).await?;
            self.send(dev, &json!({"pushing":{"sequence_id":"0","command":"pushall","version":1,"push_target":1}})).await?;
            let mine = |v: &Value| v["dev"].as_str().is_some_and(|d| d.ends_with(dev));
            let ver = tokio::time::timeout(Duration::from_secs(6), async { loop {
                match ev.recv().await {
                    Ok(v) if v["event"] == "message" && mine(&v) => if let Some(x) = ota(v["text"].as_str().unwrap_or("")) { return x },
                    Err(broadcast::error::RecvError::Closed) => return String::new(),
                    _ => {}
                }
            } }).await.unwrap_or_default();
            let mut url = None;
            for _ in 0..3 {
                { let mut g = self.host.lock().await; let h = self.online(&mut g).await?; self.call_on(h, "camera", json!({"dev": dev, "version": ver}), 20).await?; }
                url = tokio::time::timeout(Duration::from_secs(5), async { loop {
                    match ev.recv().await {
                        Ok(v) if v["event"] == "camera" && mine(&v) => return v["url"].as_str().map(str::to_owned),
                        Ok(v) if v["event"] == "stopped" => return None,
                        Err(broadcast::error::RecvError::Closed) => return None,
                        _ => {}
                    }
                } }).await.ok().flatten();
                if url.is_some() { break }
            }
            let u = url.filter(|u| u.starts_with("bambu:///") && !u.contains(['\n', '\r'])).ok_or_else(|| anyhow!("Bambu gave no video for this printer. Is it switched on?"))?;
            let id = std::fs::read_to_string(self.dir.join("device-id")).unwrap_or_default();
            format!("{u}&device={dev}&net_ver={SERIES}.60&dev_ver={ver}&cli_id={}&cli_ver={SERIES}.60\n", id.trim())
        };
        // A process of its own, so that whatever the library does, it cannot take the account connection with it.
        let mut c = Command::new(crate::var("PW_BAMBU_HOST", "/app/bambu-host")).arg("cam").arg(self.video()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn().context("Bambu's plugin host is missing")?;
        let mut inp = c.stdin.take().unwrap();
        inp.write_all(url.as_bytes()).await?;
        let mut out = BufReader::with_capacity(64 << 10, c.stdout.take().unwrap());
        let (tx, rx) = broadcast::channel(90);
        let film = Film { size: Default::default(), tx: tx.clone() };
        self.films.lock().insert(dev.into(), film.clone());
        let (films, closing, size, dev) = (self.films.clone(), self.closing.clone(), film.size.clone(), dev.to_owned());
        tokio::spawn(async move {
            let pump = async {
                loop {
                    let mut h = [0u8; 13];
                    if out.read_exact(&mut h).await.is_err() { return }
                    let n = u32::from_be_bytes(h[..4].try_into().unwrap()) as usize;
                    if n > 8 << 20 { return }
                    let mut b = vec![0u8; 13 + n];
                    b[..13].copy_from_slice(&h);
                    if out.read_exact(&mut b[13..]).await.is_err() { return }
                    let b = Bytes::from(b);
                    if h[4] & 2 != 0 { *size.lock() = Some(b.clone()) }
                    let _ = tx.send(b);
                }
            };
            let alone = async {
                let mut last = Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    if tx.receiver_count() > 0 { last = Instant::now() }
                    if last.elapsed() > Duration::from_secs(5) { return }
                }
            };
            tokio::select! { _ = pump => {}, _ = alone => {}, _ = closing.cancelled() => {} }
            // Hang up politely: the printer has few places, and keeps a cut-off one taken for a while.
            drop(inp);
            drop(out);
            if tokio::time::timeout(Duration::from_secs(4), c.wait()).await.is_err() { let _ = c.kill().await; }
            films.lock().remove(&dev);
        });
        Ok(show(film, rx))
    }

    // ---- live reports ----
    pub async fn watch(&self, dev: &str) -> Result<broadcast::Receiver<Value>> {
        ensure!(dev.len() <= 40 && dev.chars().all(|c| c.is_ascii_alphanumeric()), "Bad serial number");
        let rx = self.events.subscribe();
        *self.watched.lock().entry(dev.into()).or_default() += 1;
        let r: Result<()> = async {
            let mut g = self.host.lock().await;
            let h = self.online(&mut g).await?;
            let all: Vec<String> = self.watched.lock().keys().cloned().collect();
            let r = self.call_on(h, "subscribe", json!({"devs": all}), 30).await?;
            ensure!(r["rc"] == 0, "Bambu's cloud refused this printer ({}).", r["rc"]);
            Ok(())
        }.await;
        if let Err(e) = r { self.unwatch(dev); return Err(e) }
        let _ = self.send(dev, &json!({"pushing":{"sequence_id":"0","command":"pushall","version":1,"push_target":1}})).await;
        Ok(rx)
    }
    fn unwatch(&self, dev: &str) {
        let mut w = self.watched.lock();
        if let Some(n) = w.get_mut(dev) { *n -= 1; if *n == 0 { w.remove(dev); } }
        *self.idle.lock() = Instant::now();
    }
    pub async fn serve(&self, mut ws: WebSocket, mut rx: broadcast::Receiver<Value>, dev: String) {
        loop {
            tokio::select! {
                r = rx.recv() => match r {
                    Ok(v) if v["event"] == "message" && v["dev"].as_str().is_some_and(|d| d.ends_with(&dev)) => {
                        let t = v["text"].as_str().unwrap_or("");
                        if t.starts_with('{') && ws.send(Message::text(t.to_owned())).await.is_err() { break }
                    }
                    Ok(v) if v["event"] == "stopped" => break,
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => break,
                },
                m = ws.recv() => if !matches!(m, Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Text(_)))) { break }
            }
        }
        self.unwatch(&dev);
    }
    pub async fn rest(&self) {
        if !self.watched.lock().is_empty() || self.idle.lock().elapsed() < Duration::from_secs(120) || self.printing.try_lock().is_err() { return }
        if let Ok(mut g) = self.host.try_lock() { *g = None; }
    }
    pub async fn stop(&self) {
        self.closing.cancel();
        let t = Instant::now();
        while !self.films.lock().is_empty() && t.elapsed() < Duration::from_secs(5) { tokio::time::sleep(Duration::from_millis(50)).await }
        *self.host.lock().await = None;
    }
}
/// What one viewer gets: the picture size, then everything from the next full picture on.
fn show(f: Film, rx: broadcast::Receiver<Bytes>) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> + use<> {
    let Film { size, tx } = f;
    drop(tx); // or the end of the video would never reach this viewer
    futures_util::stream::unfold((rx, size, false, false), |(mut rx, size, mut sized, mut going)| async move {
        loop {
            match rx.recv().await {
                Ok(b) if b[4] & 2 != 0 => { if !sized { sized = true; return Some((Ok(b), (rx, size, sized, going))) } }
                Ok(b) => {
                    if !going && b[4] & 1 == 0 { continue }
                    going = true;
                    let b = if sized { b } else { sized = true; match size.lock().as_ref() { Some(s) => [&s[..], &b[..]].concat().into(), None => b } };
                    return Some((Ok(b), (rx, size, sized, going)));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => going = false,
                Err(_) => return None,
            }
        }
    })
}
/// The printer's firmware version, out of its version report.
fn ota(t: &str) -> Option<String> {
    let v: Value = serde_json::from_str(t).ok()?;
    v["info"]["module"].as_array()?.iter().find(|m| m["name"] == "ota")?["sw_ver"].as_str().filter(|s| s.len() < 24 && s.chars().all(|c| c.is_ascii_digit() || c == '.')).map(Into::into)
}
fn uuid() -> Result<String> { Ok(std::fs::read_to_string("/proc/sys/kernel/random/uuid")?.trim().to_owned()) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tickets() {
        assert_eq!(ticket("http://localhost:13618/?ticket=abc&x=1").unwrap(), "abc");
        assert_eq!(ticket(" http://localhost:13618/#ticket=z%2B1 ").unwrap(), "z+1");
        assert!(ticket("https://evil.example/?ticket=abc").is_err());
        assert!(ticket("http://localhost:13618/").is_err());
        assert!(signin_url().contains("to=https%3A%2F%2Fbambulab.com%2Fsign-in%2Fcallback"));
    }
}

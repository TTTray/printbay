// SPDX-License-Identifier: AGPL-3.0-or-later
//! One connection per camera, shared by everyone watching and closed when nobody is.
use crate::{app::App, config::PrinterCfg, mp4, video};
use anyhow::{Context, Result, anyhow, bail};
use axum::extract::ws::{Message, WebSocket};
use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;
use parking_lot::Mutex;
use serde_json::json;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::sync::broadcast;

#[derive(Clone, PartialEq)]
enum Source {
    Mjpeg(String),
    Rtsps { host: String, port: u16, user: String, pass: String, path: String },
    Cloud, // through the Bambu account and the helper
}

#[derive(Clone)]
struct Clip { codec: String, init: Bytes, avcc: Bytes }

pub struct Cam {
    http: reqwest::Client,
    worker: crate::worker::Worker,
    src: Mutex<Option<Source>>,
    cloud: Mutex<Option<String>>, // serial number, when the account can carry video
    tx: broadcast::Sender<Bytes>,
    busy: AtomicBool,
    used: Mutex<Instant>, // the last time anyone wanted a still picture
    clip: Mutex<Option<Clip>>,
    gop: Mutex<Vec<Bytes>>,
    key: Mutex<Option<(Instant, Bytes)>>, // last raw keyframe
    last: Mutex<Option<(Instant, Bytes)>>, // last JPEG
    file: std::path::PathBuf, // the same, on disk, so it outlives a restart
    saved: Mutex<Option<Instant>>,
    snap: tokio::sync::Mutex<()>,
    pub error: Mutex<String>,
}

const LINGER: Duration = Duration::from_secs(8);

impl Cam {
    pub fn new(app: &Arc<App>, c: &PrinterCfg) -> Arc<Self> {
        let s = Self {
            http: app.http.clone(), worker: app.worker.clone(), src: Mutex::new(None), cloud: Default::default(), tx: broadcast::channel(8).0, busy: AtomicBool::new(false), used: Mutex::new(Instant::now()),
            clip: Mutex::new(None), gop: Default::default(), key: Default::default(), last: Default::default(), file: app.env.data.join("last").join(format!("{}.jpg", c.id)), saved: Default::default(), snap: Default::default(), error: Default::default(),
        };
        if !c.camera_url.is_empty() { s.set_source(&c.camera_url) }
        Arc::new(s)
    }
    pub fn set_source(&self, url: &str) {
        if let Some(r) = url.strip_prefix("rtsps://").or_else(|| url.strip_prefix("rtsp://")) {
            if let Ok(u) = url::Url::parse(&format!("rtsp://{r}")) {
                let tls = url.starts_with("rtsps");
                *self.src.lock() = Some(Source::Rtsps {
                    host: u.host_str().unwrap_or("").into(), port: u.port().unwrap_or(if tls { 322 } else { 554 }),
                    user: u.username().into(), pass: u.password().unwrap_or("").into(),
                    path: if tls { u.path().into() } else { format!("plain:{}", u.path()) },
                });
            }
            return;
        }
        *self.src.lock() = Some(Source::Mjpeg(url.into()));
    }
    /// Video through the account: the only source, or the fallback when the printer's own is off.
    pub fn set_cloud(&self, serial: &str) {
        *self.cloud.lock() = Some(serial.into());
        self.src.lock().get_or_insert(Source::Cloud);
    }
    fn h264(&self) -> bool { matches!(*self.src.lock(), Some(Source::Rtsps { .. } | Source::Cloud)) }
    pub fn set_rtsps(&self, host: &str, port: u16, user: &str, pass: &str, path: &str) {
        *self.src.lock() = Some(Source::Rtsps { host: host.into(), port, user: user.into(), pass: pass.into(), path: path.into() });
    }
    /// Remember a whole picture. Weak Wi-Fi can cut one short; those are refused.
    fn keep(&self, b: &Bytes) -> bool {
        if !whole(b) { return false }
        *self.last.lock() = Some((Instant::now(), b.clone()));
        let mut s = self.saved.lock();
        if s.is_none_or(|t| t.elapsed() > Duration::from_secs(if cfg!(debug_assertions) { 1 } else { 60 })) {
            *s = Some(Instant::now());
            let (f, b) = (self.file.clone(), b.clone());
            tokio::task::spawn_blocking(move || { let t = f.with_extension("new"); let _ = std::fs::write(&t, b).and_then(|_| std::fs::rename(&t, &f)); });
        }
        true
    }
    /// The newest picture there is, however old, and when it was taken.
    pub fn newest(&self) -> Option<(i64, Bytes)> {
        if let Some(l) = self.last.lock().as_ref() { return Some((crate::model::now() - l.0.elapsed().as_secs() as i64, l.1.clone())) }
        Some((self.newest_at()?, std::fs::read(&self.file).ok()?.into()))
    }
    pub fn newest_at(&self) -> Option<i64> {
        if let Some(l) = self.last.lock().as_ref() { return Some(crate::model::now() - l.0.elapsed().as_secs() as i64) }
        std::fs::metadata(&self.file).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
    }
    pub fn present(&self) -> bool { self.src.lock().is_some() }

    fn start(self: &Arc<Self>) {
        if self.busy.swap(true, Ordering::AcqRel) { return }
        let me = self.clone();
        tokio::spawn(async move {
            let src = me.src.lock().clone();
            let run = async {
                match &src {
                    Some(Source::Mjpeg(u)) => me.mjpeg(u).await,
                    Some(Source::Rtsps { host, port, user, pass, path }) => {
                        let e = match me.rtsp(host, *port, user, pass, path).await { Ok(()) => return Ok(()), Err(e) => e };
                        if me.cloud.lock().is_none() { return Err(e) }
                        *me.clip.lock() = None;
                        me.gop.lock().clear();
                        me.account().await.map_err(|c| anyhow!("{} Through your Bambu account: {}", crate::api::plain(&e), crate::api::plain(&c)))
                    }
                    Some(Source::Cloud) => me.account().await,
                    None => bail!("No camera"),
                }
            };
            let idle = async {
                let mut since = Instant::now();
                loop {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if me.tx.receiver_count() > 0 { since = Instant::now() }
                    // Opening video through the account takes seconds, so keep it across failure checks.
                    if since.elapsed().min(me.used.lock().elapsed()) > if me.cloud.lock().is_some() { LINGER * 3 } else { LINGER } { return }
                }
            };
            tokio::select! {
                r = run => *me.error.lock() = r.err().map(|e| crate::api::plain(&e)).unwrap_or_default(),
                _ = idle => me.error.lock().clear(),
            }
            *me.clip.lock() = None;
            me.gop.lock().clear();
            me.busy.store(false, Ordering::Release);
        });
    }

    async fn mjpeg(&self, url: &str) -> Result<()> {
        let r = tokio::time::timeout(Duration::from_secs(8), self.http.get(url).send()).await.context("Camera did not answer")??.error_for_status().context("Camera refused")?;
        let mut st = r.bytes_stream();
        let mut b = BytesMut::new();
        loop {
            let c = tokio::time::timeout(Duration::from_secs(10), st.next()).await.context("Camera stopped")?.ok_or_else(|| anyhow!("Camera closed the stream"))??;
            b.extend_from_slice(&c);
            while let Some(f) = next_jpeg(&mut b) {
                if self.keep(&f) { let _ = self.tx.send(f); }
            }
            if b.len() > 8 << 20 { bail!("Camera sent something that is not a picture") }
        }
    }

    async fn rtsp(&self, host: &str, port: u16, user: &str, pass: &str, path: &str) -> Result<()> {
        use retina::{client::*, codec::{CodecItem, ParametersRef}};
        let (path, plain) = path.strip_prefix("plain:").map(|p| (p, true)).unwrap_or((path, false));
        // The RTSP library has no TLS, so a private local relay adds it.
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let lp = relay.local_addr()?.port();
        let (h2, up) = (host.to_owned(), async move |h: String| -> Result<()> {
            let (mut a, _) = relay.accept().await?;
            let s = tokio::time::timeout(Duration::from_secs(8), tokio::net::TcpStream::connect((h.as_str(), port))).await.context("Camera did not answer")?
                .map_err(|_| anyhow!("Camera is off. On the printer's screen, turn on LAN Only Liveview."))?;
            if plain {
                let mut s = s;
                tokio::io::copy_bidirectional(&mut a, &mut s).await?;
            } else {
                let c = tokio_rustls::TlsConnector::from(crate::driver::bambu::first_contact());
                let mut s = c.connect(rustls::pki_types::ServerName::try_from(h)?, s).await?;
                tokio::io::copy_bidirectional(&mut a, &mut s).await?;
            }
            bail!("Camera closed the stream")
        });
        let play = async {
            let u = url::Url::parse(&format!("rtsp://127.0.0.1:{lp}{path}"))?;
            let creds = (!user.is_empty()).then(|| Credentials { username: user.into(), password: pass.into() });
            let mut s = Session::describe(u, SessionOptions::default().creds(creds).user_agent("Print Bay".into())).await.map_err(|e| anyhow!("{e}"))?;
            let i = s.streams().iter().position(|s| s.media() == "video" && s.encoding_name() == "h264").ok_or_else(|| anyhow!("Camera has no H.264 stream"))?;
            s.setup(i, SetupOptions::default().transport(Transport::Tcp(Default::default()))).await.map_err(|e| anyhow!("{e}"))?;
            let mut d = s.play(PlayOptions::default().initial_timestamp(InitialTimestampPolicy::Permissive).enforce_timestamps_with_max_jump_secs(std::num::NonZeroU32::new(10).unwrap())).await.map_err(|e| anyhow!("{e}"))?.demuxed().map_err(|e| anyhow!("{e}"))?;
            let mut feed = Feed::default();
            loop {
                let it = tokio::time::timeout(Duration::from_secs(15), d.next()).await.context("Camera stopped")?.ok_or_else(|| anyhow!("Camera closed the stream"))?.map_err(|e| anyhow!("{e}"))?;
                let CodecItem::VideoFrame(f) = it else { continue };
                if self.clip.lock().is_none() || f.has_new_parameters() {
                    if let Some(ParametersRef::Video(v)) = d.streams()[i].parameters() {
                        let (w, h) = v.pixel_dimensions();
                        *self.clip.lock() = Some(Clip {
                            codec: v.rfc6381_codec().into(), avcc: v.extra_data().to_vec().into(),
                            init: mp4::init_segment(v.extra_data(), w as u16, h as u16, 90000).into(),
                        });
                        self.gop.lock().clear();
                    }
                }
                feed.frame(self, f.timestamp().elapsed(), f.is_random_access_point(), f.data());
            }
        };
        tokio::select! { r = play => r, r = up(h2) => r }
    }

    async fn account(&self) -> Result<()> {
        let dev = self.cloud.lock().clone().ok_or_else(|| anyhow!("No camera"))?;
        let r = tokio::time::timeout(Duration::from_secs(60), self.worker.bambu_cam(&self.http, &dev)).await.context("Bambu's video did not start")??;
        let mut st = r.bytes_stream();
        let (mut b, mut feed, mut size, mut head) = (BytesMut::new(), Feed::default(), (0u16, 0u16), Vec::new());
        loop {
            while b.len() >= 13 {
                let n = u32::from_be_bytes(b[..4].try_into().unwrap()) as usize;
                if n > 8 << 20 { bail!("Bad video data") }
                if b.len() < 13 + n { break }
                let rec = b.split_to(13 + n);
                let (flags, time, data) = (rec[4], u64::from_be_bytes(rec[5..13].try_into().unwrap()), &rec[13..]);
                if flags & 2 != 0 {
                    let t = String::from_utf8_lossy(data);
                    let mut i = t.split(' ').filter_map(|x| x.parse().ok());
                    size = (i.next().unwrap_or(1920), i.next().unwrap_or(1080));
                    continue;
                }
                let (mut sps, mut pps, mut key, mut out) = (None, None, false, Vec::with_capacity(n + 16));
                for u in video::nals(data) {
                    match u[0] & 31 {
                        7 => sps = Some(u),
                        8 => pps = Some(u),
                        9 => {}
                        t => { key |= t == 5; out.extend((u.len() as u32).to_be_bytes()); out.extend(u) }
                    }
                }
                if let (Some(s), Some(p)) = (sps.filter(|s| s.len() > 3), pps) {
                    let avcc = mp4::make_avcc(s, p);
                    if avcc != head {
                        *self.clip.lock() = Some(Clip { codec: format!("avc1.{:02x}{:02x}{:02x}", s[1], s[2], s[3]), init: mp4::init_segment(&avcc, size.0, size.1, 90000).into(), avcc: avcc.clone().into() });
                        self.gop.lock().clear();
                        head = avcc;
                    }
                }
                if !out.is_empty() && !head.is_empty() { feed.frame(self, (time as i64).wrapping_mul(9) / 1000, key, &out) }
            }
            let c = tokio::time::timeout(Duration::from_secs(25), st.next()).await.context("Camera stopped")?.ok_or_else(|| anyhow!("Bambu closed the video"))??;
            b.extend_from_slice(&c);
        }
    }

    /// A still picture, at most `age` old.
    pub async fn snapshot(self: &Arc<Self>, age: Duration) -> Result<Bytes> {
        *self.used.lock() = Instant::now();
        let fresh = || self.last.lock().as_ref().filter(|l| l.0.elapsed() < age).map(|l| l.1.clone());
        if let Some(j) = fresh() { return Ok(j) }
        let _g = self.snap.lock().await;
        if let Some(j) = fresh() { return Ok(j) }
        let src = self.src.lock().clone().ok_or_else(|| anyhow!("This printer has no camera."))?;
        match src {
            Source::Mjpeg(u) if u.contains("action=stream") => {
                let r = self.http.get(u.replace("action=stream", "action=snapshot")).timeout(Duration::from_secs(15)).send().await.context("Camera did not answer")?.error_for_status()?;
                let b = r.bytes().await?;
                if !b.starts_with(&[0xff, 0xd8]) { bail!("Camera did not send a picture") }
                if !self.keep(&b) { bail!("The picture arrived cut off. The printer's connection is weak.") }
                Ok(b)
            }
            Source::Mjpeg(_) => {
                let mut rx = self.tx.subscribe();
                self.start();
                self.wait(async { loop { match rx.recv().await { Ok(b) => return Some(b), Err(broadcast::error::RecvError::Lagged(_)) => {}, Err(_) => return None } } }).await
            }
            Source::Rtsps { .. } | Source::Cloud => {
                let _rx = self.tx.subscribe();
                self.start();
                let k = self.wait(async { loop {
                    if let Some(k) = self.key.lock().as_ref().filter(|k| k.0.elapsed() < age.max(Duration::from_secs(3))) { return Some(k.1.clone()) }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                } }).await?;
                let avcc = self.clip.lock().as_ref().map(|c| c.avcc.clone()).ok_or_else(|| anyhow!("Camera is not ready"))?;
                let j: Bytes = tokio::task::spawn_blocking(move || video::keyframe_to_jpeg(&avcc, &k)).await??.into();
                self.keep(&j);
                Ok(j)
            }
        }
    }
    async fn wait(&self, f: impl Future<Output = Option<Bytes>>) -> Result<Bytes> {
        let fail = async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if !self.busy.load(Ordering::Acquire) { return }
            }
        };
        tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(if self.cloud.lock().is_some() { 40 } else { 12 }), f) => r.ok().flatten().ok_or_else(|| anyhow!("Camera did not answer")),
            _ = fail => { let e = self.error.lock().clone(); bail!("{}", if e.is_empty() { "Camera stopped".into() } else { e }) }
        }
    }

    /// Live view over a WebSocket. Pictures go out only as fast as the page confirms them.
    pub async fn serve(self: Arc<Self>, mut ws: WebSocket, alive: impl Fn() -> bool) {
        let h264 = self.h264();
        let mut tries = 0;
        let mut check = tokio::time::interval(Duration::from_secs(30));
        loop {
            let mut rx = self.tx.subscribe();
            self.start();
            if h264 {
                // Wait for the stream, then replay from the last full picture.
                let t = Instant::now();
                while self.busy.load(Ordering::Acquire) && t.elapsed() < Duration::from_secs(40) && (self.clip.lock().is_none() || self.gop.lock().is_empty()) {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                let clip = self.clip.lock().clone();
                if let Some(c) = clip {
                    let gop = { let g = self.gop.lock(); rx = self.tx.subscribe(); g.clone() };
                    if ws.send(Message::text(json!({"kind":"h264","codec":c.codec}).to_string())).await.is_err() || ws.send(Message::Binary(c.init)).await.is_err() { return }
                    for f in gop { if ws.send(Message::Binary(f)).await.is_err() { return } }
                }
            } else if ws.send(Message::text(r#"{"kind":"jpeg"}"#)).await.is_err() { return }
            let (mut credit, mut hold) = (2i32, None::<Bytes>);
            let mut quiet = Instant::now();
            loop {
                tokio::select! {
                    m = ws.recv() => match m {
                        Some(Ok(Message::Text(_))) => {
                            credit = (credit + 1).min(3);
                            if let Some(f) = hold.take() { credit -= 1; if ws.send(Message::Binary(f)).await.is_err() { return } }
                        }
                        Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                        _ => {}
                    },
                    r = rx.recv() => {
                        tries = 0;
                        quiet = Instant::now();
                        match r {
                            Ok(f) if h264 => if ws.send(Message::Binary(f)).await.is_err() { return },
                            Ok(f) => if credit > 0 { credit -= 1; if ws.send(Message::Binary(f)).await.is_err() { return } } else { hold = Some(f) },
                            // Missing pieces would garble the picture: start again from a full one.
                            Err(broadcast::error::RecvError::Lagged(_)) if h264 => break,
                            Err(_) => {}
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        if !self.busy.load(Ordering::Acquire) || quiet.elapsed() > Duration::from_secs(20) { break }
                    }
                    _ = check.tick() => if !alive() { return }
                }
            }
            if !self.busy.load(Ordering::Acquire) {
                tries += 1;
                let e = self.error.lock().clone();
                if ws.send(Message::text(json!({"kind":"error","text":e}).to_string())).await.is_err() { return }
                let nap = tokio::time::sleep(Duration::from_secs((tries * 3).min(20)));
                tokio::pin!(nap);
                loop { tokio::select! { _ = &mut nap => break, m = ws.recv() => if !matches!(m, Some(Ok(_))) { return } } }
            }
        }
    }
}

/// Turns camera frames into what browsers play, and keeps the newest full picture.
#[derive(Default)]
struct Feed { seq: u32, prev: Option<i64>, t0: Option<i64> }
impl Feed {
    /// `t` in 1/90000 s, `data` as length-prefixed NAL units.
    fn frame(&mut self, c: &Cam, t: i64, key: bool, data: &[u8]) {
        let base = *self.t0.get_or_insert(t);
        let dur = self.prev.map(|p| (t - p).clamp(1, 90000)).unwrap_or(3000) as u32;
        self.prev = Some(t);
        self.seq += 1;
        let frag: Bytes = mp4::fragment(self.seq, (t - base).max(0) as u64, dur, key, data).into();
        {
            let mut g = c.gop.lock();
            if key { g.clear() }
            if key || !g.is_empty() { g.push(frag.clone()) }
            if g.len() > 600 { g.clear() }
            let _ = c.tx.send(frag);
        }
        if key { *c.key.lock() = Some((Instant::now(), data.to_vec().into())) }
    }
}

/// A whole JPEG carries its end mark, give or take some padding.
fn whole(b: &[u8]) -> bool { b.starts_with(&[0xff, 0xd8]) && b[b.len().saturating_sub(256)..].windows(2).any(|w| w == [0xff, 0xd9]) }

/// Cut one complete JPEG out of the buffer.
fn next_jpeg(b: &mut BytesMut) -> Option<Bytes> {
    let head = b.windows(4).position(|w| w == b"\r\n\r\n")?;
    let h = &b[..head];
    let len = h.split(|c| *c == b'\n').find_map(|l| {
        let l = std::str::from_utf8(l).ok()?;
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
    }).filter(|n| *n <= 8 << 20);
    let at = head + 4;
    let end = match len {
        Some(n) => at + n,
        None => at + b[at..].windows(2).position(|w| w == [0xff, 0xd9])? + 2,
    };
    if b.len() < end { return None }
    let mut f = b.split_to(end);
    let j = f.split_off(at).freeze();
    j.starts_with(&[0xff, 0xd8]).then_some(j)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cut_off_pictures() {
        let j = crate::video::to_jpeg(&vec![90u8; 320 * 180 * 3], 320, 180).unwrap();
        assert!(whole(&j) && whole(&[&j[..], &[0; 40]].concat()));
        assert!(!whole(&j[..j.len() / 2]) && !whole(b"<html>"));
    }
    #[test]
    fn splits_frames() {
        let j = [0xffu8, 0xd8, 1, 2, 3, 0xff, 0xd9];
        let mut b = BytesMut::new();
        b.extend_from_slice(b"--x\r\nContent-Type: image/jpeg\r\nContent-Length: 7\r\n\r\n");
        assert!(next_jpeg(&mut b).is_none());
        b.extend_from_slice(&j);
        b.extend_from_slice(b"\r\n--x\r\nContent-Type: image/jpeg\r\n\r\n");
        b.extend_from_slice(&j);
        assert_eq!(&next_jpeg(&mut b).unwrap()[..], &j);
        assert_eq!(&next_jpeg(&mut b).unwrap()[..], &j);
        assert!(next_jpeg(&mut b).is_none());
        b.extend_from_slice(b"\r\n--x\r\nContent-Length: 18446744073709551615\r\n\r\n");
        b.extend_from_slice(&j);
        assert_eq!(&next_jpeg(&mut b).unwrap()[..], &j);
    }
}

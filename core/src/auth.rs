// SPDX-License-Identifier: AGPL-3.0-or-later
//! Login: password plus authenticator code, or a passkey. Accounts are created with a one-time code.
use crate::{app::App, config::Env, model::now};
use anyhow::{Result, anyhow, bail};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    extract::{ConnectInfo, FromRequestParts},
    http::{HeaderMap, StatusCode, header, request::Parts},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rand::RngCore;
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use webauthn_rs::prelude::*;

const SESSION_DAYS: i64 = 30;
const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn random_token(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}
/// Short code people can type: 10 letters from an unambiguous alphabet, about 50 bits.
fn human_code() -> String {
    let a = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789"; // 31 symbols
    let mut out = String::new();
    while out.len() < 11 {
        if out.len() == 5 {
            out.push('-');
            continue;
        }
        let mut b = [0u8; 1];
        rand::rng().fill_bytes(&mut b);
        if (b[0] as usize) < 248 {
            out.push(a[b[0] as usize % 31] as char);
        }
    }
    out
}
pub fn sha(s: &str) -> String { URL_SAFE_NO_PAD.encode(Sha256::digest(s.as_bytes())) }
fn norm(s: &str) -> String { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase() }

fn b32(b: &[u8]) -> String {
    let (mut buf, mut n, mut out) = (0u32, 0, String::new());
    for x in b {
        buf = buf << 8 | *x as u32;
        n += 8;
        while n >= 5 {
            n -= 5;
            out.push(B32[(buf >> n & 31) as usize] as char);
        }
    }
    if n > 0 {
        out.push(B32[(buf << (5 - n) & 31) as usize] as char);
    }
    out
}
fn unb32(s: &str) -> Vec<u8> {
    let (mut buf, mut n, mut out) = (0u32, 0, vec![]);
    for c in s.bytes() {
        let Some(v) = B32.iter().position(|x| *x == c) else { continue };
        buf = buf << 5 | v as u32;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((buf >> n) as u8);
        }
    }
    out
}
pub fn totp_at(secret: &str, step: i64) -> String {
    let mut m = Hmac::<sha1::Sha1>::new_from_slice(&unb32(secret)).expect("hmac key");
    m.update(&step.to_be_bytes());
    let h = m.finalize().into_bytes();
    let o = (h[19] & 15) as usize;
    let v = u32::from_be_bytes([h[o] & 0x7f, h[o + 1], h[o + 2], h[o + 3]]) % 1_000_000;
    format!("{v:06}")
}
/// Matching time step, newer than the last one used, so a code works once.
fn totp_ok(secret: &str, code: &str, last: i64) -> Option<i64> {
    let code: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    let t = now() / 30;
    (t - 1..=t + 1).find(|s| *s > last && ct_eq(&totp_at(secret, *s), &code))
}
pub fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |x, (p, q)| x | (p ^ q)) == 0
}

struct Pending { name: String, pass: String, totp: String, until: Instant }

#[derive(Default)]
struct Fails { n: u32, until: Option<Instant>, last: Option<Instant> }

pub struct Auth {
    webauthn: Option<Webauthn>,
    pending: Mutex<HashMap<String, Pending>>,
    reg: Mutex<HashMap<i64, (PasskeyRegistration, Instant)>>,
    login: Mutex<HashMap<String, (i64, PasskeyAuthentication, Instant)>>,
    fails: Mutex<HashMap<String, Fails>>,
    hashing: tokio::sync::Semaphore,
}

#[derive(Serialize)]
pub struct Enrol { pub secret: String, pub qr: String }

impl Auth {
    pub fn new(env: &Env) -> Result<Self> {
        let webauthn = match &env.public_url {
            Some(u) => {
                let host = u.host_str().ok_or_else(|| anyhow!("PB_PUBLIC_URL has no host"))?;
                Some(WebauthnBuilder::new(host, u)?.rp_name("Print Bay").build()?)
            }
            None => None,
        };
        Ok(Self {
            webauthn, pending: Default::default(), reg: Default::default(), login: Default::default(),
            fails: Default::default(), hashing: tokio::sync::Semaphore::new(1),
        })
    }
    pub fn passkeys_on(&self) -> bool { self.webauthn.is_some() }

    /// Refuse early when this address has failed too often.
    pub fn gate(&self, key: &str) -> Result<()> {
        let mut f = self.fails.lock();
        f.retain(|_, x| x.last.is_none_or(|t| t.elapsed() < Duration::from_secs(3600)));
        if let Some(u) = f.get(key).and_then(|x| x.until) {
            if u > Instant::now() {
                bail!("Too many attempts. Try again in {} minutes.", (u - Instant::now()).as_secs() / 60 + 1);
            }
        }
        Ok(())
    }
    pub fn failed(&self, key: &str, limit: u32) { let _ = self.attempt(key, limit); }
    /// Take one try before anything is checked, so a burst sent at the same instant cannot outrun the count.
    pub fn attempt(&self, key: &str, limit: u32) -> Result<()> {
        self.gate(key)?;
        let mut f = self.fails.lock();
        if f.len() > 10_000 && !f.contains_key(key) {
            // Forget the oldest, never all: a flood must not free the ones already locked.
            if let Some(k) = f.iter().filter(|x| x.1.until.is_none()).min_by_key(|x| x.1.last).map(|x| x.0.clone()) { f.remove(&k); }
        }
        let e = f.entry(key.to_owned()).or_default();
        match e.until {
            Some(u) if u > Instant::now() => bail!("Too many attempts. Try again in 15 minutes."),
            Some(_) => *e = Default::default(),
            None => {}
        }
        e.n += 1;
        e.last = Some(Instant::now());
        if e.n >= limit { e.until = Some(Instant::now() + Duration::from_secs(900)) }
        Ok(())
    }
    /// That try was fine: give it back. Earlier wrong ones still count, or one good sign-in would allow endless guesses at others.
    pub fn passed(&self, key: &str) {
        if let Some(e) = self.fails.lock().get_mut(key) { e.n = e.n.saturating_sub(1); e.until = None; }
    }

    pub async fn new_hash(&self, pass: String) -> Result<String> { self.hash(pass).await }
    async fn hash(&self, pass: String) -> Result<String> {
        let _g = self.hashing.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let mut b = [0u8; 16];
            rand::rng().fill_bytes(&mut b);
            let salt = SaltString::encode_b64(&b).map_err(|e| anyhow!("{e}"))?;
            Ok(Argon2::default().hash_password(pass.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?.to_string())
        })
        .await?
    }
    async fn verify(&self, pass: String, hash: String) -> bool {
        let Ok(_g) = self.hashing.acquire().await else { return false };
        tokio::task::spawn_blocking(move || {
            PasswordHash::new(&hash).is_ok_and(|h| Argon2::default().verify_password(pass.as_bytes(), &h).is_ok())
        })
        .await
        .unwrap_or(false)
    }
}

/// A one-time code that lets someone create an account. Stored hashed, 24 hours.
pub fn make_invite(app: &App, view: bool) -> Result<String> {
    let c = human_code();
    let mut v = invites(app);
    v.push((sha(&norm(&c)), now() + 86400, view));
    app.db.set("invites", &v)?;
    Ok(c)
}
/// Hash, end, and whether it only allows looking. The three belong together: what a code allows must never get lost.
fn invites(app: &App) -> Vec<(String, i64, bool)> {
    let mut v: Vec<(String, i64, bool)> = app.db.get("invites").unwrap_or_default();
    v.retain(|x| x.1 > now());
    v
}
/// None: no such code. Otherwise whether it is for looking only.
fn invite(app: &App, code: &str) -> Option<bool> {
    let h = sha(&norm(code));
    invites(app).into_iter().find(|x| ct_eq(&x.0, &h)).map(|x| x.2)
}
fn burn_invite(app: &App, code: &str) -> Result<()> {
    let h = sha(&norm(code));
    let mut v = invites(app);
    v.retain(|x| x.0 != h);
    app.db.set("invites", &v)
}
pub fn user_count(app: &App) -> i64 {
    app.db.0.lock().query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0)
}

pub async fn enrol_start(app: &App, code: &str, name: &str, pass: String) -> Result<Enrol> {
    if invite(app, code).is_none() {
        bail!("That setup code is not valid.");
    }
    let name = name.trim();
    if name.is_empty() || name.len() > 40 {
        bail!("Enter a name of up to 40 characters.");
    }
    if pass.chars().count() < 10 {
        bail!("Use a password of at least 10 characters.");
    }
    if app.db.0.lock().query_row("SELECT 1 FROM users WHERE name=?1", [name], |_| Ok(())).optional()?.is_some() {
        bail!("That name is taken.");
    }
    let mut b = [0u8; 20];
    rand::rng().fill_bytes(&mut b);
    let secret = b32(&b);
    let mut u = url::Url::parse("otpauth://totp/")?;
    u.set_path(&format!("Print Bay:{name}"));
    u.query_pairs_mut().append_pair("secret", &secret).append_pair("issuer", "Print Bay");
    let qr = qrcode::QrCode::new(u.as_str().replace('+', "%20"))?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(220, 220)
        .dark_color(qrcode::render::svg::Color("#103466"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    let pass = app.auth.hash(pass).await?;
    let mut p = app.auth.pending.lock();
    p.retain(|_, x| x.until > Instant::now());
    p.insert(sha(&norm(code)), Pending {
        name: name.to_owned(), pass, totp: secret.clone(), until: Instant::now() + Duration::from_secs(1800),
    });
    Ok(Enrol { secret, qr })
}

pub fn enrol_finish(app: &App, code: &str, totp: &str) -> Result<(i64, Vec<String>)> {
    let Some(view) = invite(app, code) else { bail!("That setup code is not valid.") };
    let key = sha(&norm(code));
    let (name, pass, secret, step) = {
        let p = app.auth.pending.lock();
        let x = p.get(&key).filter(|x| x.until > Instant::now()).ok_or_else(|| anyhow!("Start again: setup timed out."))?;
        let step = totp_ok(&x.totp, totp, 0)
            .ok_or_else(|| anyhow!("That code did not match. Check the phone's clock and try the next code."))?;
        (x.name.clone(), x.pass.clone(), x.totp.clone(), step)
    };
    let codes: Vec<String> = (0..8).map(|_| human_code()).collect();
    let hashed: Vec<String> = codes.iter().map(|c| sha(&norm(c))).collect();
    let role = if view { "view" } else { "full" };
    let id = {
        let c = app.db.0.lock();
        c.execute(
            "INSERT INTO users(name,pass,totp,totp_step,uuid,recovery,api_key,created,role) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![name, pass, secret, step, Uuid::new_v4().to_string(), serde_json::to_string(&hashed)?, random_token(24), now(), role],
        )?;
        c.last_insert_rowid()
    };
    app.auth.pending.lock().remove(&key);
    burn_invite(app, code)?;
    Ok((id, codes))
}

const DUMMY: &str = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$uW6bVTX9fV8cGQvyzq1kMvVd6TSQHbFGkhSgvwZ7E5s";

pub async fn login(app: &App, ip: &str, name: &str, pass: String, code: &str) -> Result<i64> {
    // Counted per address only. A count per name would let a stranger lock the owner out by failing on purpose.
    app.auth.attempt(ip, 6)?;
    let row = app.db.0.lock().query_row(
        "SELECT id,pass,totp,totp_step,recovery FROM users WHERE name=?1", [name],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?)),
    ).optional()?;
    let (hash, found) = row.as_ref().map(|r| (r.1.clone(), true)).unwrap_or((DUMMY.into(), false));
    let pass_ok = app.auth.verify(pass, hash).await && found;
    let ok = pass_ok && row.as_ref().is_some_and(|(id, _, secret, last, rec)| {
        if let Some(step) = totp_ok(secret, code, *last) {
            return app.db.0.lock()
                .execute("UPDATE users SET totp_step=?1 WHERE id=?2 AND totp_step<?1", params![step, id])
                .is_ok_and(|n| n == 1);
        }
        let mut list: Vec<String> = serde_json::from_str(rec).unwrap_or_default();
        let h = sha(&norm(code));
        let before = list.len();
        list.retain(|x| !ct_eq(x, &h));
        before != list.len()
            && app.db.0.lock()
                .execute("UPDATE users SET recovery=?1 WHERE id=?2 AND recovery=?3",
                    params![serde_json::to_string(&list).unwrap_or_default(), id, rec])
                .is_ok_and(|n| n == 1)
    });
    if !ok {
        app.db.audit(name, ip, "", "login failed", false);
        bail!("Name, password or code is wrong.");
    }
    app.auth.passed(ip);
    Ok(row.map(|r| r.0).unwrap_or_default())
}

// ---- passkeys ----
fn keys_of(app: &App, user: i64) -> Vec<(i64, Passkey)> {
    let c = app.db.0.lock();
    let Ok(mut q) = c.prepare("SELECT id,data FROM passkeys WHERE user_id=?1") else { return vec![] };
    q.query_map([user], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map(|it| it.flatten().filter_map(|(i, d)| serde_json::from_str(&d).ok().map(|k| (i, k))).collect())
        .unwrap_or_default()
}
fn wa(app: &App) -> Result<&Webauthn> {
    app.auth.webauthn.as_ref().ok_or_else(|| anyhow!("Passkeys need PB_PUBLIC_URL to be set."))
}
pub fn passkey_add_start(app: &App, u: &User) -> Result<CreationChallengeResponse> {
    let uuid: String = app.db.0.lock().query_row("SELECT uuid FROM users WHERE id=?1", [u.id], |r| r.get(0))?;
    let have = keys_of(app, u.id).iter().map(|k| k.1.cred_id().clone()).collect();
    let (c, st) = wa(app)?.start_passkey_registration(Uuid::parse_str(&uuid)?, &u.name, &u.name, Some(have))?;
    app.auth.reg.lock().insert(u.id, (st, Instant::now()));
    Ok(c)
}
pub fn passkey_add_finish(app: &App, u: &User, label: &str, r: &RegisterPublicKeyCredential) -> Result<()> {
    let (st, at) = app.auth.reg.lock().remove(&u.id).ok_or_else(|| anyhow!("Start again."))?;
    if at.elapsed() > Duration::from_secs(300) {
        bail!("Timed out. Start again.");
    }
    let k = wa(app)?.finish_passkey_registration(r, &st)?;
    let label: String = label.trim().chars().take(40).collect();
    app.db.0.lock().execute(
        "INSERT INTO passkeys(user_id,label,data,created) VALUES(?1,?2,?3,?4)",
        params![u.id, if label.is_empty() { "Passkey".into() } else { label }, serde_json::to_string(&k)?, now()],
    )?;
    Ok(())
}
/// Answers the same way for every name, so strangers cannot find out which ones exist.
pub fn passkey_login_start(app: &App, ip: &str, name: &str) -> Result<(String, serde_json::Value)> {
    app.auth.gate(ip)?;
    app.auth.attempt(&format!("passkey:{ip}"), 40)?;
    let id: Option<i64> =
        app.db.0.lock().query_row("SELECT id FROM users WHERE name=?1", [name], |r| r.get(0)).optional()?;
    let keys: Vec<Passkey> = id.map(|i| keys_of(app, i).into_iter().map(|k| k.1).collect()).unwrap_or_default();
    let t = random_token(16);
    if keys.is_empty() {
        let w = wa(app)?;
        let salt: String = match app.db.get("decoy") { Some(s) => s, None => { let s = random_token(32); app.db.set("decoy", &s)?; s } };
        let host = w.get_allowed_origins().first().and_then(|u| u.host_str()).unwrap_or("").to_owned();
        let made = URL_SAFE_NO_PAD.encode(&Sha256::digest(format!("{salt}{}", name.to_lowercase()))[..]);
        return Ok((t, serde_json::json!({"publicKey": {"challenge": random_token(32), "timeout": 300000, "rpId": host, "allowCredentials": [{"type": "public-key", "id": made}], "userVerification": "required"}})));
    }
    let (c, st) = wa(app)?.start_passkey_authentication(&keys)?;
    let mut l = app.auth.login.lock();
    l.retain(|_, x| x.2.elapsed() < Duration::from_secs(300));
    if l.len() > 500 {
        if let Some(k) = l.iter().min_by_key(|x| x.1.2).map(|x| x.0.clone()) { l.remove(&k); }
    }
    l.insert(t.clone(), (id.unwrap_or_default(), st, Instant::now()));
    Ok((t, serde_json::to_value(c)?))
}
pub fn passkey_login_finish(app: &App, ip: &str, token: &str, r: &PublicKeyCredential) -> Result<i64> {
    app.auth.attempt(ip, 6)?;
    let no = || anyhow!("That passkey was not accepted. Try again, or use your password and code.");
    let (user, st, at) = app.auth.login.lock().remove(token).ok_or_else(no)?;
    if at.elapsed() > Duration::from_secs(300) { return Err(no()) }
    let res = wa(app)?.finish_passkey_authentication(r, &st).map_err(|_| no())?;
    for (id, mut k) in keys_of(app, user) {
        if k.update_credential(&res) == Some(true) {
            app.db.0.lock().execute("UPDATE passkeys SET data=?1 WHERE id=?2", params![serde_json::to_string(&k)?, id])?;
        }
    }
    app.auth.passed(ip);
    Ok(user)
}

// ---- sessions ----
pub fn open_session(app: &App, user: i64, ip: &str, agent: &str) -> Result<String> {
    let t = random_token(32);
    let c = app.db.0.lock();
    c.execute("DELETE FROM sessions WHERE seen < ?1", [now() - SESSION_DAYS * 86400])?;
    c.execute(
        "INSERT INTO sessions(hash,user_id,created,seen,ip,agent) VALUES(?1,?2,?3,?3,?4,?5)",
        params![sha(&t), user, now(), ip, agent.chars().take(200).collect::<String>()],
    )?;
    Ok(t)
}
pub fn cookie(app: &App, headers: &HeaderMap, peer: IpAddr, value: &str, days: i64) -> String {
    let https = (app.env.trusted_proxies.contains(&peer)
        && headers.get("x-forwarded-proto").is_some_and(|v| v == "https"))
        || app.env.public_url.as_ref().is_some_and(|u| {
            // Browsers put the port in Host whenever it is not the usual one.
            let host = u.host_str().map(|h| u.port().map(|p| format!("{h}:{p}")).unwrap_or(h.into()));
            u.scheme() == "https" && headers.get(header::HOST).and_then(|h| h.to_str().ok()) == host.as_deref()
        });
    format!("pb={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}{}", days * 86400, if https { "; Secure" } else { "" })
}
pub fn session_cookie(app: &App, h: &HeaderMap, peer: IpAddr, value: &str) -> String {
    cookie(app, h, peer, value, SESSION_DAYS)
}

pub fn client_ip(app: &App, h: &HeaderMap, peer: IpAddr) -> String {
    if app.env.trusted_proxies.contains(&peer) {
        // The last entry was written by our own proxy; earlier ones can be forged.
        if let Some(ip) = h.get("x-forwarded-for").and_then(|v| v.to_str().ok())
            .and_then(|s| s.rsplit(',').next()).and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return ip.to_string();
        }
    }
    peer.to_canonical().to_string()
}

#[derive(Clone, Debug, Serialize)]
pub struct User {
    pub id: i64,
    pub name: String,
    /// "full" or "view".
    pub role: String,
    #[serde(skip)]
    pub ip: String,
    #[serde(skip)]
    pub session: String,
}
pub fn session_user(app: &App, headers: &HeaderMap, ip: &str) -> Option<User> {
    let t = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(';')).find_map(|p| p.trim().strip_prefix("pb="))?;
    let hash = sha(t);
    let c = app.db.0.lock();
    let (id, name, seen, role): (i64, String, i64, String) = c.query_row(
        "SELECT u.id,u.name,s.seen,u.role FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.hash=?1 AND s.seen>?2",
        params![hash, now() - SESSION_DAYS * 86400],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    ).ok()?;
    if now() - seen > 600 {
        let _ = c.execute("UPDATE sessions SET seen=?1, ip=?2 WHERE hash=?3", params![now(), ip, hash]);
    }
    Some(User { id, name, role, ip: ip.to_owned(), session: hash })
}
pub fn session_alive(app: &App, u: &User) -> bool {
    app.db.0.lock().query_row("SELECT 1 FROM sessions WHERE hash=?1", [&u.session], |_| Ok(())).is_ok()
}

/// Same-origin check for anything that changes state or opens a socket.
pub fn same_origin(h: &HeaderMap) -> bool {
    let Some(o) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return false };
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    o.split_once("://").is_some_and(|(_, x)| x.eq_ignore_ascii_case(host))
}

impl FromRequestParts<Arc<App>> for User {
    type Rejection = (StatusCode, &'static str);
    async fn from_request_parts(p: &mut Parts, app: &Arc<App>) -> Result<Self, Self::Rejection> {
        // Set only by our own code, for an agent that has already shown its key (mcp.rs).
        if let Some(u) = p.extensions.get::<User>() { return Ok(u.clone()) }
        let peer = p.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip()).unwrap_or(IpAddr::from([0, 0, 0, 0]));
        let ip = client_ip(app, &p.headers, peer);
        let u = session_user(app, &p.headers, &ip).ok_or((StatusCode::UNAUTHORIZED, "Sign in first."))?;
        if !p.method.is_safe() && !same_origin(&p.headers) {
            return Err((StatusCode::FORBIDDEN, "Request came from another site."));
        }
        if u.role != "full" && !view_may(p.method.is_safe(), p.uri.path()) {
            return Err((StatusCode::FORBIDDEN, "Your account can look, but not change anything."));
        }
        Ok(u)
    }
}

/// What a view-only account may use: look at printers, and look after its own sign-in.
fn view_may(read: bool, path: &str) -> bool {
    let own = ["/api/logout", "/api/account", "/api/push"].iter().any(|a| path == *a || path.starts_with(&format!("{a}/"))) && path != "/api/account/key";
    let private = ["/api/users", "/api/audit", "/api/alerts", "/api/bambu", "/api/helper", "/api/agents", "/api/folder"].iter().any(|a| path.starts_with(a)) || path.contains("/config") || path.contains("/backups") || path.ends_with("/file");
    own || read && !private
}
pub fn set_role(app: &App, id: i64, role: &str) -> Result<()> {
    if !matches!(role, "full" | "view") { bail!("Unknown kind of access.") }
    if app.db.0.lock().execute("UPDATE users SET role=?1 WHERE id=?2", params![role, id])? == 0 { bail!("That person no longer has an account.") }
    Ok(())
}
/// Upload key used by OrcaSlicer.
pub fn api_key_user(app: &App, h: &HeaderMap, ip: &str) -> Option<User> {
    let k = h.get("x-api-key")?.to_str().ok()?;
    let c = app.db.0.lock();
    c.query_row("SELECT id,name FROM users WHERE api_key=?1 AND role='full'", [k], |r| {
        Ok(User { id: r.get(0)?, name: r.get(1)?, role: "full".into(), ip: ip.to_owned(), session: String::new() })
    }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn totp_vectors() {
        // RFC 6238 test secret "12345678901234567890"
        let s = b32(b"12345678901234567890");
        assert_eq!(s, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(totp_at(&s, 59 / 30), "287082");
        assert_eq!(totp_at(&s, 1111111109 / 30), "081804");
        assert_eq!(totp_at(&s, 20000000000 / 30), "353130");
    }
    #[test]
    fn totp_single_use() {
        let s = b32(b"12345678901234567890");
        let t = now() / 30;
        assert_eq!(totp_ok(&s, &totp_at(&s, t), 0), Some(t));
        assert_eq!(totp_ok(&s, &totp_at(&s, t), t), None);
    }
    #[test]
    fn view_only() {
        assert!(view_may(true, "/api/files") && view_may(true, "/ws/cam/x") && view_may(false, "/api/account/password") && view_may(false, "/api/logout"));
        for p in ["/api/printers/x/cmd", "/api/printers/x/print", "/api/queue", "/api/files", "/api/account/key", "/api/users/invite", "/api/spools", "/api/printers/x/precheck"] { assert!(!view_may(false, p), "{p}") }
        for p in ["/api/users", "/api/audit", "/api/alerts", "/api/printers/x/config", "/api/printers/x/backups/1", "/api/printers/x/file", "/api/folder", "/api/folder/thumb"] { assert!(!view_may(true, p), "{p}") }
    }
    #[test]
    fn codes() {
        let c = human_code();
        assert_eq!(c.len(), 11);
        assert_eq!(norm(&c.to_lowercase()).len(), 10);
        assert!(ct_eq("a", "a") && !ct_eq("a", "b") && !ct_eq("a", "aa"));
    }
}

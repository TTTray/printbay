// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notifications straight to phones and browsers (Web Push: RFC 8291, 8188 and 8292).
use crate::{app::App, model::now};
use anyhow::{Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hmac::{Hmac, Mac};
use openssl::{bn::{BigNum, BigNumContext}, derive::Deriver, ec::{EcGroup, EcKey, EcPoint, PointConversionForm}, ecdsa::EcdsaSig, nid::Nid, pkey::{PKey, Private}, symm::{Cipher, encrypt_aead}};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct Sub { pub endpoint: String, pub keys: Keys }
#[derive(Deserialize)]
pub struct Keys { pub p256dh: String, pub auth: String }

fn group() -> Result<EcGroup> { Ok(EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?) }
fn public(k: &EcKey<Private>) -> Result<Vec<u8>> { Ok(k.public_key().to_bytes(&*group()?, PointConversionForm::UNCOMPRESSED, &mut *BigNumContext::new()?)?) }
fn private(d: &[u8]) -> Result<EcKey<Private>> {
    let (g, n) = (group()?, BigNum::from_slice(d)?);
    let mut q = EcPoint::new(&g)?;
    q.mul_generator2(&g, &n, &mut *BigNumContext::new()?)?;
    Ok(EcKey::from_private_components(&g, &n, &q)?)
}
fn mac(k: &[u8], parts: &[&[u8]]) -> Vec<u8> { let mut m = Hmac::<Sha256>::new_from_slice(k).expect("key"); parts.iter().for_each(|p| m.update(p)); m.finalize().into_bytes().to_vec() }

/// Encrypt so only that browser can read it. The push company cannot.
fn seal(text: &[u8], ua: &[u8], auth: &[u8], me: &EcKey<Private>, salt: &[u8; 16]) -> Result<Vec<u8>> {
    let g = group()?;
    let them = PKey::from_ec_key(EcKey::from_public_key(&g, &*EcPoint::from_bytes(&g, ua, &mut *BigNumContext::new()?)?)?)?;
    let mine = PKey::from_ec_key(me.clone())?;
    let mut d = Deriver::new(&mine)?;
    d.set_peer(&them)?;
    let secret = d.derive_to_vec()?;
    let pubk = public(me)?;
    let ikm = mac(&mac(auth, &[&secret]), &[b"WebPush: info\0", ua, &pubk, &[1]]);
    let prk = mac(salt, &[&ikm]);
    let cek = &mac(&prk, &[b"Content-Encoding: aes128gcm\0", &[1]])[..16];
    let nonce = &mac(&prk, &[b"Content-Encoding: nonce\0", &[1]])[..12];
    let mut tag = [0u8; 16];
    let body = encrypt_aead(Cipher::aes_128_gcm(), cek, Some(nonce), &[], &[text, &[2]].concat(), &mut tag)?;
    Ok([&salt[..], &4096u32.to_be_bytes(), &[pubk.len() as u8], &pubk, &body, &tag].concat())
}
fn key(app: &App) -> Result<EcKey<Private>> {
    if let Some(s) = app.db.get::<String>("push_key") { return private(&B64.decode(s)?) }
    let k = EcKey::generate(&*group()?)?;
    app.db.set("push_key", &B64.encode(k.private_key().to_vec_padded(32)?))?;
    Ok(k)
}
/// Phones only allow this on a secure address.
pub fn on(app: &App) -> bool { app.env.public_url.as_ref().is_some_and(|u| u.scheme() == "https" || u.host_str() == Some("localhost")) }
pub fn public_key(app: &App) -> Result<String> { Ok(B64.encode(public(&key(app)?)?)) }
fn known(host: &str) -> bool {
    ["fcm.googleapis.com", "push.apple.com", "push.services.mozilla.com", "notify.windows.com"].iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) || std::env::var("PB_PUSH_TEST_HOST").is_ok_and(|h| h == host)
}
pub fn subscribe(app: &App, user: i64, s: &Sub, label: &str) -> Result<()> {
    let u = url::Url::parse(&s.endpoint)?;
    // The address comes from the browser: only ever call the known push services.
    if !known(u.host_str().unwrap_or("")) || (u.scheme() != "https" && std::env::var("PB_PUSH_TEST_HOST").is_err()) { bail!("This browser's notification service is not supported.") }
    if B64.decode(s.keys.p256dh.trim_end_matches('='))?.len() != 65 || B64.decode(s.keys.auth.trim_end_matches('='))?.len() != 16 { bail!("The browser sent an unusable key.") }
    app.db.0.lock().execute("INSERT INTO push(user_id,endpoint,p256dh,auth,label,created) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(endpoint) DO UPDATE SET user_id=excluded.user_id, p256dh=excluded.p256dh, auth=excluded.auth",
        params![user, s.endpoint, s.keys.p256dh.trim_end_matches('='), s.keys.auth.trim_end_matches('='), label.chars().take(60).collect::<String>(), now()])?;
    Ok(())
}
fn token(app: &App, aud: &str) -> Result<String> {
    let k = key(app)?;
    let sub = app.env.public_url.as_ref().map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    let head = B64.encode(r#"{"typ":"JWT","alg":"ES256"}"#) + "." + &B64.encode(json!({"aud":aud,"exp":now()+12*3600,"sub":sub}).to_string());
    let s = EcdsaSig::sign(&Sha256::digest(head.as_bytes()), &k)?;
    Ok(format!("vapid t={head}.{}, k={}", B64.encode([s.r().to_vec_padded(32)?, s.s().to_vec_padded(32)?].concat()), B64.encode(public(&k)?)))
}
pub async fn send(app: &Arc<App>, user: Option<i64>, full_only: bool, text: &str, to: &str) -> usize {
    if !on(app) { return 0 }
    let subs: Vec<(i64, String, String, String)> = {
        let c = app.db.0.lock();
        let Ok(mut q) = c.prepare("SELECT id,endpoint,p256dh,auth FROM push WHERE (?1 IS NULL OR user_id=?1) AND (?2=0 OR user_id IN (SELECT id FROM users WHERE role='full'))") else { return 0 };
        q.query_map(params![user, full_only], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|x| x.flatten().collect()).unwrap_or_default()
    };
    let mut ok = 0;
    for (id, end, p, a) in subs {
        let r: Result<u16> = async {
            let mut salt = [0u8; 16];
            rand::RngCore::fill_bytes(&mut rand::rng(), &mut salt);
            let body = seal(json!({"text":text,"to":to}).to_string().as_bytes(), &B64.decode(p)?, &B64.decode(a)?, &EcKey::generate(&*group()?)?, &salt)?;
            let u = url::Url::parse(&end)?;
            let r = app.http.post(end).header("authorization", token(app, &u.origin().ascii_serialization())?).header("content-encoding", "aes128gcm").header("ttl", "86400").header("urgency", "high")
                .timeout(std::time::Duration::from_secs(15)).body(body).send().await?;
            Ok(r.status().as_u16())
        }.await;
        match r {
            Ok(200..=299) => ok += 1,
            Ok(404 | 410) => { let _ = app.db.0.lock().execute("DELETE FROM push WHERE id=?1", [id]); } // the person turned it off
            Ok(c) => tracing::warn!("push refused: {c}"),
            Err(e) => tracing::warn!("push: {}", e.root_cause().to_string().chars().take(120).collect::<String>()),
        }
    }
    ok
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rfc8291_example() {
        let d = |s: &str| B64.decode(s).unwrap();
        let me = private(&d("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let out = seal(b"When I grow up, I want to be a watermelon", &d("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"), &d("BTBZMqHH6r4Tts7J_aSIgg"), &me, &d("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap()).unwrap();
        assert_eq!(B64.encode(out), "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN");
    }
    #[test]
    fn only_real_push_services() { assert!(known("web.push.apple.com") && known("fcm.googleapis.com") && !known("evil-push.apple.com.example") && !known("192.168.1.1")); }
}

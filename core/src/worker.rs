// SPDX-License-Identifier: AGPL-3.0-or-later
//! Client for the optional helper container: Bambu plugin, slicing, failure detection.
use crate::{config::Env, model::StartOpts};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

#[derive(Clone)]
pub struct Worker { url: Option<String>, key: String }

impl Worker {
    pub fn new(e: &Env) -> Self { Self { url: e.worker_url.clone(), key: e.worker_key.clone() } }
    pub fn on(&self) -> bool { self.url.is_some() }
    pub fn req(&self, http: &reqwest::Client, m: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder> {
        let u = self.url.as_ref().ok_or_else(|| anyhow!("The helper is not set up."))?;
        Ok(http.request(m, format!("{u}{path}")).header("x-worker-key", &self.key))
    }
    /// Send, and turn the helper's error text into ours.
    pub async fn go(&self, r: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        let r = r.send().await.map_err(|e| if e.is_timeout() { anyhow!("The helper took too long.") } else { anyhow!("The helper is not running.") })?;
        if r.status().is_success() { return Ok(r); }
        let t = r.text().await.unwrap_or_default();
        bail!("{}", if t.is_empty() || t.len() > 600 { "The helper failed.".to_owned() } else { t })
    }
    pub async fn json(&self, http: &reqwest::Client, m: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut r = self.req(http, m, path)?.timeout(Duration::from_secs(60));
        if let Some(b) = body { r = r.json(b) }
        let t = self.go(r).await?.text().await?;
        Ok(if t.is_empty() { Value::Null } else { serde_json::from_str(&t)? })
    }
    pub async fn bambu_cmd(&self, http: &reqwest::Client, dev: &str, v: &Value, renew: bool) -> Result<()> {
        self.json(http, reqwest::Method::POST, "/bambu/cmd", Some(&json!({"dev":dev,"payload":v,"renew":renew}))).await.map(|_| ())
    }
    pub async fn bambu_events(&self, dev: &str) -> Result<mpsc::Receiver<Value>> {
        let u = self.url.as_ref().ok_or_else(|| anyhow!("The helper is not set up."))?.replacen("http", "ws", 1);
        let mut r = format!("{u}/bambu/events/{dev}").into_client_request()?;
        r.headers_mut().insert("x-worker-key", self.key.parse()?);
        let (mut ws, _) = match tokio::time::timeout(Duration::from_secs(60), tokio_tungstenite::connect_async(r)).await.context("The helper took too long")? {
            Ok(x) => x,
            Err(tokio_tungstenite::tungstenite::Error::Http(r)) => bail!("{}", r.body().as_ref().and_then(|b| String::from_utf8(b.clone()).ok()).filter(|b| !b.is_empty()).unwrap_or_else(|| "The helper refused".into())),
            Err(_) => bail!("The helper is not running"),
        };
        let (tx, rx) = mpsc::channel(64);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    m = ws.next() => match m {
                        Some(Ok(Message::Text(t))) => if let Ok(v) = serde_json::from_str(t.as_str()) { if tx.send(v).await.is_err() { break } },
                        Some(Ok(_)) => {}
                        _ => break,
                    }
                }
            }
            let _ = ws.close(None).await;
        });
        Ok(rx)
    }
    /// Live video through the Bambu account, as the helper's records.
    pub async fn bambu_cam(&self, http: &reqwest::Client, dev: &str) -> Result<reqwest::Response> {
        self.go(self.req(http, reqwest::Method::GET, &format!("/bambu/cam/{dev}"))?).await
    }
    pub async fn bambu_print(&self, http: &reqwest::Client, dev: &str, path: &Path, name: &str, plate: u32, o: &StartOpts) -> Result<()> {
        let f = tokio::fs::File::open(path).await?;
        let len = f.metadata().await?.len();
        let part = reqwest::multipart::Part::stream_with_length(reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(f)), len).file_name(name.to_owned());
        let form = reqwest::multipart::Form::new().text("meta", json!({"dev":dev,"name":name,"plate":plate,"opts":o}).to_string()).part("file", part);
        self.go(self.req(http, reqwest::Method::POST, "/bambu/print")?.timeout(Duration::from_secs(900)).multipart(form)).await?;
        Ok(())
    }
    /// 0..1, how much a picture looks like a failed print.
    pub async fn detect(&self, http: &reqwest::Client, jpeg: Vec<u8>) -> Result<f64> {
        let r = self.req(http, reqwest::Method::POST, "/detect")?.timeout(Duration::from_secs(30)).body(jpeg);
        let v: Value = self.go(r).await?.json().await?;
        v["risk"].as_f64().ok_or_else(|| anyhow!("No answer from detection"))
    }
}

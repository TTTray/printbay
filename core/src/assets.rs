// SPDX-License-Identifier: AGPL-3.0-or-later
//! The web page, built into the program and already compressed.
use axum::{body::Body, http::{HeaderMap, StatusCode, Uri, header}, response::Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "../web/dist"]
struct Dist;

const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'";

pub async fn serve(uri: Uri, h: HeaderMap) -> Response {
    let p = uri.path().trim_start_matches('/');
    let (name, page) = if p.is_empty() || (Dist::get(p).is_none() && !p.contains('.')) { ("index.html", true) } else { (p, p == "index.html") };
    let enc = h.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or("");
    let (f, e) = [("br", ".br"), ("gzip", ".gz")].iter().filter(|(n, _)| enc.contains(n))
        .find_map(|(n, x)| Dist::get(&format!("{name}{x}")).map(|f| (Some(f), Some(*n)))).unwrap_or_else(|| (Dist::get(name), None));
    let Some(f) = f else { return Response::builder().status(StatusCode::NOT_FOUND).body(Body::from("Not found")).unwrap() };
    let mut r = Response::builder()
        .header(header::CONTENT_TYPE, mime_guess::from_path(name).first_or_octet_stream().as_ref())
        .header(header::CACHE_CONTROL, if name.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" })
        .header(header::VARY, "accept-encoding");
    if let Some(e) = e { r = r.header(header::CONTENT_ENCODING, e) }
    if page { r = r.header(header::CONTENT_SECURITY_POLICY, CSP) }
    r.body(Body::from(f.data)).unwrap()
}

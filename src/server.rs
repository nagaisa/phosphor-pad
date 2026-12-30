//! HTTP API, WebSocket and static files.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path as AxPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post, put};
use axum::{Json, Router};
use hmac::{Hmac, KeyInit, Mac};
use parking_lot::Mutex;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::engine::{Client, Out};
use crate::App;

const COOKIE: &str = "phosphor_token";

// ───────────────────────── errors ─────────────────────────

pub struct ApiError(StatusCode, String);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(StatusCode::BAD_REQUEST, format!("{:#}", e.into()))
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}
fn err(status: StatusCode, msg: &str) -> ApiError {
    ApiError(status, msg.into())
}
type ApiResult = Result<Response, ApiError>;
fn ok(v: Value) -> ApiResult {
    Ok(Json(v).into_response())
}

// ───────────────────────── auth ─────────────────────────

#[derive(Default)]
pub struct Auth {
    attempts: Mutex<HashMap<String, (u32, Instant)>>,
}

fn is_local(addr: &SocketAddr) -> bool {
    match addr.ip() {
        std::net::IpAddr::V4(ip) => ip.is_loopback(),
        std::net::IpAddr::V6(ip) => ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v| v.is_loopback()),
    }
}

fn token(app: &App) -> Option<String> {
    let a = app.store.auth();
    let pin = a["pin"].as_str().filter(|p| !p.is_empty())?;
    let mut mac = Hmac::<Sha256>::new_from_slice(a["secret"].as_str().unwrap_or("").as_bytes()).ok()?;
    mac.update(format!("pin:{pin}").as_bytes());
    Some(hex::encode(mac.finalize().into_bytes()))
}

fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';')).filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
}

fn authed(app: &App, headers: &HeaderMap, addr: &SocketAddr) -> bool {
    let Some(t) = token(app) else { return true };
    if app.store.auth()["trust_local"].as_bool() == Some(true) && is_local(addr) {
        return true;
    }
    let given = cookie(headers, COOKIE).or_else(|| headers.get("x-phosphor-token").and_then(|v| v.to_str().ok()).map(String::from)).unwrap_or_default();
    ct_eq(&given, &t)
}

fn set_cookie(app: &App, resp: &mut Response) {
    if let Some(t) = token(app) {
        let c = format!("{COOKIE}={t}; Max-Age=31536000; Path=/; HttpOnly; SameSite=Lax");
        resp.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&c).unwrap());
    }
}

async fn guard(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let public = ["/api/status", "/api/login", "/api/logout"].contains(&path.as_str());
    let needs = ["/api/", "/ws", "/uploads/", "/iconpacks/", "/p/"].iter().any(|p| path.starts_with(p)) && !public;
    if needs && !authed(&app, req.headers(), &addr) {
        return err(StatusCode::UNAUTHORIZED, "PIN required").into_response();
    }
    let mut resp = next.run(req).await;
    if path.starts_with("/api/") && !resp.headers().contains_key(header::CACHE_CONTROL) {
        resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    resp
}

// ───────────────────────── helpers ─────────────────────────

pub fn lan_addresses() -> Vec<String> {
    let mut out = vec![];
    if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0")
        && s.connect("10.255.255.255:1").is_ok()
            && let Ok(a) = s.local_addr() {
                out.push(a.ip().to_string()); // no packets are sent
            }
    out
}

/// Fingerprint of the web app's files. A deck opened before they changed (a tab or home-screen app
/// left open across an update) sees a different value on reconnect and reloads itself.
pub fn web_build(dir: &std::path::Path) -> String {
    let mut files = vec![];
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { walk(&p, out) } else { out.push(p) }
        }
    }
    walk(dir, &mut files);
    files.sort();
    let mut h = Sha1::new();
    for f in files {
        if let Ok(m) = f.metadata() {
            let mt = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            h.update(format!("{}:{mt}:{}", f.strip_prefix(dir).unwrap_or(&f).display(), m.len()).as_bytes());
        }
    }
    hex::encode(h.finalize())[..12].to_string()
}

fn bootstrap(app: &Arc<App>, addr: &SocketAddr) -> Value {
    let a = app.store.auth();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "deck": app.store.deck(),
        "actions": app.plugins.catalog(app),
        "plugins": app.plugins.listing(app),
        "themepacks": app.packs.listing(app),
        "welcome": app.store.data.lock().get("welcome").cloned(),
        "states": Value::Object(app.engine.states.lock().clone()),
        "server": {
            "addresses": lan_addresses().iter().map(|ip| format!("http://{ip}:{}", app.port)).collect::<Vec<_>>(),
            "secure": app.tls.lock().port.map(|p| lan_addresses().iter().map(|ip| format!("https://{ip}:{p}")).collect::<Vec<_>>()),
            "port": app.port, "platform": std::env::consts::OS,
            "hostname": gethostname::gethostname().to_string_lossy(), "isLocal": is_local(addr),
        },
        "security": {"pinSet": a["pin"].as_str().is_some_and(|p| !p.is_empty()), "trustLocal": a["trust_local"].as_bool() == Some(true)},
    })
}

// ───────────────────────── routes ─────────────────────────

static STARTED: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

pub fn router(app: Arc<App>) -> Router {
    STARTED.get_or_init(Instant::now);
    Router::new()
        .route("/api/status", get(status))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/https", get(https_status).put(https_set))
        .route("/api/https/new-certificate", post(https_new_certificate))
        .route("/phosphor-ca.crt", get(ca_cert))
        .route("/api/security", put(security))
        .route("/api/security/pin", get(show_pin))
        .route("/api/bootstrap", get(get_bootstrap))
        .route("/api/deck", put(put_deck))
        .route("/api/welcome", post(welcome))
        .route("/api/qr", get(qr))
        .route("/api/upload", post(upload))
        .route("/uploads/{name}", get(get_upload))
        .route("/api/sounds", get(sounds_list))
        .route("/api/sounds/delete", post(sounds_delete))
        .route("/api/iconpacks", get(iconpacks_list).post(iconpacks_import).layer(axum::extract::DefaultBodyLimit::max(400 * 1024 * 1024)))
        .route("/api/iconpacks/{id}", get(iconpack_get).put(iconpack_rename).delete(iconpack_delete))
        .route("/api/iconpacks/{id}/icons", post(iconpack_add))
        .route("/iconpacks/{id}/{file}", get(iconpack_file))
        .route("/api/suggest", get(suggest))
        .route("/api/layouts", get(layouts_list).post(layouts_save).layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/api/layouts/{id}", get(layouts_get).delete(layouts_delete))
        .route("/api/profiles", get(profiles_list).post(profiles_save).layer(axum::extract::DefaultBodyLimit::max(crate::profiles::MAX_BYTES + 64 * 1024)))
        .route("/api/profiles/{id}", get(profiles_get).delete(profiles_delete))
        .route("/api/export", get(export))
        .route("/api/import", post(import))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/install", post(install))
        .route("/api/plugins/rescan", post(rescan))
        .route("/api/plugins/check-updates", post(check_updates))
        .route("/api/plugins/{pid}/settings", put(plugin_settings))
        .route("/api/plugins/{pid}/{op}", post(plugin_op))
        .route("/api/plugins/{pid}", axum::routing::delete(uninstall))
        .route("/api/themepacks", get(packs_list))
        .route("/api/themepacks/install", post(packs_install))
        .route("/api/themepacks/rescan", post(packs_rescan))
        .route("/api/themepacks/{id}/{op}", post(pack_op))
        .route("/api/themepacks/{id}", axum::routing::delete(pack_uninstall))
        .route("/themepacks/{pack}/{*file}", get(pack_file))
        .route("/p/{pid}/{*tail}", any(plugin_route))
        .route("/pub/{pid}/{*tail}", any(public_plugin_route))
        .route("/api/alerts", get(alerts_list))
        .route("/api/alerts/dismiss", post(alerts_dismiss))
        .route("/api/alerts/press", post(alerts_press))
        .route("/api/alerts/recent", get(alerts_recent))
        .route("/api/alerts/preview", post(alerts_preview))
        .route("/api/autostart", get(autostart_get).put(autostart_set))
        .route("/api/restart", post(restart))
        .route("/api/debug/log", get(debug_log))
        .route("/api/debug", put(debug_settings))
        .route("/api/debug/client", post(client_problem))
        .route("/ws", get(ws_upgrade))
        .fallback(get(static_file))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .layer(axum::extract::DefaultBodyLimit::max(60 * 1024 * 1024))
        .with_state(app)
}

async fn status(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, headers: HeaderMap) -> ApiResult {
    ok(json!({"authed": authed(&app, &headers, &addr), "version": env!("CARGO_PKG_VERSION"), "port": app.port}))
}

async fn login(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Json(body): Json<Value>) -> ApiResult {
    let ip = addr.ip().to_string();
    {
        let mut att = app.auth.attempts.lock();
        let e = att.entry(ip.clone()).or_insert((0, Instant::now()));
        if e.1.elapsed() > Duration::from_secs(300) {
            *e = (0, Instant::now());
        }
        if e.0 >= 10 {
            return Err(err(StatusCode::UNAUTHORIZED, "Too many attempts. Wait a few minutes."));
        }
    }
    let pin = match &body["pin"] {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    let real = app.store.auth()["pin"].as_str().unwrap_or("").to_string();
    if real.is_empty() || ct_eq(&pin, &real) {
        app.auth.attempts.lock().remove(&ip);
        let mut resp = Json(json!({"ok": true})).into_response();
        set_cookie(&app, &mut resp);
        return Ok(resp);
    }
    if let Some(e) = app.auth.attempts.lock().get_mut(&ip) {
        e.0 += 1;
    }
    Err(err(StatusCode::UNAUTHORIZED, "Wrong PIN"))
}

async fn logout() -> ApiResult {
    let mut resp = Json(json!({"ok": true})).into_response();
    resp.headers_mut().append(header::SET_COOKIE, HeaderValue::from_static("phosphor_token=; Max-Age=0; Path=/"));
    Ok(resp)
}

/// Settings → Connect → secure address: what's saved, and what's running now.
fn https_info(app: &Arc<App>) -> Value {
    let (on, port) = app.store.https();
    let st = app.tls.lock().clone();
    json!({"on": on, "port": port, "running": st.port, "error": st.error, "fingerprint": st.fingerprint,
           "urls": st.port.map(|p| lan_addresses().iter().map(|ip| format!("https://{ip}:{p}")).collect::<Vec<_>>()),
           "restart": st.port.is_some() != on || (on && st.port != Some(port)) || NEW_CA.load(std::sync::atomic::Ordering::Relaxed),
           "newCertificate": NEW_CA.load(std::sync::atomic::Ordering::Relaxed),
           "oldCertificate": crate::tls::ca_is_old(&app.data_dir)})
}

/// A new certificate has been asked for: it's made when Phosphor next starts.
static NEW_CA: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Settings → Connect → Make a new certificate: the old one is set aside, a new one is made on restart.
async fn https_new_certificate(State(app): State<Arc<App>>, Json(_): Json<Value>) -> ApiResult {
    let data = app.data_dir.clone();
    tokio::task::spawn_blocking(move || crate::tls::replace_ca(&data)).await
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()))?
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("Couldn't set the old certificate aside: {e:#}")))?;
    NEW_CA.store(true, std::sync::atomic::Ordering::Relaxed);
    tracing::info!("https: the certificate was set aside; a new one is made on restart");
    ok(https_info(&app))
}

async fn https_status(State(app): State<Arc<App>>) -> ApiResult {
    ok(https_info(&app))
}

async fn https_set(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    let (on, port) = app.store.https();
    let on = body["on"].as_bool().unwrap_or(on);
    let port = match body["port"].as_u64() {
        Some(p) if (1024..=65535).contains(&p) && p != app.port as u64 => p as u16,
        Some(_) => return Err(err(StatusCode::BAD_REQUEST, &format!("Pick a port from 1024 to 65535, other than {}", app.port))),
        None => port,
    };
    app.store.set_https(on, port);
    ok(https_info(&app))
}

/// The certificate a device installs to trust the secure address. Public: it's no secret,
/// and a device installs it before it can sign in.
async fn ca_cert(State(app): State<Arc<App>>) -> Response {
    if !app.store.https().0 {
        return StatusCode::NOT_FOUND.into_response();
    }
    let data = app.data_dir.clone();
    match tokio::task::spawn_blocking(move || crate::tls::ca(&data).map(|(pem, _)| pem)).await {
        Ok(Ok(pem)) => ([(header::CONTENT_TYPE, "application/x-x509-ca-cert"), (header::CONTENT_DISPOSITION, "attachment; filename=\"phosphor-ca.crt\"")], pem).into_response(),
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn security(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    if body.get("pin").is_some() {
        let pin = match &body["pin"] {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        if !pin.is_empty() && !(pin.chars().all(|c| c.is_ascii_digit()) && (4..=12).contains(&pin.len())) {
            return Err(err(StatusCode::BAD_REQUEST, "PIN must be 4–12 digits"));
        }
        let mut d = app.store.data.lock();
        d["auth"]["pin"] = if pin.is_empty() { Value::Null } else { json!(pin) };
        d["auth"]["secret"] = json!(hex::encode(rand::random::<[u8; 32]>())); // signs every other device out
    }
    if let Some(t) = body.get("trustLocal") {
        app.store.data.lock()["auth"]["trust_local"] = json!(t.as_bool().unwrap_or(false));
    }
    app.store.save_now();
    let a = app.store.auth();
    let mut resp = Json(json!({"ok": true, "security": {"pinSet": a["pin"].as_str().is_some_and(|p| !p.is_empty()), "trustLocal": a["trust_local"]}})).into_response();
    set_cookie(&app, &mut resp);
    app.engine.broadcast(&json!({"t": "security-changed"}));
    Ok(resp)
}

async fn show_pin(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>) -> ApiResult {
    if !is_local(&addr) {
        return Err(err(StatusCode::FORBIDDEN, "The PIN can only be shown on the host computer"));
    }
    ok(json!({"pin": app.store.auth()["pin"]}))
}

async fn get_bootstrap(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>) -> ApiResult {
    ok(bootstrap(&app, &addr))
}

/// How far the first-start guide is: "started" on some device (so others don't open it too), or "done".
async fn welcome(State(app): State<Arc<App>>, Json(b): Json<Value>) -> ApiResult {
    {
        let mut d = app.store.data.lock();
        match b["state"].as_str() {
            Some("started") => d["welcome"] = json!("started"),
            Some("done") => {
                d.as_object_mut().map(|o| o.remove("welcome"));
            }
            _ => return Err(err(StatusCode::BAD_REQUEST, "state should be started or done")),
        }
    }
    app.store.save();
    ok(json!({"ok": true}))
}

/// One of this computer's addresses (`n`, as listed in "server") as a QR code, to open the deck on a phone.
async fn qr(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>) -> Result<Response, Response> {
    let n = q.get("n").and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
    let ip = lan_addresses().into_iter().nth(n).ok_or_else(|| err(StatusCode::NOT_FOUND, "No such address").into_response())?;
    let code = qrcode::QrCode::new(format!("http://{ip}:{}", app.port)).map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()).into_response())?;
    let svg = code.render::<qrcode::render::svg::Color>().min_dimensions(200, 200).build();
    Ok(([(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "no-store")], svg).into_response())
}

async fn alerts_list() -> ApiResult {
    ok(json!({"alerts": crate::alerts::list()}))
}
async fn alerts_dismiss(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    crate::alerts::dismiss(&app, body["id"].as_str());
    ok(json!({"ok": true}))
}

/// "Preview on every screen": shows a made-up alert on every deck for ten seconds. Its buttons do
/// nothing but close it.
async fn alerts_preview(State(app): State<Arc<App>>, Json(b): Json<Value>) -> ApiResult {
    let s = |k: &str, max: usize| -> String { b[k].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(max).collect() };
    let nonce: String = s("nonce", 40).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if nonce.is_empty() { return Err(err(StatusCode::BAD_REQUEST, "nonce missing")); }
    // The original id rides along after the nonce: the decks read the alert's kind
    // (Live now, Twitch, the profile picture...) from it.
    let orig: String = s("id", 80).chars().filter(|c| c.is_ascii_alphanumeric() || ":_-.".contains(*c)).collect();
    let id = if orig.is_empty() { format!("preview:{nonce}") } else { format!("preview:{nonce}:{orig}") };
    let style = crate::alerts::style(b["style"].as_str()).unwrap_or("full");
    let level = if b["level"] == "warn" { "warn" } else { "done" };
    let (title, detail, value, image, sound) = (s("title", 120), s("detail", 240), s("value", 24), s("image", 600), s("sound", 200));
    let buttons: Vec<crate::alerts::Button> = b["buttons"].as_array().into_iter().flatten().take(3)
        .filter_map(|x| x["label"].as_str().or(x.as_str()).map(|l| crate::alerts::Button::new(&l.chars().take(24).collect::<String>(), "", Value::Null))).collect();
    let volume = b["volume"].as_f64().unwrap_or(80.0).clamp(0.0, 100.0) as u8;
    crate::alerts::raise(&app, "", crate::alerts::Alert { id: &id, title: &title, detail: &detail, value: &value, level, style, image: &image, sound: &sound, volume,
        repeat: b["repeat"].as_bool().unwrap_or(false), buttons });
    let app2 = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        crate::alerts::clear(&app2, &id);
    });
    ok(json!({"ok": true}))
}

/// A button on an alert: runs its action, then dismisses the alert.
async fn alerts_press(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    let id = body["id"].as_str().unwrap_or("");
    let b = crate::alerts::button(id, body["button"].as_u64().unwrap_or(0) as usize)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "That alert has gone"))?;
    crate::alerts::dismiss(&app, Some(id));
    if b.action.is_empty() {
        return ok(json!({"ok": true})); // a preview's button: only closes it
    }
    app.engine.run_step(&app, crate::engine::Run { action: &b.action, settings: b.settings, key: Value::Null, client: None, value: None }).await?;
    ok(json!({"ok": true}))
}

/// The alerts raised lately, newest first (and they count as seen now).
async fn alerts_recent(State(app): State<Arc<App>>) -> ApiResult {
    crate::alerts::mark_seen(&app);
    ok(json!({"alerts": crate::alerts::history()}))
}

async fn restart(Json(_): Json<Value>) -> ApiResult {
    crate::console::restart()?;
    ok(json!({"ok": true}))
}

async fn autostart_get() -> ApiResult {
    ok(crate::autostart::status())
}
async fn autostart_set(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    crate::autostart::set(&app, body["enabled"] == json!(true)).await?;
    ok(crate::autostart::status())
}

async fn put_deck(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    let incoming = &body["deck"];
    // Refuse anything that isn't a deck rather than normalising it into an empty one.
    if !incoming["pages"].as_object().is_some_and(|p| !p.is_empty()) {
        return Err(err(StatusCode::BAD_REQUEST, "Expected {\"deck\": {..., \"pages\": {...}}}"));
    }
    let deck = app.store.set_deck(incoming);
    app.deck_changed(body["clientId"].as_str());
    ok(json!({"ok": true, "deck": deck}))
}

/// The uploaded sounds: {sounds: [{url, name, used}]}, for everything that can play one.
async fn sounds_list(State(app): State<Arc<App>>) -> ApiResult {
    ok(json!({"sounds": crate::sounds::list(&app)}))
}

async fn sounds_delete(State(app): State<Arc<App>>, Json(b): Json<Value>) -> ApiResult {
    if !crate::sounds::delete(&app.data_dir, b["url"].as_str().unwrap_or(""))? {
        return Err(err(StatusCode::NOT_FOUND, "That sound is gone already"));
    }
    crate::sounds::share(&app);
    ok(json!({"ok": true}))
}

/// A file as the body; ?name= is what it was called (kept for sounds).
async fn upload(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let ext = match ct.split(';').next().unwrap_or("").trim() {
        "image/png" => "png", "image/jpeg" => "jpg", "image/gif" => "gif", "image/webp" => "webp", "image/svg+xml" => "svg",
        "audio/mpeg" | "audio/mp3" => "mp3", "audio/ogg" | "audio/opus" | "audio/vorbis" => "ogg", "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => "wav",
        "audio/flac" | "audio/x-flac" => "flac", "audio/mp4" | "audio/x-m4a" | "audio/m4a" | "audio/aac" => "m4a", "audio/webm" => "webm",
        // fonts: browsers rarely know their type (often empty or octet-stream), so look at the file itself
        _ => match body.get(..4) {
            Some([0, 1, 0, 0]) | Some(b"true") => "ttf",
            Some(b"OTTO") => "otf",
            Some(b"wOFF") => "woff",
            Some(b"wOF2") => "woff2",
            _ => return Err(err(StatusCode::BAD_REQUEST, "Only images (PNG, JPEG, GIF, WebP, SVG), sounds (MP3, OGG, WAV, FLAC, M4A, WebM) and fonts (TTF, OTF, WOFF, WOFF2) are supported")),
        },
    };
    if body.len() > 10 * 1024 * 1024 {
        return Err(err(StatusCode::BAD_REQUEST, "File is larger than 10 MB"));
    }
    let name = format!("{}.{ext}", &hex::encode(Sha1::digest(&body))[..16]);
    let dir = app.data_dir.join("uploads");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(&name), &body)?;
    if ct.starts_with("audio/") {
        crate::sounds::remember(&app.data_dir, &name, q.get("name").map(String::as_str).unwrap_or(""));
        crate::sounds::share(&app);
    }
    ok(json!({"url": format!("/uploads/{name}")}))
}

// ───────────────────────── icon packs ─────────────────────────

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, ApiError> {
    Ok(tokio::task::spawn_blocking(f).await.map_err(|e| anyhow::anyhow!("{e}"))??)
}

async fn iconpacks_list(State(app): State<Arc<App>>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(json!({"packs": blocking(move || Ok(crate::iconpacks::list(&dir))).await?}))
}

/// A zip / .streamDeckIconPack as the body (?name=its file name), or JSON: {"url"} to download
/// one, or {"name"} for a new empty pack to add images to.
async fn iconpacks_import(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let dir = app.data_dir.clone();
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let (data, name) = if ct.starts_with("application/json") {
        let v: Value = serde_json::from_slice(&body)?;
        let url = v["url"].as_str().unwrap_or("").trim().to_string();
        if url.is_empty() {
            let name = v["name"].as_str().unwrap_or("").to_string();
            return ok(json!({"pack": blocking(move || crate::iconpacks::create(&dir, &name)).await?}));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(err(StatusCode::BAD_REQUEST, "Enter an http(s) link to an icon pack or zip"));
        }
        let res = app.http.get(&url).timeout(Duration::from_secs(300)).send().await?;
        if !res.status().is_success() {
            return Err(err(StatusCode::BAD_REQUEST, &format!("Download failed: HTTP {}", res.status().as_u16())));
        }
        if res.content_length().unwrap_or(0) > 400 << 20 {
            return Err(err(StatusCode::BAD_REQUEST, "That file is larger than 400 MB"));
        }
        let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
        (res.bytes().await?.to_vec(), name)
    } else {
        (body.to_vec(), q.get("name").cloned().unwrap_or_default())
    };
    let pack = blocking(move || crate::iconpacks::import_zip(&dir, data, &name)).await?;
    tracing::info!("imported icon pack {} ({} icons)", pack["name"], pack["count"]);
    ok(json!({"pack": pack}))
}

async fn iconpack_get(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(blocking(move || crate::iconpacks::get(&dir, &id)).await?)
}

async fn iconpack_rename(State(app): State<Arc<App>>, AxPath(id): AxPath<String>, Json(body): Json<Value>) -> ApiResult {
    let dir = app.data_dir.clone();
    let name = body["name"].as_str().unwrap_or("").to_string();
    blocking(move || crate::iconpacks::rename(&dir, &id, &name)).await?;
    ok(json!({"ok": true}))
}

async fn iconpack_delete(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    blocking(move || crate::iconpacks::delete(&dir, &id)).await?;
    ok(json!({"ok": true}))
}

/// One image as the body, ?name=its file name.
async fn iconpack_add(State(app): State<Arc<App>>, AxPath(id): AxPath<String>, Query(q): Query<HashMap<String, String>>, body: Bytes) -> ApiResult {
    let dir = app.data_dir.clone();
    let name = q.get("name").cloned().unwrap_or_default();
    ok(json!({"icon": blocking(move || crate::iconpacks::add_image(&dir, &id, &name, &body)).await?}))
}

async fn iconpack_file(State(app): State<Arc<App>>, AxPath((id, file)): AxPath<(String, String)>) -> Response {
    let Some(f) = crate::iconpacks::file(&app.data_dir, &id, &file) else { return StatusCode::NOT_FOUND.into_response() };
    let Ok(data) = tokio::fs::read(&f).await else { return StatusCode::NOT_FOUND.into_response() };
    let mime = mime_guess::from_path(&f).first_or_octet_stream();
    (
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox".into()),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable".into()), // named by content
        ],
        data,
    )
        .into_response()
}

async fn get_upload(State(app): State<Arc<App>>, AxPath(name): AxPath<String>) -> Response {
    let f = app.data_dir.join("uploads").join(&name);
    if name.contains('/') || name.contains("..") || !f.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(data) = std::fs::read(&f) else { return StatusCode::NOT_FOUND.into_response() };
    let mime = mime_guess::from_path(&f).first_or_octet_stream();
    (
        [
            (header::CONTENT_TYPE, mime.to_string()),
            (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox".into()),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable".into()),
        ],
        data,
    )
        .into_response()
}

async fn suggest(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let action = app.plugins.actions.read().get(q.get("action").map(String::as_str).unwrap_or("")).cloned();
    let Some(a) = action.filter(|a| a.suggest) else { return ok(json!({"options": []})) };
    let settings: Value = q.get("settings").and_then(|s| serde_json::from_str(s).ok()).unwrap_or(json!({}));
    let opts: Vec<Value> = a.process.suggest(&a.id, q.get("field").map_or("", String::as_str), &settings).await.into_iter()
        .map(|o| if o.is_object() { o } else { let s = o.as_str().map(String::from).unwrap_or(o.to_string()); json!({"value": s, "label": s}) })
        .collect();
    ok(json!({"options": opts}))
}

// ── saved layouts (Settings → Tabs) ──
async fn layouts_list(State(app): State<Arc<App>>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(json!({"layouts": blocking(move || Ok(crate::layouts::list(&dir))).await?}))
}
/// {bundle}: save it to the library. {bundle, check: true}: only tidy it (opening a file) and send it back.
async fn layouts_save(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    if body["check"] == true {
        return match crate::layouts::clean(&body["bundle"]) {
            Ok(b) => ok(json!({"bundle": b})),
            Err(e) => Err(err(StatusCode::BAD_REQUEST, &e.to_string())),
        };
    }
    let dir = app.data_dir.clone();
    match blocking(move || crate::layouts::save(&dir, &body["bundle"])).await {
        Ok(id) => ok(json!({"id": id})),
        Err(e) => Err(err(StatusCode::BAD_REQUEST, &e.1)),
    }
}
async fn layouts_get(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(json!({"bundle": blocking(move || crate::layouts::get(&dir, &id)).await?}))
}
async fn layouts_delete(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    blocking(move || crate::layouts::delete(&dir, &id)).await?;
    ok(json!({"ok": true}))
}

// ── saved profiler reports (the profiler panel, Settings → Device → Debugging) ──
async fn profiles_list(State(app): State<Arc<App>>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(json!({"profiles": blocking(move || Ok(crate::profiles::list(&dir))).await?, "folder": app.data_dir.join("profiles")}))
}
/// {profile}: save a new one. {id, profile}: save a recording again as it grows.
async fn profiles_save(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    let dir = app.data_dir.clone();
    match blocking(move || crate::profiles::save(&dir, body["id"].as_str(), &body["profile"])).await {
        Ok(id) => ok(json!({"id": id})),
        Err(e) => Err(err(StatusCode::BAD_REQUEST, &e.1)),
    }
}
async fn profiles_get(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    ok(json!({"profile": blocking(move || crate::profiles::get(&dir, &id)).await?}))
}
async fn profiles_delete(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    let dir = app.data_dir.clone();
    blocking(move || crate::profiles::delete(&dir, &id)).await?;
    ok(json!({"ok": true}))
}

async fn export(State(app): State<Arc<App>>) -> Response {
    let body = serde_json::to_string_pretty(&json!({"phosphorExport": 1, "deck": app.store.deck()})).unwrap();
    let name = format!("attachment; filename=\"phosphor-{}.json\"", chrono::Local::now().format("%Y-%m-%d"));
    ([(header::CONTENT_TYPE, "application/json".to_string()), (header::CONTENT_DISPOSITION, name)], body).into_response()
}

async fn import(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    // Accepts Phosphor and Tessera exports (same deck format), or a bare deck.
    let deck = if body["deck"].is_object() { &body["deck"] } else { &body };
    if !deck["pages"].is_object() {
        return Err(err(StatusCode::BAD_REQUEST, "That file has no deck in it"));
    }
    let mut deck = deck.clone();
    if body.get("tesseraExport").is_some() {
        // Tessera's looks used different settings; keep Phosphor's theme, bring the keys and layouts.
        deck["theme"] = app.store.deck()["theme"].clone();
        deck["looks"] = json!([]);
        deck["activeLook"] = Value::Null;
    }
    app.store.set_deck(&deck);
    app.deck_changed(None);
    ok(json!({"ok": true}))
}

async fn list_plugins(State(app): State<Arc<App>>) -> ApiResult {
    ok(json!({"plugins": app.plugins.listing(&app), "actions": app.plugins.catalog(&app)}))
}

async fn install(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let zip = sent_zip(&app, &headers, &body).await?;
    ok(json!({"ok": true, "result": app.plugins.install_zip(&app, zip).await?}))
}

/// The .zip in a request: the body itself, or {"url": "https://…"} to fetch it from.
async fn sent_zip(app: &App, headers: &HeaderMap, body: &[u8]) -> Result<Vec<u8>, ApiError> {
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if !ct.starts_with("application/json") {
        return Ok(body.to_vec());
    }
    let v: Value = serde_json::from_slice(body)?;
    let url = v["url"].as_str().unwrap_or("").trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(err(StatusCode::BAD_REQUEST, "Enter an http(s) link to a .zip"));
    }
    Ok(crate::plugin::download(app, url).await?)
}

// ───────────────────────── theme packs ─────────────────────────

async fn packs_list(State(app): State<Arc<App>>) -> ApiResult {
    ok(json!({"themepacks": app.packs.listing(&app)}))
}

async fn packs_install(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> ApiResult {
    let zip = sent_zip(&app, &headers, &body).await?;
    let app2 = app.clone();
    ok(json!({"ok": true, "result": blocking(move || app2.packs.install_zip(&app2, zip)).await?}))
}

async fn packs_rescan(State(app): State<Arc<App>>) -> ApiResult {
    app.packs.discover();
    app.packs_changed();
    ok(json!({"ok": true}))
}

async fn pack_op(State(app): State<Arc<App>>, AxPath((id, op)): AxPath<(String, String)>) -> ApiResult {
    if op != "enable" && op != "disable" {
        return Err(err(StatusCode::NOT_FOUND, "Unknown operation"));
    }
    app.packs.set_enabled(&app, &id, op == "enable")?;
    ok(json!({"ok": true}))
}

async fn pack_uninstall(State(app): State<Arc<App>>, AxPath(id): AxPath<String>) -> ApiResult {
    app.packs.uninstall(&app, &id)?;
    ok(json!({"ok": true}))
}

/// A theme pack's style sheet, script or pictures. No PIN, like the rest of the web app's files.
async fn pack_file(State(app): State<Arc<App>>, headers: HeaderMap, AxPath((pack, file)): AxPath<(String, String)>) -> Response {
    match app.packs.file(&pack, &file) {
        Some((f, current)) => send_file(&headers, f, current, None).await,
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn rescan(State(app): State<Arc<App>>) -> ApiResult {
    app.plugins.rescan(&app).await;
    ok(json!({"ok": true}))
}

async fn check_updates(State(app): State<Arc<App>>) -> ApiResult {
    ok(json!({"results": app.plugins.check_updates(&app).await}))
}

async fn plugin_op(State(app): State<Arc<App>>, AxPath((pid, op)): AxPath<(String, String)>) -> ApiResult {
    match op.as_str() {
        "enable" | "disable" => app.plugins.set_enabled(&app, &pid, op == "enable").await?,
        "reload" => app.plugins.reload(&app, &pid).await?,
        "update" => {
            app.plugins.update(&app, &pid).await?;
        }
        _ => return Err(err(StatusCode::NOT_FOUND, "Unknown operation")),
    }
    ok(json!({"ok": true}))
}

async fn plugin_settings(State(app): State<Arc<App>>, AxPath(pid): AxPath<String>, Json(body): Json<Value>) -> ApiResult {
    app.plugins.set_settings(&app, &pid, &body["settings"]).await?;
    ok(json!({"ok": true}))
}

async fn uninstall(State(app): State<Arc<App>>, AxPath(pid): AxPath<String>) -> ApiResult {
    app.plugins.uninstall(&app, &pid).await?;
    ok(json!({"ok": true}))
}

async fn plugin_route(State(app): State<Arc<App>>, method: Method, AxPath((pid, tail)): AxPath<(String, String)>, Query(q): Query<HashMap<String, String>>) -> Response {
    if method != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    plugin_answer(&app, &pid, &tail, &q, None, false).await
}

/// No PIN here ("publicRoutes"): the plugin checks its own token.
async fn public_plugin_route(State(app): State<Arc<App>>, method: Method, AxPath((pid, tail)): AxPath<(String, String)>, Query(q): Query<HashMap<String, String>>, body: Bytes) -> Response {
    if method != Method::GET && method != Method::POST {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    plugin_answer(&app, &pid, &tail, &q, Some(&body), true).await
}

async fn plugin_answer(app: &App, pid: &str, path: &str, q: &HashMap<String, String>, body: Option<&[u8]>, public: bool) -> Response {
    let Some(p) = app.plugins.running(pid) else { return StatusCode::NOT_FOUND.into_response() };
    let Some(Ok(r)) = p.route(path, q, body, public).await else { return StatusCode::NOT_FOUND.into_response() };
    let mut resp = Response::new(Body::from(r.body));
    *resp.status_mut() = StatusCode::from_u16(r.status).unwrap_or(StatusCode::OK);
    if let Ok(v) = HeaderValue::from_str(&r.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    let cache = if public { Some("no-store".to_string()) } else { r.cache };
    if let Some(c) = cache.and_then(|c| HeaderValue::from_str(&c).ok()) {
        resp.headers_mut().insert(header::CACHE_CONTROL, c);
    }
    resp
}

// ───────────────────────── realtime ─────────────────────────

async fn ws_upgrade(State(app): State<Arc<App>>, ConnectInfo(addr): ConnectInfo<SocketAddr>, ws: WebSocketUpgrade) -> Response {
    ws.max_message_size(1 << 20).on_upgrade(move |socket| ws_session(app, socket, addr))
}

async fn ws_session(app: Arc<App>, socket: WebSocket, addr: SocketAddr) {
    use futures_util::{SinkExt, StreamExt};
    let client = Client::new(addr.ip().to_string());
    app.engine.add_client(client.clone());
    tracing::info!("deck connected from {} ({} open)", client.address, app.engine.client_count());
    client.send(&json!({"t": "hello", "clientId": client.id, "now": chrono::Utc::now().timestamp_millis(), "build": web_build(&app.web_dir), "run": app.run_id}));
    client.send(&json!({"t": "themepacks", "themepacks": app.packs.listing(&app)})); // they may have changed while it was away
    let (mut tx, mut rx) = socket.split();
    let c2 = client.clone();
    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        ping.tick().await;
        loop {
            tokio::select! {
                m = c2.next() => {
                    let msg = match m { Out::Text(t) => Message::Text(t.into()), Out::Binary(b) => Message::Binary(b.into()) };
                    if tx.send(msg).await.is_err() { break }
                }
                _ = ping.tick() => if tx.send(Message::Ping(Bytes::new())).await.is_err() { break },
            }
        }
    });
    let mut last = Instant::now();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(60), rx.next()).await;
        let Ok(Some(Ok(msg))) = msg else { break }; // closed, errored, or silent for a minute
        last = Instant::now();
        let Message::Text(text) = msg else { continue };
        let Ok(m) = serde_json::from_str::<Value>(&text) else { continue };
        let id = match &m["id"] {
            Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        match m["t"].as_str() {
            Some("press") => app.engine.press(&app, client.clone(), id, m["kind"].as_str().unwrap_or("tap")),
            Some("fader") => app.engine.fader(&app, client.clone(), id, &m["value"]),
            // latency probe: echo the device's timestamp, plus server stats for the debug overlay
            Some("ping") => {
                let mut pong = json!({"t": "pong", "c": m["c"], "now": chrono::Utc::now().timestamp_millis()});
                if m["stats"].as_bool() == Some(true) {
                    pong["stats"] = server_stats(&app, &client);
                }
                client.send(&pong);
            }
            // the keys on this device's screen: updates for the rest wait until it shows them
            Some("view") => {
                let keys = m["keys"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect());
                if let Some(v) = m["viz"].as_bool() {
                    client.shows_viz.store(v, std::sync::atomic::Ordering::Relaxed);
                }
                let resume = match &keys {
                    Some(k) => app.engine.note_view(k),
                    None => app.engine.paused_count() > 0, // the editor shows every key
                };
                let due = client.set_view(keys);
                app.engine.update_watched();
                if resume {
                    app.engine.sync_mounts(&app);
                }
                let states = app.engine.states.lock().clone();
                for id in due {
                    client.send(&json!({"t": "state", "id": id, "state": states.get(&id).cloned().unwrap_or(json!({}))}));
                }
            }
            // per-device preferences: visualizer frames per second (0 = none, e.g. the tab is hidden)
            Some("prefs") => {
                if let Some(fps) = m["vizFps"].as_f64() {
                    let iv = if fps <= 0.0 { 0 } else { (1000.0 / fps.clamp(1.0, 120.0)).round() as u32 };
                    client.viz_interval.store(iv, std::sync::atomic::Ordering::Relaxed);
                    app.engine.update_watched();
                    tracing::debug!("deck {} wants {fps} visualizer fps", client.address);
                }
                if let Some(p) = m["present"].as_bool() {
                    let was = client.present.swap(p, std::sync::atomic::Ordering::Relaxed);
                    app.engine.update_watched();
                    if p && !was && app.engine.paused_count() > 0 {
                        app.engine.sync_mounts(&app); // back from hidden: start what it shows
                    }
                }
            }
            _ => {}
        }
    }
    let _ = last;
    writer.abort();
    app.engine.remove_client(&app, &client.id);
    tracing::info!("deck from {} disconnected after {}s", client.address, client.connected.elapsed().as_secs());
}

/// CPU time used so far (ms) and resident memory (MB) of a process. Linux only.
fn usage(pid: &str) -> Option<(u64, f64)> {
    // /proc/<pid>/stat fields 14 and 15 are CPU time in clock ticks (100 per second); in statm, field 2 is
    // resident memory in pages and field 3 the part of it shared with others (program code)
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let f: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    let ticks = f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?;
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: Vec<u64> = statm.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    Some((ticks * 10, (pages.get(1)? - pages.get(2)?) as f64 * 4096.0 / 1_048_576.0))
}

/// Numbers for the debug overlay: Phosphor and its plugins, and this device's connection.
fn server_stats(app: &Arc<App>, client: &Arc<Client>) -> Value {
    use std::sync::atomic::Ordering::Relaxed;
    let own = usage("self");
    let (cpu, mem) = app.plugins.all_running().iter().filter_map(|p| usage(&p.pid()?.to_string())).chain(own).fold((0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    let (cpu_ms, rss_mb) = (own.map(|_| cpu), own.map(|_| mem));
    let plugins = app.plugins.listing(app);
    let count = |st: &str| plugins.as_array().map(|a| a.iter().filter(|p| p["status"] == st).count()).unwrap_or(0);
    let (q, s, f) = client.queued();
    let st = &client.stats;
    json!({
        "uptime": STARTED.get().map(|t| t.elapsed().as_secs()).unwrap_or(0),
        "cpuMs": cpu_ms, "rssMb": rss_mb, "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        "clients": app.engine.client_count(), "liveKeys": app.engine.mount_count(), "pausedKeys": app.engine.paused_count(),
        "framesMade": app.engine.frames_made.load(Relaxed),
        "plugins": {"active": count("active"), "error": count("error")},
        "verbose": crate::debuglog::verbose(),
        "me": {"address": client.address, "text": st.text.load(Relaxed), "binary": st.binary.load(Relaxed), "bytes": st.bytes.load(Relaxed),
               "skipped": st.skipped.load(Relaxed), "queued": q + s + f, "vizInterval": client.viz_interval.load(Relaxed),
               "connectedFor": client.connected.elapsed().as_secs()},
    })
}

/// Recent server log lines after sequence number `after`.
async fn debug_log(Query(q): Query<HashMap<String, String>>) -> ApiResult {
    let after = q.get("after").and_then(|s| s.parse().ok()).unwrap_or(0);
    let lines: Vec<Value> = crate::debuglog::since(after).into_iter().map(|(n, l)| json!([n, l])).collect();
    ok(json!({"lines": lines, "verbose": crate::debuglog::verbose()}))
}

/// A deck page reporting a problem it ran into (a script error, a picture it couldn't draw), so it
/// shows in the server log: the only way to see what goes wrong on, say, an iPad.
async fn client_problem(ConnectInfo(addr): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    static SENT: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));
    {
        // at most 30 a minute from all decks together
        let mut s = SENT.lock();
        if s.0.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) { *s = (Some(Instant::now()), 0); }
        s.1 += 1;
        if s.1 > 30 { return ok(json!({"ok": false})); }
    }
    let msg: String = body["message"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(400).collect();
    let ua: String = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("").chars().take(160).collect();
    tracing::warn!("deck at {} had a problem: {msg} [{ua}]", addr.ip());
    ok(json!({"ok": true}))
}

async fn debug_settings(State(app): State<Arc<App>>, Json(body): Json<Value>) -> ApiResult {
    if let Some(v) = body["verbose"].as_bool() {
        crate::debuglog::set_verbose(v);
        for p in app.plugins.all_running() {
            p.send(&json!({"type": "debug", "on": v}));
        }
    }
    ok(json!({"verbose": crate::debuglog::verbose()}))
}

// ───────────────────────── static web app ─────────────────────────

/// Files the browser may keep: it asks again each time (no-cache) but gets "304 Not Modified"
/// for anything unchanged. Text is sent gzipped, and the gzipped copy is kept in memory.
///
/// The start page links its scripts and styles under the version they belong to (`/v/<build>/js/…`),
/// so a new version is at new addresses: a browser that keeps its own copies too long (Safari on an
/// iPad, as a home-screen app especially) can't put an old script into a new page. Those are kept
/// for good; a request for an older version gets today's file, and is asked for again next time.
async fn static_file(State(app): State<Arc<App>>, headers: HeaderMap, uri: axum::http::Uri) -> Response {
    let rel = uri.path().trim_start_matches('/');
    let root = app.web_dir.canonicalize().unwrap_or(app.web_dir.clone());
    let (rel, versioned) = match rel.strip_prefix("v/").and_then(|r| r.split_once('/')) {
        Some((build, rest)) => (rest, build == web_build(&root)),
        None => (rel, false),
    };
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let mut f = root.join(rel);
    match f.canonicalize() {
        Ok(c) if c.starts_with(&root) && c.is_file() => f = c,
        _ => f = root.join("index.html"),
    }
    let start = (f == root.join("index.html")).then(|| StartPage { build: web_build(&root), packs: app.packs.links(&app), root });
    send_file(&headers, f, versioned, start).await
}

/// What goes into the start page: the version of the web files, and the theme packs in use.
struct StartPage {
    build: String,
    packs: Vec<(String, Option<String>, Option<String>)>,
    root: std::path::PathBuf,
}

/// Sends a file as static_file says. `versioned`: it was asked for at the address of its current version.
async fn send_file(headers: &HeaderMap, f: std::path::PathBuf, versioned: bool, start: Option<StartPage>) -> Response {
    let Ok(meta) = tokio::fs::metadata(&f).await else { return StatusCode::NOT_FOUND.into_response() };
    let index = start.is_some();
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    // the start page lists every script and theme pack, so it changes whenever any of those does
    let etag = match &start {
        Some(s) => format!("\"i-{}-{}\"", s.build, &hex::encode(Sha1::digest(format!("{:?}", s.packs)))[..12]),
        None => format!("\"{mtime:x}-{:x}\"", meta.len()),
    };
    let mime = mime_guess::from_path(&f).first_or_octet_stream();
    let gzip = compressible(&mime) && headers.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("gzip"));
    let mut out = HeaderMap::new();
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static(if versioned && !index { "public, max-age=31536000, immutable" } else { "no-cache" }));
    out.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        out.insert(header::ETAG, v);
    }
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|v| v.split(',').any(|t| t.trim() == etag)) {
        return (StatusCode::NOT_MODIFIED, out).into_response();
    }
    if let Ok(v) = HeaderValue::from_str(mime.as_ref()) {
        out.insert(header::CONTENT_TYPE, v);
    }
    let key = (f.clone(), etag.clone(), gzip);
    if let Some(b) = STATIC_CACHE.lock().get(&key).cloned() {
        if gzip {
            out.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
        return (out, Body::from(b)).into_response();
    }
    let Ok(mut data) = tokio::fs::read(&f).await else { return StatusCode::NOT_FOUND.into_response() };
    if let Some(s) = &start {
        data = with_preloads(&data, s);
    }
    if !compressible(&mime) && !index {
        return (out, data).into_response(); // images and sounds: already compressed, and not worth keeping in memory
    }
    let body = if gzip {
        out.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(8));
            let _ = z.write_all(&data);
            z.finish().unwrap_or_default()
        }).await.unwrap_or_default()
    } else {
        data
    };
    let body = Bytes::from(body);
    let mut cache = STATIC_CACHE.lock();
    cache.retain(|(p, e, _), _| p != &key.0 || e == &key.1); // drop older versions of this file
    cache.insert(key, body.clone());
    (out, Body::from(body)).into_response()
}

type StaticKey = (std::path::PathBuf, String, bool);
static STATIC_CACHE: std::sync::LazyLock<parking_lot::Mutex<HashMap<StaticKey, Bytes>>> = std::sync::LazyLock::new(Default::default);

fn compressible(mime: &mime_guess::Mime) -> bool {
    let m = mime.essence_str();
    m.starts_with("text/") || m.ends_with("javascript") || m.ends_with("json") || m.ends_with("+xml") || m == "application/manifest+json" || m.ends_with("webmanifest")
}

/// The start page with a <link rel="modulepreload"> for every script, so the browser fetches them
/// all at once instead of discovering them one import at a time.
fn with_preloads(html: &[u8], start: &StartPage) -> Vec<u8> {
    let StartPage { build, packs, root } = start;
    let html = String::from_utf8_lossy(html);
    let mut names: Vec<String> = std::fs::read_dir(root.join("js")).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.ends_with(".js") && n != "main.js").collect();
    names.sort();
    let mut links: String = names.iter().map(|n| format!("  <link rel=\"modulepreload\" href=\"/v/{build}/js/{n}\">\n")).collect();
    // theme packs: their style sheets after Phosphor's own (web/js/packs.js adds and removes them later)
    for (id, css, js) in packs {
        if let Some(css) = css {
            links.push_str(&format!("  <link rel=\"stylesheet\" href=\"{css}\" data-pack=\"{id}\">\n"));
        }
        if let Some(js) = js {
            links.push_str(&format!("  <link rel=\"modulepreload\" href=\"{js}\">\n"));
        }
    }
    // which version of the web files this page is, so it can tell when the computer has a newer one
    links.push_str(&format!("  <meta name=\"phosphor-build\" content=\"{build}\">\n"));
    // scripts and styles at this version's addresses (see static_file); their own imports follow
    let html = html.replace("=\"/js/", &format!("=\"/v/{build}/js/")).replace("=\"/css/", &format!("=\"/v/{build}/css/"));
    html.replacen("</head>", &format!("{links}</head>"), 1).into_bytes()
}

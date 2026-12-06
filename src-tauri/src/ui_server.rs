//! Loopback HTTP server for the React UI (port of Stonic/services/static-server.js).
//! The UI keeps its familiar origin `http://127.0.0.1:45678`, so root-relative assets,
//! workers, MediaPipe WASM and future same-origin API routes behave exactly as before.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::UNIX_EPOCH;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use serde_json::{json, Value};

pub const UI_PORT: u16 = 45678;

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

pub(crate) fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html",
        "js" | "mjs" => "application/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Only loopback Host/Origin for this server's port are served (DNS-rebinding guard).
fn local_request_allowed(req: &Request, port: u16) -> bool {
    let host_ok = |v: &str| {
        let v = v.trim();
        match v.rsplit_once(':') {
            Some((h, p)) => (h == "127.0.0.1" || h == "localhost") && p.parse::<u16>().ok() == Some(port),
            None => false,
        }
    };
    let mut host_seen = false;
    for h in req.headers() {
        let f = h.field.as_str().as_str().to_ascii_lowercase();
        let v = h.value.as_str();
        if f == "host" {
            host_seen = true;
            if !host_ok(v) {
                return false;
            }
        } else if f == "origin" {
            if v == "null" {
                return false;
            }
            match v.strip_prefix("http://") {
                Some(rest) if host_ok(rest) => {}
                _ => return false,
            }
        }
    }
    host_seen
}

fn respond_status(req: Request, code: u16, body: &str) {
    let _ = req.respond(Response::from_string(body.to_string()).with_status_code(StatusCode(code)));
}

// ── local API (port of Stonic/services/local-api.js) ─────────────────────────

struct WorkerResp { ok: bool, status: u16, data: Option<Value> }

fn http() -> reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| reqwest::Client::builder().timeout(std::time::Duration::from_secs(15)).build().unwrap()).clone()
}

async fn worker_request(method: &str, path: &str, token: Option<&str>, body: Option<&Value>) -> WorkerResp {
    let m = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut req = http().request(m, format!("{}{}", crate::account::api_base(), path)).header("Accept", "application/json");
    if let Some(t) = token { req = req.bearer_auth(t); }
    if let Some(b) = body { req = req.json(b); }
    match req.send().await {
        Ok(res) => {
            let status = res.status().as_u16();
            let ok = res.status().is_success();
            let text = res.text().await.unwrap_or_default();
            WorkerResp { ok, status, data: serde_json::from_str(&text).ok() }
        }
        Err(_) => WorkerResp { ok: false, status: 0, data: None },
    }
}

fn respond_json(req: Request, status: u16, value: &Value, extra: Vec<Header>) {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    let mut resp = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"));
    for h in extra { resp = resp.with_header(h); }
    let _ = req.respond(resp);
}

fn body_text(req: &mut Request, limit: usize) -> String {
    let mut buf = Vec::new();
    let _ = req.as_reader().take(limit as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_string()
}

fn is_local_api(path: &str) -> bool {
    matches!(path, "/balance" | "/v1/chat/completions" | "/v1/device-keys" | "/extra-usage"
        | "/feedback" | "/.netlify/functions/submit-feedback" | "/payment-config"
        | "/interview" | "/health" | "/terms" | "/refund" | "/changelog" | "/account"
        | "/checkout" | "/cloud" | "/pricing" | "/app" | "/download" | "/installer")
}

/// Handles one local-API request. The request is always answered (or explicitly
/// passed through by returning false) so the static handler never sees it.
fn handle_local_api(mut req: Request, path: &str) -> bool {
    use tauri::async_runtime::block_on;

    let origin = req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case("origin"))
        .map(|h| h.value.as_str().to_string()).unwrap_or_default();
    let cors = || vec![
        header("Access-Control-Allow-Origin", if origin.is_empty() { "null" } else { origin.as_str() }),
        header("Access-Control-Allow-Methods", "POST, OPTIONS"),
        header("Access-Control-Allow-Headers", "Content-Type"),
        header("Access-Control-Max-Age", "86400"),
        header("Vary", "Origin"),
    ];

    if path == "/feedback" || path == "/.netlify/functions/submit-feedback" {
        if req.method() == &Method::Options {
            let mut resp = Response::empty(StatusCode(204));
            for h in cors() { resp = resp.with_header(h); }
            let _ = req.respond(resp);
            return true;
        }
        if req.method() != &Method::Post {
            respond_json(req, 405, &json!({ "success": false, "error": "method_not_allowed" }), cors());
            return true;
        }
        let raw = body_text(&mut req, 1024 * 1024);
        let payload: Option<Value> = serde_json::from_str(&raw).ok();
        let sent = match payload.as_ref() {
            Some(p) => block_on(worker_request("POST", "/api/feedback", None, Some(p))),
            None => WorkerResp { ok: false, status: 0, data: None },
        };
        if !sent.ok {
            if let Some(p) = payload.as_ref() {
                let file = crate::util::user_data().join("feedback.jsonl");
                if crate::util::ensure_dir(&crate::util::user_data()) {
                    use std::io::Write;
                    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file) {
                        let _ = writeln!(f, "{}", json!({ "at": crate::util::now_iso(), "payload": p }));
                    }
                }
            }
        }
        respond_json(req, 200, &json!({ "success": true, "stored": true }), cors());
        return true;
    }

    let token = block_on(crate::account::ensure_fresh_session())
        .and_then(|s| s.get("access_token").and_then(|t| t.as_str()).map(String::from))
        .unwrap_or_default();

    match path {
        "/health" => {
            respond_json(req, 200, &json!({ "ok": true, "service": "fonix-local", "time": crate::util::now_iso() }), vec![]);
            true
        }
        "/interview" => {
            if req.method() == &Method::Get {
                respond_json(req, 200, &json!({ "success": true, "available": false, "campaign": null, "status": null, "done": 0 }), vec![]);
            } else {
                respond_json(req, 404, &json!({ "success": false, "error": "not_available", "code": "not_available" }), vec![]);
            }
            true
        }
        "/balance" => {
            if token.is_empty() {
                respond_json(req, 200, &json!({ "success": true, "balanceUsd": 0, "usedUsd": 0, "cloudActive": false, "plan": null, "message": "Sign in to use Fonix Cloud." }), vec![]);
                return true;
            }
            let r = block_on(worker_request("GET", "/api/me/balance", Some(&token), None));
            if r.ok {
                if let Some(data) = r.data.filter(|d| d.is_object()) {
                    let mut base = serde_json::Map::new();
                    base.insert("success".into(), json!(true));
                    base.insert("cloudActive".into(), json!(false));
                    if let Value::Object(o) = data { for (k, v) in o { base.insert(k, v); } }
                    respond_json(req, 200, &Value::Object(base), vec![]);
                    return true;
                }
            }
            let e = block_on(worker_request("GET", "/api/me/entitlement", Some(&token), None));
            let plan = e.data.as_ref().filter(|_| e.ok)
                .and_then(|d| d.get("approved")).and_then(|a| a.as_bool()).unwrap_or(false)
                .then(|| e.data.as_ref().and_then(|d| d.get("plan")).cloned().unwrap_or(Value::Null))
                .unwrap_or(Value::Null);
            respond_json(req, 200, &json!({ "success": true, "balanceUsd": 0, "usedUsd": 0, "cloudActive": false, "plan": plan, "message": "Fonix Cloud balance is unavailable right now." }), vec![]);
            true
        }
        "/v1/chat/completions" | "/v1/device-keys" | "/extra-usage" => {
            if token.is_empty() {
                respond_json(req, 401, &json!({ "error": { "message": "Sign in to use Fonix Cloud.", "code": "not_signed_in" }, "success": false }), vec![]);
                return true;
            }
            let raw = body_text(&mut req, 8 * 1024 * 1024);
            let body: Option<Value> = if raw.trim().is_empty() { None } else {
                match serde_json::from_str(&raw) { Ok(v) => Some(v), Err(_) => {
                    respond_json(req, 400, &json!({ "error": { "message": "Invalid request body.", "code": "bad_request" }, "success": false }), vec![]);
                    return true;
                } }
            };
            let method = if req.method() == &Method::Get { "GET" } else { "POST" };
            let req_ref = if method == "GET" { None } else { body.as_ref() };
            let r = block_on(worker_request(method, path, Some(&token), req_ref));
            if r.status == 404 {
                respond_json(req, 503, &json!({ "error": { "message": "Fonix Cloud is not available yet. Add your own API key in Settings.", "code": "cloud_not_configured" }, "success": false }), vec![]);
                return true;
            }
            if r.status == 0 {
                respond_json(req, 503, &json!({ "error": { "message": "Could not reach Fonix Cloud. Add your own API key in Settings to keep working.", "code": "cloud_unreachable" }, "success": false }), vec![]);
                return true;
            }
            let payload = r.data.unwrap_or(Value::Null);
            let status = if r.status == 0 { 502 } else { r.status };
            respond_json(req, status, &payload, vec![]);
            true
        }
        "/payment-config" => {
            let r = block_on(worker_request("GET", "/api/config/public", None, None));
            let mut merged = match r.data.as_ref().and_then(|d| d.get("config")).and_then(|c| c.as_object()).cloned() {
                Some(o) => o,
                None => serde_json::Map::new(),
            };
            let site = merged.get("siteUrl").and_then(|s| s.as_str()).unwrap_or("").trim().trim_end_matches('/').to_string();
            if !site.to_ascii_lowercase().starts_with("https://") {
                merged.insert("siteUrl".into(), json!(crate::account::api_base()));
            }
            let mut out = serde_json::Map::new();
            out.insert("success".into(), json!(true));
            out.insert("config".into(), Value::Object(merged.clone()));
            for (k, v) in merged { out.insert(k, v); }
            respond_json(req, 200, &Value::Object(out), vec![]);
            true
        }
        _ if ["/terms", "/refund", "/changelog", "/account", "/checkout", "/cloud", "/pricing", "/app", "/download", "/installer"].contains(&path) => {
            let target = format!("{}{}", crate::account::api_base(), req.url());
            let resp = Response::empty(StatusCode(302))
                .with_header(header("Location", &target))
                .with_header(header("Cache-Control", "no-store"));
            let _ = req.respond(resp);
            true
        }
        _ => false,
    }
}

fn serve(req: Request, dist: &Path, media: &Path) {
    let url = req.url().to_string();
    if url.len() > 2048 {
        return respond_status(req, 414, "");
    }
    let path_only = url.split('?').next().unwrap_or("/");
    let decoded = percent_encoding::percent_decode_str(path_only).decode_utf8_lossy().to_string();
    if decoded.contains('\0') {
        return respond_status(req, 400, "");
    }
    // Local API first (health, feedback, cloud routes, website redirects);
    // everything else is the renderer bundle and its media.
    if is_local_api(&decoded) {
        if handle_local_api(req, &decoded) { return; }
        return;
    }
    if req.method() != &Method::Get && req.method() != &Method::Head {
        let _ = req.respond(
            Response::empty(StatusCode(405)).with_header(header("Allow", "GET, HEAD")),
        );
        return;
    }
    let is_media = decoded.starts_with("/videos/");
    let root = if is_media { media } else { dist };
    let rel = if is_media {
        &decoded["/videos/".len()..]
    } else if decoded == "/" {
        "index.html"
    } else {
        decoded.trim_start_matches('/')
    };
    let root_canon = match root.canonicalize() {
        Ok(r) => r,
        Err(_) => return respond_status(req, 500, "Server Error"),
    };
    let mut file_path = root_canon.join(rel);
    // Directory traversal guard: the resolved path must stay inside the root.
    let mut exists = file_path.is_file();
    if exists {
        match file_path.canonicalize() {
            Ok(c) if c.starts_with(&root_canon) => file_path = c,
            _ => return respond_status(req, 403, "Forbidden"),
        }
    } else if rel.split(['/', '\\']).any(|p| p == "..") {
        return respond_status(req, 403, "Forbidden");
    }

    if !exists {
        if is_media {
            return respond_status(req, 404, "Not Found");
        }
        // SPA fallback.
        file_path = root_canon.join("index.html");
        exists = file_path.is_file();
        if !exists {
            return respond_status(req, 500, "Server Error");
        }
        let body = fs::read(&file_path).unwrap_or_default();
        let _ = req.respond(
            Response::from_data(body)
                .with_header(header("Content-Type", "text/html"))
                .with_header(header("Cache-Control", "no-cache")),
        );
        return;
    }

    let ctype = mime(&file_path);
    let meta = match fs::metadata(&file_path) {
        Ok(m) => m,
        Err(_) => return respond_status(req, 500, "Server Error"),
    };
    let size = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let etag = format!("W/\"{:x}-{:x}\"", size, mtime);
    let is_av = ctype.starts_with("video/") || ctype.starts_with("audio/");

    let mut range: Option<String> = None;
    let mut inm: Option<String> = None;
    for h in req.headers() {
        let f = h.field.as_str().as_str().to_ascii_lowercase();
        if f == "range" {
            range = Some(h.value.as_str().to_string());
        } else if f == "if-none-match" {
            inm = Some(h.value.as_str().to_string());
        }
    }
    let common = |r: Response<Box<dyn Read + Send>>| {
        r.with_header(header("X-Content-Type-Options", "nosniff"))
            .with_header(header("Referrer-Policy", "no-referrer"))
            .with_header(header("Content-Security-Policy", "frame-ancestors 'none'"))
    };

    if let (Some(r), true) = (range.as_ref(), is_av) {
        let spec = r.trim_start_matches("bytes=");
        let mut parts = spec.splitn(2, '-');
        let start = parts.next().and_then(|s| s.parse::<u64>().ok());
        let end = match parts.next() {
            Some(e) if !e.is_empty() => e.parse::<u64>().ok(),
            _ => Some(size.saturating_sub(1)),
        };
        match (start, end) {
            (Some(s), Some(e)) if s <= e && s < size && e < size => {
                let mut f = match File::open(&file_path) {
                    Ok(f) => f,
                    Err(_) => return respond_status(req, 500, "Server Error"),
                };
                let _ = f.seek(SeekFrom::Start(s));
                let len = e - s + 1;
                let body: Box<dyn Read + Send> = Box::new(f.take(len));
                let resp = Response::new(
                    StatusCode(206),
                    vec![
                        header("Content-Range", &format!("bytes {}-{}/{}", s, e, size)),
                        header("Accept-Ranges", "bytes"),
                        header("Content-Type", ctype),
                    ],
                    body,
                    Some(len as usize),
                    None,
                );
                let _ = req.respond(common(resp));
            }
            _ => {
                let _ = req.respond(
                    Response::empty(StatusCode(416))
                        .with_header(header("Content-Range", &format!("bytes */{}", size))),
                );
            }
        }
        return;
    }

    if !is_av && inm.as_deref() == Some(etag.as_str()) {
        let _ = req.respond(
            Response::empty(StatusCode(304))
                .with_header(header("ETag", &etag))
                .with_header(header("Cache-Control", "no-cache")),
        );
        return;
    }

    let f = match File::open(&file_path) {
        Ok(f) => f,
        Err(_) => return respond_status(req, 500, "Server Error"),
    };
    let body: Box<dyn Read + Send> = Box::new(f);
    let mut headers = vec![header("Content-Type", ctype)];
    if is_av {
        headers.push(header("Accept-Ranges", "bytes"));
    } else {
        headers.push(header("ETag", &etag));
        headers.push(header("Cache-Control", "no-cache"));
    }
    let resp = Response::new(StatusCode(200), headers, body, Some(size as usize), None);
    let _ = req.respond(common(resp));
}

/// Starts the server on 127.0.0.1:45678 (random free port if busy). Returns the bound port.
pub fn start(dist: PathBuf, media: PathBuf) -> Result<u16, String> {
    let server = Server::http(("127.0.0.1", UI_PORT))
        .or_else(|_| Server::http(("127.0.0.1", 0)))
        .map_err(|e| format!("UI server failed to start: {e}"))?;
    let port = server
        .server_addr()
        .to_ip()
        .map(|a| a.port())
        .ok_or("UI server has no IP address")?;
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let (dist, media) = (dist.clone(), media.clone());
            std::thread::spawn(move || {
                if !local_request_allowed(&req, port) {
                    let _ = req.respond(
                        Response::from_string("Forbidden")
                            .with_status_code(StatusCode(403))
                            .with_header(header("Cache-Control", "no-store")),
                    );
                    return;
                }
                serve(req, &dist, &media);
            });
        }
    });
    Ok(port)
}

//! Loopback HTTP server for the React UI (port of Stonic/services/static-server.js).
//! The UI keeps its familiar origin `http://127.0.0.1:45678`, so root-relative assets,
//! workers, MediaPipe WASM and future same-origin API routes behave exactly as before.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub const UI_PORT: u16 = 45678;

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap()
}

fn mime(path: &Path) -> &'static str {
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

fn serve(req: Request, dist: &Path, media: &Path) {
    if req.method() != &Method::Get && req.method() != &Method::Head {
        let _ = req.respond(
            Response::empty(StatusCode(405)).with_header(header("Allow", "GET, HEAD")),
        );
        return;
    }
    let url = req.url().to_string();
    if url.len() > 2048 {
        return respond_status(req, 414, "");
    }
    let path_only = url.split('?').next().unwrap_or("/");
    let decoded = percent_encoding::percent_decode_str(path_only).decode_utf8_lossy().to_string();
    if decoded.contains('\0') {
        return respond_status(req, 400, "");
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

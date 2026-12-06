//! Update IPC: `check-for-updates`, `install-update`, `download-update`.
//!
//! The Electron build shipped two updaters — `services/staged-updater.js` on
//! Windows and `services/macos-updater.js` on macOS (which answers only on
//! darwin, so Windows never used it). Both spoke the same renderer contract,
//! which is what is ported here:
//!
//!   update-status events: { status: "checking" }
//!                         { status: "available", version }
//!                         { status: "not-available" }            (optionally + reason)
//!                         { status: "downloading", percent, transferred, total, version }
//!                         { status: "downloaded", version }
//!                         { status: "installing", version }
//!                         { status: "error", message }
//!   check-for-updates -> { status: "update-available", version, notes, url, downloadUrl, current }
//!                     or  { status: "not-available" }
//!                     or  { status: "not-available", reason: "no-feed" }
//!   download-update   -> { success, version, path, verified } | { success: false, error }
//!   install-update    -> { success, installing, version } | { success, opened, url } | { success: false, error }
//!
//! The feed is the generic one electron-builder writes into
//! `app-update.yml` (`provider`, `url`, `channel`). Packaged builds read it
//! from the resource directory, a dev run from `../resources/app-update.yml`.
//! When the URL is missing, empty or one of the known dead placeholders
//! (`updates.invalid`), the answer is the same quiet no-update path a working
//! feed produces — `{ status: "not-available", reason: "no-feed" }` — because
//! that is exactly what the Electron build did with no usable feed: nothing
//! could be downloaded, and the UI must not sit on a spinner.
//!
//! A verified installer is the only thing that may ever be executed:
//! `download-update` writes to `%TEMP%\Fonix-updates`, hashes while writing,
//! compares the SHA-512 published in the feed and only then marks the file
//! ready. `install-update` hashes the file again immediately before
//! `util::open_path`, so a file swapped on disk in between is refused.
//!
//! No feed, no sha512, a failed verification or a dead download all answer
//! `{ success: false, error: "UPDATER_UNAVAILABLE" }` — the same shape
//! `main.js` installed when the updater could not start at all.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha512};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::util;

// ── constants ────────────────────────────────────────────────────────────────

const FEED_CONFIG_FILE: &str = "app-update.yml";
/// Where the update page lives when a feed does not name one (staged-updater's
/// `SUPABASE_RELEASES_URL`).
const DEFAULT_RELEASE_PAGE: &str = "https://github.com/VoidPanther0/Stonic-V2/releases/latest";
const FEED_TIMEOUT_SECS: u64 = 20;
const DOWNLOAD_TIMEOUT_SECS: u64 = 15 * 60;
const DOWNLOAD_DIR: &str = "Fonix-updates";
/// Nothing this app ships as an installer is bigger than this; a larger body is
/// not ours and is refused rather than written.
const MAX_INSTALLER_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const LOG_MAX_BYTES: u64 = 1024 * 1024;

// ── state ────────────────────────────────────────────────────────────────────

#[derive(Clone, Default)]
struct Release {
    version: String,
    notes: String,
    /// Absolute installer URL ('' when the feed only names a release page).
    installer_url: String,
    /// SHA-512 from the feed (base64, electron-builder's form, or hex).
    sha512: String,
    size: u64,
    release_page: String,
}

#[derive(Clone)]
struct Ready {
    version: String,
    path: PathBuf,
    sha512: String,
}

#[derive(Default)]
struct Upd {
    available: Option<Release>,
    ready: Option<Ready>,
    downloading: bool,
}

fn state() -> &'static Mutex<Upd> {
    static STATE: OnceLock<Mutex<Upd>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(Upd::default()))
}

/// A poisoned updater mutex must not take the IPC down with it.
fn lock() -> MutexGuard<'static, Upd> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct FeedConfig {
    url: String,
    channel: String,
    release_page: String,
}

// ── entry point ──────────────────────────────────────────────────────────────

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    _args: &[Value],
) -> Option<Result<Value, String>> {
    let value = match channel {
        "check-for-updates" => check(app, true).await,
        "download-update" => download_command(app).await,
        "install-update" => install(app).await,
        _ => return None,
    };
    Some(Ok(value))
}

// ── feed ─────────────────────────────────────────────────────────────────────

fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// `%RESOURCE_DIR%/app-update.yml` (packaged), then `resources/` next to the
/// exe, then `../resources/app-update.yml` (dev run).
fn feed_config_path(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join(FEED_CONFIG_FILE));
        candidates.push(dir.join("resources").join(FEED_CONFIG_FILE));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("resources").join(FEED_CONFIG_FILE));
            candidates.push(dir.join(FEED_CONFIG_FILE));
        }
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("resources")
            .join(FEED_CONFIG_FILE),
    );
    candidates.into_iter().find(|path| path.is_file())
}

fn yaml_value(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?;
    let rest = rest.strip_prefix(':')?;
    Some(rest.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string())
}

/// Reads provider/url/channel. `None` means "no usable feed", which covers a
/// missing file, a missing URL and the dead `updates.invalid` placeholder.
fn read_feed_config(app: &AppHandle) -> Option<FeedConfig> {
    let path = feed_config_path(app)?;
    let text = util::read_text(&path, 64 * 1024);
    if text.trim().is_empty() {
        return None;
    }
    let mut provider = String::new();
    let mut url = String::new();
    let mut channel = String::new();
    let mut release_page = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = yaml_value(line, "provider") {
            provider = value;
        } else if let Some(value) = yaml_value(line, "url") {
            url = value;
        } else if let Some(value) = yaml_value(line, "channel") {
            channel = value;
        } else if let Some(value) = yaml_value(line, "releasePage") {
            release_page = value;
        }
    }
    let url = url.trim().trim_end_matches('/').to_string();
    let lower = url.to_ascii_lowercase();
    // Only electron-builder's `generic` provider lays its files out as
    // `<url>/<channel>.yml`, which is the one shape this build can read.
    if !provider.is_empty() && !provider.eq_ignore_ascii_case("generic") {
        return None;
    }
    if url.is_empty()
        || lower.contains("updates.invalid")
        || !(lower.starts_with("https://")
            || lower.starts_with("http://localhost")
            || lower.starts_with("http://127.0.0.1"))
    {
        return None;
    }
    Some(FeedConfig {
        url,
        channel: if channel.is_empty() { "latest".to_string() } else { channel },
        release_page: if release_page.is_empty() { DEFAULT_RELEASE_PAGE.to_string() } else { release_page },
    })
}

/// Version comparison used by both updaters: equal is not newer, older is a
/// downgrade and is refused.
fn is_newer(remote: &str, local: &str) -> bool {
    let a: Vec<u64> = remote.split(['.', '-', '+']).map(|n| n.parse::<u64>().unwrap_or(0)).collect();
    let b: Vec<u64> = local.split(['.', '-', '+']).map(|n| n.parse::<u64>().unwrap_or(0)).collect();
    for i in 0..a.len().max(b.len()) {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if x > y {
            return true;
        }
        if x < y {
            return false;
        }
    }
    false
}

fn resolve_url(base: &str, relative: &str) -> String {
    let relative = relative.trim();
    if relative.is_empty() {
        return String::new();
    }
    let lower = relative.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return relative.to_string();
    }
    let relative = relative.trim_start_matches("./");
    let encoded = relative
        .split('/')
        .map(|segment| segment.replace(' ', "%20"))
        .collect::<Vec<_>>()
        .join("/");
    format!("{}/{}", base.trim_end_matches('/'), encoded)
}

fn is_installer_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".exe") || lower.ends_with(".msi")
}

/// Parses electron-builder's `latest.yml` / `latest.json` (and a plain JSON
/// object with the same fields). Returns `None` when there is no version.
fn parse_release(text: &str, feed: &FeedConfig) -> Option<Release> {
    if text.trim_start().starts_with('{') {
        parse_json_release(text, feed)
    } else {
        parse_yaml_release(text, feed)
    }
}

fn parse_yaml_release(text: &str, feed: &FeedConfig) -> Option<Release> {
    let mut version = String::new();
    let mut notes = String::new();
    let mut path = String::new();
    let mut top_sha = String::new();
    let mut file_url = String::new();
    let mut file_sha = String::new();
    let mut file_size = 0u64;
    let mut notes_indent: Option<usize> = None;

    for raw in text.lines() {
        let indent = raw.chars().take_while(|c| *c == ' ').count();
        let line = raw.trim();
        if line.is_empty() {
            if notes_indent.is_some() {
                notes.push('\n');
            }
            continue;
        }
        if let Some(base) = notes_indent {
            if indent > base {
                if !notes.is_empty() && !notes.ends_with('\n') {
                    notes.push('\n');
                }
                notes.push_str(line);
                continue;
            }
            notes_indent = None;
        }

        if let Some(value) = yaml_value(line, "version") {
            version = value;
        } else if let Some(value) = yaml_value(line, "releaseNotes") {
            notes = if value == "|" || value == ">" { String::new() } else { value };
            notes_indent = Some(indent);
        } else if let Some(value) = yaml_value(line, "path") {
            path = value;
        } else if let Some(value) = yaml_value(line, "sha512") {
            if indent == 0 {
                top_sha = value;
            } else {
                file_sha = value;
            }
        } else if let Some(value) = yaml_value(line, "size") {
            file_size = value.parse::<u64>().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("- url:") {
            let value = rest.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            if file_url.is_empty() || is_installer_name(&value) {
                file_url = value;
            }
        }
    }

    if version.is_empty() {
        return None;
    }
    Some(release_from_parts(feed, version, notes.trim().to_string(), file_url, path, file_sha, top_sha, file_size))
}

fn parse_json_release(text: &str, feed: &FeedConfig) -> Option<Release> {
    let value: Value = serde_json::from_str(text).ok()?;
    let version = value.get("version").and_then(|v| v.as_str())?.trim().to_string();
    if version.is_empty() {
        return None;
    }
    let notes = value.get("notes").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut file_url = value.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut file_sha = value.get("sha512").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut file_size = value.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
    let path = value.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let top_sha = file_sha.clone();

    if let Some(files) = value.get("files").and_then(|v| v.as_array()) {
        for file in files {
            let url = file.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if url.is_empty() {
                continue;
            }
            if is_installer_name(url) || file_url.is_empty() {
                file_url = url.to_string();
                file_sha = file.get("sha512").and_then(|v| v.as_str()).unwrap_or("").to_string();
                file_size = file.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                if is_installer_name(url) {
                    break;
                }
            }
        }
    }

    Some(release_from_parts(feed, version, notes, file_url, path, file_sha, top_sha, file_size))
}

#[allow(clippy::too_many_arguments)]
fn release_from_parts(
    feed: &FeedConfig,
    version: String,
    notes: String,
    file_url: String,
    path: String,
    file_sha: String,
    top_sha: String,
    file_size: u64,
) -> Release {
    let installer = if !file_url.is_empty() { file_url } else { path };
    Release {
        installer_url: resolve_url(&feed.url, &installer),
        sha512: if file_sha.is_empty() { top_sha } else { file_sha },
        size: file_size,
        notes,
        release_page: feed.release_page.clone(),
        version,
    }
}

/// Fetches `<url>/<channel>.yml`, then `<url>/<channel>.json`.
/// `Ok(None)` = the channel publishes no release document (404/403).
async fn fetch_release(feed: &FeedConfig) -> Result<Option<Release>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(FEED_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|e| e.to_string())?;

    let mut saw_missing = false;
    for extension in ["yml", "json"] {
        let url = format!("{}/{}.{}", feed.url, feed.channel, extension);
        let response = match client
            .get(&url)
            .header("Cache-Control", "no-cache")
            .header("Accept", "application/yaml, application/json, text/yaml, text/plain, */*")
            .send()
            .await
        {
            Ok(response) => response,
            Err(e) => {
                return Err(if e.is_timeout() {
                    format!("request timed out for {url}")
                } else {
                    format!("{url}: {e}")
                })
            }
        };
        let status = response.status().as_u16();
        if status == 404 || status == 403 {
            saw_missing = true;
            continue;
        }
        if !response.status().is_success() {
            return Err(format!("HTTP {status} for {url}"));
        }
        let text = response.text().await.map_err(|e| e.to_string())?;
        if text.trim().is_empty() {
            continue;
        }
        if let Some(release) = parse_release(&text, feed) {
            return Ok(Some(release));
        }
    }
    let _ = saw_missing;
    Ok(None)
}

// ── check-for-updates ────────────────────────────────────────────────────────

async fn check(app: &AppHandle, auto_download: bool) -> Value {
    log(app, "info", "Checking for updates.");
    util::emit(app, "update-status", json!({ "status": "checking" }));

    let current = current_version();
    let Some(feed) = read_feed_config(app) else {
        log(app, "warn", "No usable update feed (app-update.yml missing, empty or a placeholder); answering not-available/no-feed.");
        util::emit(
            app,
            "update-status",
            json!({ "status": "not-available", "reason": "no-feed" }),
        );
        return json!({ "status": "not-available", "reason": "no-feed" });
    };

    let release = match fetch_release(&feed).await {
        Ok(Some(release)) => release,
        Ok(None) => {
            log(app, "warn", &format!("No {} feed document at {}.", feed.channel, feed.url));
            util::emit(
                app,
                "update-status",
                json!({ "status": "not-available", "reason": "no-release" }),
            );
            return json!({ "status": "not-available", "reason": "no-release" });
        }
        Err(message) => {
            log(app, "error", &format!("Update check failed: {message}"));
            util::emit(app, "update-status", json!({ "status": "error", "message": message }));
            return json!({ "success": false, "status": "error", "error": message });
        }
    };

    if !is_newer(&release.version, &current) {
        log(
            app,
            "info",
            &format!("No newer version (feed {}, running {current}).", release.version),
        );
        util::emit(app, "update-status", json!({ "status": "not-available" }));
        return json!({ "status": "not-available" });
    }

    log(
        app,
        "info",
        &format!("Update available: {current} -> {} ({}).", release.version, feed.channel),
    );
    {
        let mut guard = lock();
        guard.available = Some(release.clone());
    }
    // The renderer banner listens for the staged-updater status names.
    util::emit(
        app,
        "update-status",
        json!({ "status": "available", "version": release.version }),
    );

    if auto_download
        && auto_update_enabled()
        && !release.installer_url.is_empty()
        && !release.sha512.is_empty()
    {
        let app_handle = app.clone();
        let auto = release.clone();
        // Same behaviour staged-updater had with autoDownload: fetch in the
        // background so the UI can keep running; the user still has to restart.
        tauri::async_runtime::spawn(async move {
            let _ = download_release(&app_handle, &auto).await;
        });
    }

    json!({
        "status": "update-available",
        "version": release.version,
        "notes": release.notes,
        "url": release.release_page,
        "downloadUrl": release.installer_url,
        "current": current,
    })
}

// ── download-update ──────────────────────────────────────────────────────────

async fn download_command(app: &AppHandle) -> Value {
    let mut available = {
        let guard = lock();
        guard.available.clone()
    };
    if available.is_none() {
        // Settings can ask for a download before any check has run. The check
        // must not also auto-download; this call is that download.
        let checked = check(app, false).await;
        if checked.get("status").and_then(|s| s.as_str()) != Some("update-available") {
            return json!({ "success": false, "error": "UPDATER_UNAVAILABLE" });
        }
        available = {
            let guard = lock();
            guard.available.clone()
        };
    }
    match available {
        Some(release) => download_release(app, &release).await,
        None => json!({ "success": false, "error": "UPDATER_UNAVAILABLE" }),
    }
}

async fn download_release(app: &AppHandle, release: &Release) -> Value {
    if release.installer_url.is_empty() || release.sha512.is_empty() {
        log(app, "warn", "The feed gives no installer URL or no sha512; refusing to download.");
        util::emit(
            app,
            "update-status",
            json!({ "status": "error", "message": "UPDATER_UNAVAILABLE" }),
        );
        return json!({ "success": false, "error": "UPDATER_UNAVAILABLE" });
    }
    {
        let mut guard = lock();
        if guard.downloading {
            return json!({ "success": false, "error": "DOWNLOAD_IN_PROGRESS" });
        }
        guard.downloading = true;
    }
    let result = run_download(app, release).await;
    {
        let mut guard = lock();
        guard.downloading = false;
    }
    result
}

async fn run_download(app: &AppHandle, release: &Release) -> Value {
    let dir = updates_dir();
    if !util::ensure_dir(&dir) {
        let message = format!("Could not create {}", dir.to_string_lossy());
        log(app, "error", &message);
        util::emit(app, "update-status", json!({ "status": "error", "message": message.clone() }));
        return json!({ "success": false, "error": message });
    }
    let path = dir.join(safe_file_name(&release.installer_url, &release.version));
    let _ = std::fs::remove_file(&path);

    log(app, "info", &format!("Downloading {} from {}.", release.version, release.installer_url));
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
    {
        Ok(client) => client,
        Err(e) => return json!({ "success": false, "error": e.to_string() }),
    };
    let mut response = match client.get(&release.installer_url).send().await {
        Ok(response) => response,
        Err(e) => {
            let message = if e.is_timeout() { "download timed out".to_string() } else { e.to_string() };
            log(app, "error", &format!("Download failed: {message}"));
            util::emit(app, "update-status", json!({ "status": "error", "message": message.clone() }));
            return json!({ "success": false, "error": message });
        }
    };
    if !response.status().is_success() {
        let message = format!("HTTP {} for the installer", response.status().as_u16());
        log(app, "error", &message);
        util::emit(app, "update-status", json!({ "status": "error", "message": message.clone() }));
        return json!({ "success": false, "error": message });
    }

    let total = response.content_length().unwrap_or(release.size);
    let mut file = match std::fs::File::create(&path) {
        Ok(file) => file,
        Err(e) => return json!({ "success": false, "error": e.to_string() }),
    };
    let mut hasher = Sha512::new();
    let mut transferred = 0u64;
    let mut last_emit = 0u128;

    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if transferred + chunk.len() as u64 > MAX_INSTALLER_BYTES {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    let message = "the installer is larger than any Fonix build".to_string();
                    log(app, "error", &message);
                    util::emit(app, "update-status", json!({ "status": "error", "message": message.clone() }));
                    return json!({ "success": false, "error": message });
                }
                if let Err(e) = file.write_all(&chunk) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return json!({ "success": false, "error": e.to_string() });
                }
                hasher.update(&chunk);
                transferred += chunk.len() as u64;
                let now = util::now_ms();
                if now.saturating_sub(last_emit) >= 500 {
                    last_emit = now;
                    let percent = if total > 0 { (transferred.saturating_mul(100) / total).min(100) } else { 0 };
                    util::emit(
                        app,
                        "update-status",
                        json!({
                            "status": "downloading",
                            "percent": percent,
                            "transferred": transferred,
                            "total": total,
                            "version": release.version,
                        }),
                    );
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&path);
                let message = if e.is_timeout() { "download timed out".to_string() } else { e.to_string() };
                log(app, "error", &format!("Download interrupted: {message}"));
                util::emit(app, "update-status", json!({ "status": "error", "message": message.clone() }));
                return json!({ "success": false, "error": message });
            }
        }
    }

    if let Err(e) = file.flush() {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return json!({ "success": false, "error": e.to_string() });
    }
    drop(file);

    let digest = hasher.finalize();
    let expected = release.sha512.trim();
    let size_ok = release.size == 0 || transferred == release.size;
    if !verify_digest(&digest, expected) || !size_ok {
        let _ = std::fs::remove_file(&path);
        log(
            app,
            "error",
            &format!(
                "The downloaded installer did not match the published sha512/size ({} bytes); deleted.",
                transferred
            ),
        );
        util::emit(
            app,
            "update-status",
            json!({ "status": "error", "message": "UPDATE_VERIFY_FAILED" }),
        );
        return json!({ "success": false, "error": "UPDATE_VERIFY_FAILED" });
    }

    {
        let mut guard = lock();
        guard.ready = Some(Ready {
            version: release.version.clone(),
            path: path.clone(),
            sha512: expected.to_string(),
        });
    }
    log(
        app,
        "info",
        &format!("{} downloaded and verified ({} bytes) into {}.", release.version, transferred, path.to_string_lossy()),
    );
    util::emit(
        app,
        "update-status",
        json!({ "status": "downloaded", "version": release.version }),
    );
    json!({
        "success": true,
        "version": release.version,
        "path": path.to_string_lossy(),
        "verified": true,
    })
}

// ── install-update ───────────────────────────────────────────────────────────

async fn install(app: &AppHandle) -> Value {
    let ready = {
        let guard = lock();
        guard.ready.clone()
    };
    let Some(ready) = ready else {
        // Nothing verified on disk. A feed that only publishes a release page
        // gets the old staged-updater "open the page" answer; otherwise the
        // installer simply cannot run in this build.
        let release = {
            let guard = lock();
            guard.available.clone()
        };
        if let Some(release) = release {
            if !release.release_page.is_empty() && util::open_url(&release.release_page) {
                log(app, "info", &format!("Opening the release page for {}.", release.version));
                util::emit(
                    app,
                    "update-status",
                    json!({
                        "status": "available",
                        "version": release.version,
                        "releaseUrl": release.release_page,
                    }),
                );
                return json!({ "success": true, "opened": true, "url": release.release_page });
            }
        }
        log(app, "warn", "install-update: no verified installer is ready.");
        return json!({ "success": false, "error": "UPDATER_UNAVAILABLE" });
    };

    // Never execute an unverified download: hash the file again, now.
    let path = ready.path.clone();
    let expected = ready.sha512.clone();
    let verified = tauri::async_runtime::spawn_blocking(move || verify_file(&path, &expected))
        .await
        .unwrap_or(false);
    if !verified {
        let _ = std::fs::remove_file(&ready.path);
        {
            let mut guard = lock();
            guard.ready = None;
        }
        log(app, "error", "The installer changed on disk after verification; refused to run it.");
        util::emit(
            app,
            "update-status",
            json!({ "status": "error", "message": "UPDATE_VERIFY_FAILED" }),
        );
        return json!({ "success": false, "error": "UPDATE_VERIFY_FAILED" });
    }

    if !util::open_path(&ready.path) {
        return json!({ "success": false, "error": "UPDATER_UNAVAILABLE" });
    }
    {
        let mut guard = lock();
        guard.ready = None;
    }
    log(
        app,
        "info",
        &format!("Launched the {} installer; exiting so it can replace this build.", ready.version),
    );
    util::emit(
        app,
        "update-status",
        json!({ "status": "installing", "version": ready.version }),
    );

    // Give the IPC reply a moment to reach the renderer, then leave the way the
    // Electron updater did (app.exit after handing over to the installer).
    let app_handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1200));
        app_handle.exit(0);
    });
    json!({ "success": true, "installing": true, "version": ready.version })
}

// ── helpers ──────────────────────────────────────────────────────────────────

fn updates_dir() -> PathBuf {
    std::env::temp_dir().join(DOWNLOAD_DIR)
}

fn safe_file_name(url: &str, version: &str) -> String {
    let raw = url.split('?').next().unwrap_or(url);
    let raw = raw.rsplit('/').next().unwrap_or("").replace("%20", " ");
    let base = Path::new(&raw)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if is_installer_name(&base) && !base.contains("..") {
        return base;
    }
    let version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    format!("Fonix-Setup-{}.exe", if version.is_empty() { "update".to_string() } else { version })
}

fn verify_digest(digest: &[u8], expected: &str) -> bool {
    if expected.is_empty() {
        return false;
    }
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(digest);
    if expected.eq_ignore_ascii_case(&b64) {
        return true;
    }
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    expected.eq_ignore_ascii_case(&hex)
}

/// Re-hash a file on disk (blocking; callers use spawn_blocking).
fn verify_file(path: &Path, expected: &str) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut hasher = Sha512::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => hasher.update(&buffer[..read]),
            Err(_) => return false,
        }
    }
    verify_digest(&hasher.finalize(), expected)
}

fn auto_update_enabled() -> bool {
    let data = util::json_read(&util::user_data().join("auto_update.json"), json!({}));
    // main.js: data && data.enabled !== false
    data.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true)
}

fn log(app: &AppHandle, level: &str, message: &str) {
    util::emit(
        app,
        "update-log",
        json!({ "level": level, "message": message, "time": util::now_iso() }),
    );
    // Same file the staged updater kept, so support can still ask for one path.
    let path = util::user_data().join("logs").join("staged-updater.log");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > LOG_MAX_BYTES {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
    }
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{} {} {}", util::now_iso(), level.to_ascii_uppercase(), message);
    }
}

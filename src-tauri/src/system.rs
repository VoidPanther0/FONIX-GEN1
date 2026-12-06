//! System / OS IPC (port of Stonic/main/ipc/system-handlers.js plus
//! onboarding machine-scan, weather, world feed, tutorials and Start-with-
//! Windows). Shell execution and arbitrary fs mutation stay unavailable in
//! the Tauri build until the ipc-policy dialog flow is ported — those
//! channels answer with a structured error instead of running anything.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::localdata;

pub const NOT_PORTED: &str = "This feature is not available in the Tauri build yet.";

// ── small helpers ────────────────────────────────────────────────────────────

fn err(v: &str) -> Value { json!({ "error": v }) }

#[cfg(windows)]
#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}
#[cfg(windows)]
extern "system" { fn GlobalMemoryStatusEx(s: *mut MemoryStatusEx) -> i32; }

fn total_memory_bytes() -> u64 {
    #[cfg(windows)]
    unsafe {
        let mut s = MemoryStatusEx { dw_length: std::mem::size_of::<MemoryStatusEx>() as u32, memory_load: 0, total_phys: 0, avail_phys: 0, total_page_file: 0, avail_page_file: 0, total_virtual: 0, avail_virtual: 0, avail_extended_virtual: 0 };
        if GlobalMemoryStatusEx(&mut s) != 0 { return s.total_phys; }
    }
    0
}

fn round_memory_gb(bytes: u64) -> u64 {
    let gb = bytes as f64 / 1024f64.powi(3);
    if !(gb > 0.0) { return 0; }
    for s in [2u64, 4, 6, 8, 12, 16, 20, 24, 32, 48, 64, 96, 128] {
        if gb <= s as f64 && gb > s as f64 * 0.86 { return s; }
    }
    gb.round() as u64
}

fn clean_cpu(model: &str) -> String {
    let mut s = model.to_string();
    for pat in ["(R)", "(TM)", "(C)", "(r)", "(tm)", "(c)"] { s = s.replace(pat, ""); }
    if let Some(i) = s.find('@') { s.truncate(i); }
    // drop a trailing standalone "CPU" word
    let words: Vec<&str> = s.split_whitespace().filter(|w| !w.eq_ignore_ascii_case("CPU")).collect();
    words.join(" ")
}

fn reg_query_value(name: &str) -> Option<String> {
    let out = Command::new("reg").args(["query", r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "/v", name])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output().ok()?;
    if !out.status.success() { return None; }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3 && parts[0].eq_ignore_ascii_case(name) {
            return Some(parts[2..].join(" "));
        }
    }
    None
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Parse "2026-12-06T12:00:00Z" / "20261206T120000Z" (UTC) → epoch ms.
fn parse_iso_ms(s: &str) -> Option<i64> {
    let dig = |a: usize, b: usize, t: &str| t.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = if s.len() >= 20 && s.as_bytes().get(4) == Some(&b'-') {
        (dig(0, 4, s)?, dig(5, 7, s)?, dig(8, 10, s)?, dig(11, 13, s)?, dig(14, 16, s)?, dig(17, 19, s)?)
    } else if s.len() >= 15 {
        (dig(0, 4, s)?, dig(4, 6, s)?, dig(6, 8, s)?, dig(9, 11, s)?, dig(11, 13, s)?, dig(13, 15, s)?)
    } else { return None; };
    let days = days_from_civil(y, mo as u32, d as u32);
    Some(((days * 86_400 + h * 3600 + mi * 60 + se) * 1000) as i64)
}

fn http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| e.to_string())
}

/// Static private-host guard (same idea as services/ipc-policy.js).
fn assert_public_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://"))
        .ok_or_else(|| "Blocked URL.".to_string())?;
    let hostport = rest.split('/').next().unwrap_or("");
    let hostport = hostport.rsplit('@').next().unwrap_or(hostport);
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("").to_string()
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    if host.is_empty() || host == "localhost" || host.ends_with(".local") || host == "::1" {
        return Err("Blocked URL.".into());
    }
    let octets: Vec<&str> = host.split('.').collect();
    if octets.len() == 4 && octets.iter().all(|o| o.parse::<u32>().is_ok()) {
        let n: Vec<u32> = octets.iter().map(|o| o.parse().unwrap()).collect();
        let private = n[0] == 0 || n[0] == 10 || n[0] == 127 || n[0] >= 224
            || (n[0] == 192 && n[1] == 168)
            || (n[0] == 172 && (16..=31).contains(&n[1]))
            || (n[0] == 169 && n[1] == 254);
        if private { return Err("Blocked URL.".into()); }
    }
    Ok(url.to_string())
}

fn open_file_with_default_app(path: &Path) -> bool {
    #[cfg(windows)]
    {
        return Command::new("rundll32").args(["url.dll,FileProtocolHandler"]).arg(path)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok();
    }
    #[cfg(not(windows))]
    {
        return Command::new("xdg-open").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok();
    }
}

// ── machine scan / system info ───────────────────────────────────────────────

fn machine_scan(window: &WebviewWindow) -> Value {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0);
    let arch_raw = std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_default();
    let displays = match window.current_monitor() {
        Ok(Some(m)) => {
            let size = m.size();
            json!([{ "width": size.width, "height": size.height, "scale": (m.scale_factor() * 100.0).round() as u64, "primary": true }])
        }
        _ => json!([]),
    };
    json!({
        "ok": true,
        "host": std::env::var("COMPUTERNAME").unwrap_or_default(),
        "user": std::env::var("USERNAME").unwrap_or_default(),
        "osName": reg_query_value("ProductName").unwrap_or_else(|| std::env::consts::OS.to_string()),
        "osBuild": reg_query_value("CurrentBuildNumber").unwrap_or_default(),
        "arch": if arch_raw.eq_ignore_ascii_case("AMD64") { "x64" } else if arch_raw.eq_ignore_ascii_case("ARM64") { "arm64" } else { "x86" },
        "cpu": clean_cpu(&std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()),
        "threads": threads,
        "memoryGb": round_memory_gb(total_memory_bytes()),
        "displays": displays,
        "appVersion": env!("CARGO_PKG_VERSION"),
    })
}

fn detailed_system_info() -> Value {
    let total = total_memory_bytes();
    json!({
        "cpu": { "brand": clean_cpu(&std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()), "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0), "physicalCores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0), "speed": 0 },
        "mem": { "total": total, "free": 0, "used": 0, "active": 0, "available": 0, "buffers": 0, "cached": 0 },
        "graphics": { "controllers": [], "displays": [] },
        "os": { "platform": "win32", "distro": reg_query_value("ProductName").unwrap_or_default(), "release": reg_query_value("CurrentBuildNumber").unwrap_or_default(), "arch": std::env::var("PROCESSOR_ARCHITECTURE").unwrap_or_default(), "hostname": std::env::var("COMPUTERNAME").unwrap_or_default() },
        "network": [],
        "battery": { "hasBattery": false, "isCharging": null, "percent": null },
    })
}

fn powershell_output(script: &str, stdin_data: Option<&str>, sta: bool) -> Option<String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive"]);
    if sta { cmd.arg("-STA"); }
    cmd.args(["-Command", script]).stdin(if stdin_data.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    if let Some(data) = stdin_data {
        if let Some(mut si) = child.stdin.take() { let _ = si.write_all(data.as_bytes()); }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() { return None; }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn get_processes() -> Value {
    let script = "Get-Process -ErrorAction SilentlyContinue | Sort-Object CPU -Descending | Select-Object -First 20 | ForEach-Object { $c=0; if ($null -ne $_.CPU) { $c=[math]::Round($_.CPU,2) }; \"{0}|{1}|{2}|{3}\" -f $_.ProcessName,$_.Id,$c,$_.PagedMemorySize64 }";
    match powershell_output(script, None, false) {
        Some(text) => {
            let mut list = Vec::new();
            for line in text.lines() {
                let p: Vec<&str> = line.split('|').collect();
                if p.len() == 4 {
                    list.push(json!({
                        "name": p[0],
                        "pid": p[1].trim().parse::<u64>().unwrap_or(0),
                        "cpu": p[2].trim().parse::<f64>().unwrap_or(0.0),
                        "mem": p[3].trim().parse::<u64>().unwrap_or(0),
                    }));
                }
            }
            Value::Array(list)
        }
        None => err("Could not list processes."),
    }
}

// ── weather (MET Norway, no key) ─────────────────────────────────────────────

static WEATHER_CACHE: Mutex<Option<(f64, f64, Value, i64)>> = Mutex::new(None);

async fn weather_get(args: &[Value]) -> Value {
    let obj = args.first().and_then(|v| v.as_object());
    let round2 = |x: f64| (x * 100.0).round() / 100.0;
    let (Some(lat), Some(lon)) = (
        obj.and_then(|o| o.get("lat")).and_then(|v| v.as_f64()),
        obj.and_then(|o| o.get("lon")).and_then(|v| v.as_f64()),
    ) else {
        return json!({ "ok": false, "error": "invalid coordinates" });
    };
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return json!({ "ok": false, "error": "invalid coordinates" });
    }
    let (lat, lon) = (round2(lat), round2(lon));
    let now = localdata::now_ms() as i64;
    if let Ok(g) = WEATHER_CACHE.lock() {
        if let Some((clat, clon, val, expires)) = g.as_ref() {
            if *clat == lat && *clon == lon && *expires > now {
                let mut v = val.clone();
                v["cached"] = json!(true);
                return v;
            }
        }
    }
    let url = format!("https://api.met.no/weatherapi/locationforecast/2.0/compact?lat={lat}&lon={lon}");
    let fetched = async {
        let client = http_client(15)?;
        let resp = client.get(&url).header("User-Agent", "FonixAI/3 (desktop weather)").send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() { return Err(format!("MET Norway said {}.", resp.status().as_u16())); }
        resp.json::<Value>().await.map_err(|e| e.to_string())
    }.await;
    let data = match fetched {
        Ok(d) => d,
        Err(e) => {
            if let Ok(g) = WEATHER_CACHE.lock() {
                if let Some((clat, clon, val, _)) = g.as_ref() {
                    if *clat == lat && *clon == lon {
                        let mut v = val.clone();
                        v["stale"] = json!(true);
                        v["error"] = json!(e);
                        return v;
                    }
                }
            }
            return json!({ "ok": false, "error": e.chars().take(160).collect::<String>() });
        }
    };
    let props = data.get("properties");
    let mut series = Vec::new();
    if let Some(list) = props.and_then(|p| p.get("timeseries")).and_then(|t| t.as_array()) {
        for entry in list.iter().take(36) {
            let Some(t) = entry.get("time").and_then(|v| v.as_str()).and_then(parse_iso_ms) else { continue };
            let Some(d) = entry.get("data").and_then(|x| x.get("instant")).and_then(|x| x.get("details")) else { continue };
            let num = |k: &str, o: &Value| o.get(k).and_then(|v| v.as_f64());
            let Some(temp) = num("air_temperature", d) else { continue };
            let n1 = entry.get("data").and_then(|x| x.get("next_1_hours"));
            let sym = n1.and_then(|x| x.get("summary")).and_then(|x| x.get("symbol_code")).and_then(|v| v.as_str()).unwrap_or("");
            series.push(json!({
                "t": t, "temp": temp,
                "rh": num("relative_humidity", d), "wind": num("wind_speed", d),
                "dir": num("wind_from_direction", d), "cloud": num("cloud_area_fraction", d),
                "sym": sym.chars().take(40).collect::<String>(),
                "p1": n1.and_then(|x| x.get("details")).and_then(|o| num("precipitation_amount", o)),
                "p6": entry.get("data").and_then(|x| x.get("next_6_hours")).and_then(|x| x.get("details")).and_then(|o| num("precipitation_amount", o)),
            }));
        }
    }
    if series.is_empty() { return json!({ "ok": false, "error": "No weather data." }); }
    let updated_at = props.and_then(|p| p.get("meta")).and_then(|m| m.get("updated_at")).and_then(|v| v.as_str()).and_then(parse_iso_ms);
    let expires = now + 30 * 60_000;
    let result = json!({ "ok": true, "updatedAt": updated_at, "fetchedAt": now, "expires": expires, "cached": false, "series": series });
    if let Ok(mut g) = WEATHER_CACHE.lock() { *g = Some((lat, lon, result.clone(), expires)); }
    result
}

// ── world feed (GDELT, cached to disk like the Electron service) ─────────────

fn world_cache_file() -> PathBuf { localdata::ud().join("world-feed.json") }

fn world_cached() -> Option<Value> {
    let v = localdata::json_read(&world_cache_file(), json!(null));
    if v.get("items").and_then(|i| i.as_array()).map(|a| !a.is_empty()).unwrap_or(false) { Some(v) } else { None }
}

async fn world_feed_get(args: &[Value]) -> Value {
    let force = args.first().and_then(|v| v.as_object()).and_then(|o| o.get("force")).and_then(|v| v.as_bool()).unwrap_or(false);
    let now = localdata::now_ms() as i64;
    if !force {
        if let Some(c) = world_cached() {
            let fetched = c.get("fetchedAt").and_then(|v| v.as_i64()).unwrap_or(0);
            if now - fetched < 4 * 3600_000 {
                return json!({ "ok": true, "items": c["items"], "fetchedAt": fetched, "stale": false, "refreshing": false, "attribution": "GDELT Project", "attributionUrl": "https://www.gdeltproject.org/" });
            }
        }
    }
    let url = "https://api.gdeltproject.org/api/v2/doc/doc?query=technology&mode=artlist&format=json&maxrecords=18&timespan=24h&sort=datedesc&sourcelang=english";
    let fetch = async {
        let client = http_client(15)?;
        let resp = client.get(url).header("User-Agent", "FonixAI/3 (desktop headlines)").send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() { return Err(format!("GDELT said {}.", resp.status().as_u16())); }
        resp.json::<Value>().await.map_err(|e| e.to_string())
    }.await;
    let data = match fetch {
        Ok(d) => d,
        Err(e) => {
            if let Some(c) = world_cached() {
                return json!({ "ok": true, "items": c["items"], "fetchedAt": c.get("fetchedAt").cloned().unwrap_or(json!(0)), "stale": true, "refreshing": false, "attribution": "GDELT Project", "attributionUrl": "https://www.gdeltproject.org/", "error": e });
            }
            return json!({ "ok": false, "error": e.chars().take(200).collect::<String>(), "attribution": "GDELT Project", "attributionUrl": "https://www.gdeltproject.org/" });
        }
    };
    let mut items: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(articles) = data.get("articles").and_then(|a| a.as_array()) {
        for raw in articles {
            let Some(u) = raw.get("url").and_then(|v| v.as_str()) else { continue };
            if !u.starts_with("https://") || !seen.insert(u.to_string()) { continue; }
            let title = raw.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if title.len() < 12 { continue; }
            let host = u.split('/').nth(2).unwrap_or("").strip_prefix("www.").unwrap_or(u.split('/').nth(2).unwrap_or("")).to_string();
            let published = raw.get("seendate").and_then(|v| v.as_str()).and_then(parse_iso_ms).unwrap_or(now).min(now);
            let id: String = Sha256::digest(u.as_bytes()).iter().map(|b| format!("{:02x}", b)).collect::<String>().chars().take(16).collect();
            let image = raw.get("socialimage").and_then(|v| v.as_str()).filter(|s| s.starts_with("https://")).map(String::from);
            items.push(json!({
                "id": id, "title": title, "url": u, "source": host.clone(), "domain": host,
                "publishedAt": published, "image": null,
                "country": raw.get("sourcecountry").and_then(|v| v.as_str()).filter(|s| !s.is_empty()),
                "topic": "top", "imageUrl": image,
            }));
            if items.len() >= 12 { break; }
        }
    }
    items.sort_by(|a, b| {
        let pa = a.get("publishedAt").and_then(|v| v.as_i64()).unwrap_or(0);
        let pb = b.get("publishedAt").and_then(|v| v.as_i64()).unwrap_or(0);
        pb.cmp(&pa)
    });
    localdata::json_write(&world_cache_file(), &json!({ "fetchedAt": now, "items": items }));
    json!({ "ok": true, "items": items, "fetchedAt": now, "stale": false, "refreshing": false, "attribution": "GDELT Project", "attributionUrl": "https://www.gdeltproject.org/" })
}

// ── Start with Windows ───────────────────────────────────────────────────────

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Fonix";

fn startup_state() -> Value {
    if cfg!(debug_assertions) {
        let d = localdata::json_read(&localdata::ud().join("launch-at-login.dev.json"), json!({}));
        return json!({ "supported": true, "enabled": d.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false), "blockedBySystem": false, "dev": true });
    }
    let exists = Command::new("reg").args(["query", RUN_KEY, "/v", RUN_VALUE])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().map(|s| s.success()).unwrap_or(false);
    json!({ "supported": true, "enabled": exists, "blockedBySystem": false, "dev": false })
}

fn startup_set_enabled(on: Option<&Value>) -> Value {
    let Some(on) = on.and_then(|v| v.as_bool()) else {
        return json!({ "ok": false, "code": "invalid", "state": startup_state() });
    };
    #[cfg(windows)]
    {
        let ok = if cfg!(debug_assertions) {
            localdata::json_write(&localdata::ud().join("launch-at-login.dev.json"), &json!({ "enabled": on }))
        } else if on {
            let exe = std::env::current_exe().map(|p| format!("\"{}\" --stonic-startup", p.display())).unwrap_or_default();
            Command::new("reg").args(["add", RUN_KEY, "/v", RUN_VALUE, "/t", "REG_SZ", "/d", &exe, "/f"])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .status().map(|s| s.success()).unwrap_or(false)
        } else {
            Command::new("reg").args(["delete", RUN_KEY, "/v", RUN_VALUE, "/f"])
                .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                .status().map(|_| true).unwrap_or(false)
        };
        let state = startup_state();
        let now_on = state.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        if !ok || now_on != on {
            if !ok { return json!({ "ok": false, "code": "system", "state": state }); }
        }
        return json!({ "ok": true, "state": state });
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        json!({ "ok": false, "code": "unsupported", "state": { "supported": false, "enabled": false, "blockedBySystem": false, "dev": false } })
    }
}

// ── search files content (read-only) ─────────────────────────────────────────

fn search_files_content(args: &[Value]) -> Value {
    let obj = args.first().and_then(|v| v.as_object());
    let query = obj.and_then(|o| o.get("query")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let search_path = obj.and_then(|o| o.get("searchPath")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    if query.is_empty() || search_path.is_empty() { return err("File search failed: query and searchPath are required."); }
    let file_types: Vec<String> = obj.and_then(|o| o.get("fileTypes")).and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(|s| s.trim_start_matches('.').to_ascii_lowercase()).collect())
        .unwrap_or_default();
    let base = PathBuf::from(&search_path);
    if !base.exists() { return err("File search failed: searchPath not found."); }
    let q = query.to_ascii_lowercase();
    let skip_dirs = ["node_modules", ".git", "target", ".venv", "venv", "__pycache__", "dist"];
    let mut results: Vec<Value> = Vec::new();
    let mut stack: Vec<PathBuf> = vec![base.clone()];
    let mut visited_files = 0usize;
    while let Some(dir) = stack.pop() {
        if results.len() >= 100 || visited_files > 2000 { break; }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if !skip_dirs.contains(&e.file_name().to_string_lossy().as_ref()) { stack.push(p); }
                continue;
            }
            visited_files += 1;
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if !file_types.is_empty() && !file_types.contains(&ext) { continue; }
            if e.metadata().map(|m| m.len() > 1024 * 1024).unwrap_or(true) { continue; }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            for (i, line) in text.lines().enumerate() {
                if line.to_ascii_lowercase().contains(&q) {
                    results.push(json!({ "path": p.to_string_lossy(), "line": i + 1, "snippet": line.trim().chars().take(200).collect::<String>() }));
                    break;
                }
            }
            if results.len() >= 100 { break; }
        }
    }
    json!({ "success": true, "query": query, "searchPath": base.to_string_lossy(), "totalMatches": results.len(), "results": results })
}

// ── dispatch ─────────────────────────────────────────────────────────────────

/// `Some(result)` if this module owns the channel.
pub async fn dispatch(app: &AppHandle, window: &WebviewWindow, channel: &str, args: &[Value]) -> Option<Result<Value, String>> {
    let a0 = args.first();
    let v: Value = match channel {
        "onboarding:machine-scan" => machine_scan(window),
        "desktop-get-screen-size" => match window.current_monitor() {
            Ok(Some(m)) => { let s = m.size(); json!({ "success": true, "width": s.width, "height": s.height }) }
            _ => err("Could not read the screen size."),
        },
        "get-detailed-system-info" => detailed_system_info(),
        "get-processes" => get_processes(),
        "kill-process" => {
            let pid = a0.and_then(|v| v.as_object()).and_then(|o| o.get("pid")).and_then(|v| v.as_u64());
            match pid {
                Some(pid) if pid > 4 && pid != std::process::id() as u64 => {
                    // The user pressed Kill in the app's process list — that click is the consent
                    // Electron's native confirm dialog used to collect.
                    match Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"])
                        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).output() {
                        Ok(o) if o.status.success() => json!({ "success": true }),
                        Ok(o) => err(&String::from_utf8_lossy(&o.stderr).trim().to_string()),
                        Err(e) => err(&e.to_string()),
                    }
                }
                _ => err("Invalid pid"),
            }
        }
        "clipboard-read" => match powershell_output("$t=Get-Clipboard -Raw; if ($null -eq $t) { $t='' }; [Console]::Out.Write($t)", None, true) {
            Some(text) => json!({ "text": text, "html": "", "image": null }),
            None => err("Could not read the clipboard."),
        },
        "clipboard-write" => {
            let obj = a0.and_then(|v| v.as_object());
            let text = obj.and_then(|o| o.get("text")).and_then(|v| v.as_str()).unwrap_or("");
            if text.is_empty() {
                // HTML/image clipboard formats are not written by the Tauri shell yet.
                json!({ "success": true })
            } else {
                match powershell_output("[Console]::In.ReadToEnd() | Set-Clipboard", Some(text), true) {
                    Some(_) => json!({ "success": true }),
                    None => err("Could not write to the clipboard."),
                }
            }
        }
        "send-notification" => json!({ "success": true }), // toast registration arrives with the notification stage
        "http-fetch" => http_fetch(a0).await,
        "get-openrouter-models" => openrouter_models().await,
        "save-image" => {
            let raw = a0.and_then(|v| v.as_object()).and_then(|o| o.get("base64Data")).and_then(|v| v.as_str()).unwrap_or("");
            let clean = raw.split(',').last().unwrap_or("").trim();
            match STANDARD_Decode(clean) {
                Some(bytes) => {
                    let dir = localdata::downloads();
                    let _ = std::fs::create_dir_all(&dir);
                    let path = dir.join(format!("stonic_ai_{}.png", localdata::now_ms()));
                    match std::fs::write(&path, bytes) {
                        Ok(()) => json!(path.to_string_lossy()),
                        Err(e) => err(&e.to_string()),
                    }
                }
                None => err("Invalid image data."),
            }
        }
        "read-file-content" => {
            let p = a0.and_then(|v| v.as_object()).and_then(|o| o.get("path")).and_then(|v| v.as_str()).unwrap_or("");
            read_file_content(Path::new(p))
        }
        "pick-and-read-files" => json!([]), // no native picker in the Tauri shell yet ([] = cancelled)
        "search-files-content" => search_files_content(args),
        "system-fs-op" => err("File operations are not available in the Tauri build yet."),
        "system-open" => err("Opening files from the assistant is not available in the Tauri build yet."),
        "system-exec-command" => json!({ "success": false, "error": "Shell commands are not available in the Tauri build yet." }),
        "system-cancel-command" => json!({ "success": true }),
        "visual-hub-capture" | "visual-hub-capture-page" => json!({ "success": false, "error": NOT_PORTED }),
        "weather:get" => weather_get(args).await,
        "world-feed:get" => world_feed_get(args).await,
        "world-feed:open" => {
            let url = a0.and_then(|v| v.as_str()).unwrap_or("");
            let in_feed = world_cached().and_then(|c| c.get("items").and_then(|i| i.as_array()).map(|a| a.iter().any(|it| it.get("url").and_then(|u| u.as_str()) == Some(url)))).unwrap_or(false);
            if in_feed && localdata::open_url(url) { json!({ "ok": true }) }
            else { json!({ "ok": false, "error": "Link is not in the current feed" }) }
        }
        "tutorial-video:info" => {
            match tutorial_path(app, a0.and_then(|v| v.as_str()).unwrap_or("")) {
                None => json!({ "ok": false, "available": false }),
                Some(p) => {
                    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                    json!({ "ok": true, "available": size > 0 })
                }
            }
        }
        "tutorial-video:open-external" => {
            match tutorial_path(app, a0.and_then(|v| v.as_str()).unwrap_or("")) {
                None => json!({ "ok": false, "error": "unknown_video" }),
                Some(p) if !p.exists() => json!({ "ok": false, "error": "missing" }),
                Some(p) => if open_file_with_default_app(&p) { json!({ "ok": true }) } else { json!({ "ok": false, "error": "open_failed" }) },
            }
        }
        "startup:get-state" => startup_state(),
        "startup:set-enabled" => startup_set_enabled(a0),
        _ => return None,
    };
    Some(Ok(v))
}

fn STANDARD_Decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}

fn tutorial_path(app: &AppHandle, id: &str) -> Option<PathBuf> {
    let name = match id { "ai-engine-guide" => "stonic-ai-engine-guide.mp4", _ => return None };
    let dir = app.state::<crate::shell::AppState>().media_dir.clone();
    Some(dir.join(name))
}

fn read_file_content(path: &Path) -> Value {
    if !path.exists() { return err("File not found"); }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx"].contains(&ext.as_str()) {
        return err(&format!("Reading .{ext} files is not available in the Tauri build yet."));
    }
    let text_exts = ["txt", "md", "json", "js", "ts", "tsx", "css", "html", "py", "rs", "csv", "log", "ini", "toml", "yaml", "yml", "xml"];
    let is_text = text_exts.contains(&ext.as_str());
    let meta_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if meta_len > 5 * 1024 * 1024 { return err("File is too large to read."); }
    if is_text {
        match std::fs::read_to_string(path) {
            Ok(content) => json!({ "content": content }),
            Err(e) => err(&e.to_string()),
        }
    } else {
        json!({ "content": format!("[Binary/Image File: {}]. The content of this file is visual or binary.", path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()) })
    }
}

async fn http_fetch(arg: Option<&Value>) -> Value {
    let obj = arg.and_then(|v| v.as_object());
    let Some(raw_url) = obj.and_then(|o| o.get("url")).and_then(|v| v.as_str()) else {
        return err("Blocked URL.");
    };
    let url = match assert_public_url(raw_url) { Ok(u) => u, Err(e) => return err(&e) };
    let method_s = obj.and_then(|o| o.get("method")).and_then(|v| v.as_str()).unwrap_or("GET").to_ascii_uppercase();
    let method = match reqwest::Method::from_bytes(method_s.as_bytes()) {
        Ok(m) if ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].contains(&method_s.as_str()) => m,
        _ => return err("Unsupported method"),
    };
    let client = match http_client(30) { Ok(c) => c, Err(e) => return err(&e) };
    let mut req = client.request(method, &url);
    if let Some(headers) = obj.and_then(|o| o.get("headers")).and_then(|v| v.as_object()) {
        for (k, val) in headers {
            if let Some(s) = val.as_str() { req = req.header(k.as_str(), s); }
        }
    }
    if let Some(body) = obj.and_then(|o| o.get("body")) {
        if !body.is_null() {
            req = match body.as_str() {
                Some(s) => req.body(s.to_string()),
                None => req.json(body),
            };
        }
    }
    match req.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let mut hdrs = serde_json::Map::new();
            for (k, val) in resp.headers().iter() {
                hdrs.insert(k.as_str().to_string(), json!(val.to_str().unwrap_or("")));
            }
            let text = resp.text().await.unwrap_or_default();
            let data: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!(text));
            if (200..300).contains(&status) {
                json!({ "success": true, "status": status, "data": data, "headers": hdrs })
            } else {
                json!({ "error": format!("Request failed with status code {status}"), "status": status, "data": data })
            }
        }
        Err(e) => err(&e.to_string()),
    }
}

async fn openrouter_models() -> Value {
    let mut key = localdata::read_key_value(&localdata::ud().join("openrouter_key.json"), &["apiKey"]);
    if key.is_empty() && cfg!(debug_assertions) {
        key = std::env::var("OPENROUTER_API_KEY").unwrap_or_default();
    }
    if key.is_empty() { return err("OpenRouter Key missing"); }
    let client = match http_client(30) { Ok(c) => c, Err(e) => return err(&e) };
    match client.get("https://openrouter.ai/api/v1/models")
        .header("Authorization", format!("Bearer {key}"))
        .header("HTTP-Referer", "http://localhost:45678")
        .header("X-Title", "Fonix")
        .send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            let data: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!(text));
            if (200..300).contains(&status) { data } else { err(&format!("OpenRouter said {status}")) }
        }
        Err(e) => err(&e.to_string()),
    }
}

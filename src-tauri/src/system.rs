//! System / OS IPC (port of Stonic/main/ipc/system-handlers.js plus
//! onboarding machine-scan, weather, world feed, tutorials, Start-with-
//! Windows, the ipc-policy approval flow, the shell runner, the native file
//! picker, clipboard/notification handlers and the local document readers).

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

// ── ipc-policy.js: paths, approval, open targets ────────────────────────────

fn absolute(p: &Path) -> PathBuf { std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()) }

fn norm_path(p: &Path) -> String {
    let s = absolute(p).to_string_lossy().to_string();
    if cfg!(windows) { s.to_ascii_lowercase() } else { s }
}

/// `isInside`: the child is the parent or lives under it (case-insensitive on Windows).
fn is_inside(child: &Path, parent: &Path) -> bool {
    let c = norm_path(child);
    let p = norm_path(parent);
    let trimmed = p.trim_end_matches(['\\', '/']);
    c == p || c == trimmed || c.starts_with(&format!("{trimmed}\\")) || c.starts_with(&format!("{trimmed}/"))
}

/// Resolve symlinks / junctions on the deepest existing ancestor, so a link inside
/// an allowed folder cannot point a write at a protected one.
fn real_resolve(p: &Path) -> PathBuf {
    let mut cur = absolute(p);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    for _ in 0..64 {
        if let Ok(real) = cur.canonicalize() {
            let mut out = real;
            for part in tail.iter().rev() { out.push(part); }
            return out;
        }
        match cur.parent() {
            Some(parent) if parent != cur => {
                if let Some(name) = cur.file_name() { tail.push(name.to_os_string()); }
                cur = parent.to_path_buf();
            }
            _ => break,
        }
    }
    absolute(p)
}

fn protected_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for key in ["SystemRoot", "windir", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(v) = std::env::var_os(key) { roots.push(PathBuf::from(v)); }
    }
    if let Ok(exe) = std::env::current_exe() { if let Some(dir) = exe.parent() { roots.push(dir.to_path_buf()); } }
    if let Ok(cwd) = std::env::current_dir() { roots.push(cwd); }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(PathBuf::from(appdata).join("Microsoft").join("Windows").join("Start Menu").join("Programs").join("Startup"));
    }
    roots
}

fn secret_roots() -> Vec<PathBuf> {
    let mut roots = vec![localdata::ud()];
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(PathBuf::from)) {
        roots.push(home.join(".ssh"));
    }
    roots
}

/// Throws unless `resolved` may be touched by `operation` (mutating ops are barred
/// from system/install folders, every op from credential stores).
fn assert_fs_allowed(resolved: &Path, operation: &str) -> Result<PathBuf, String> {
    let real = real_resolve(resolved);
    for root in secret_roots() {
        if is_inside(&real, &real_resolve(&root)) { return Err("Access to application credential storage is blocked".into()); }
    }
    let mutating = !["read-dir", "read-file", "exists"].contains(&operation);
    if mutating {
        for root in protected_roots() {
            if is_inside(&real, &real_resolve(&root)) { return Err("Modifying system or application folders is blocked".into()); }
        }
        if real.parent().is_none() { return Err("Refusing to modify a drive root".into()); }
    }
    Ok(real)
}

/// Native YES/NO confirmation owned by the main process (Electron's dialog).
#[cfg(windows)]
fn confirm_box(message: &str, detail: &str) -> bool {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let text = wide(&format!("{message}\n\n{detail}"));
    let caption = wide("Fonix needs your approval");
    // MB_YESNO | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND | MB_DEFBUTTON2
    let answer = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), 0x4 | 0x30 | 0x40000 | 0x10000 | 0x100) };
    answer == 6 // IDYES
}

#[cfg(not(windows))]
fn confirm_box(_message: &str, _detail: &str) -> bool { false }

// ── shell execution (shell-runner.js) ──────────────────────────────────────

struct RunningCommand { pid: u32, cancelled: std::sync::Arc<std::sync::atomic::AtomicBool> }

fn active_commands() -> &'static Mutex<std::collections::HashMap<String, RunningCommand>> {
    static ACTIVE: std::sync::OnceLock<Mutex<std::collections::HashMap<String, RunningCommand>>> = std::sync::OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn kill_tree(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/T", "/F"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let _ = cmd.status();
}

fn looks_like_powershell(command: &str) -> bool {
    const VERBS: &str = "Add|Clear|Close|Compare|Compress|Confirm|Connect|Convert|ConvertFrom|ConvertTo|Copy|Debug|Disable|Disconnect|Dismount|Enable|Enter|Exit|Expand|Export|Find|Format|Get|Grant|Group|Hide|Import|Initialize|Install|Invoke|Join|Limit|Lock|Measure|Merge|Mount|Move|New|Open|Optimize|Out|Pop|Protect|Publish|Push|Read|Receive|Register|Remove|Rename|Repair|Request|Reset|Resize|Resolve|Restart|Restore|Resume|Revoke|Save|Search|Select|Send|Set|Show|Skip|Sort|Split|Start|Step|Stop|Suspend|Switch|Sync|Tee|Test|Trace|Unblock|Undo|Uninstall|Unlock|Unprotect|Unregister|Update|Use|Wait|Watch|Where|Write|ForEach";
    let verb = VERBS.split('|').any(|v| command.contains(&format!("{v}-")) || command.contains(&format!("-{v}-")));
    if verb && command.contains('-') { return true; }
    command.contains('$') || command.contains("::") || ["-ErrorAction", "-ExpandProperty", "-UseBasicParsing", "-Recurse", "-Filter", "-OutFile"].iter().any(|f| command.contains(f))
}

fn classify_windows_command(command: &str) -> (&'static str, String) {
    let lower = command.trim_start().to_ascii_lowercase();
    if lower.starts_with("cmd") || lower.starts_with("\"cmd") || lower.starts_with("powershell") || lower.starts_with("\"powershell") || lower.starts_with("pwsh") {
        return ("cmd", command.to_string());
    }
    let cmd_only = [
        "%USERPROFILE%", ">nul", "2>nul", "1>nul",
    ].iter().any(|m| command.to_ascii_uppercase().contains(&m.to_ascii_uppercase()))
        || ["dir", "del", "erase", "copy", "move", "ren", "rename", "rd", "rmdir", "md", "mkdir", "type", "start", "cd", "chdir", "set", "where", "sc", "ver", "vol", "assoc", "ftype", "mklink", "pushd", "popd", "curl"]
            .iter().any(|c| lower.split_whitespace().next() == Some(*c))
        || lower.contains(" /s ") || lower.ends_with(" /s") || lower.contains(" /b ") || lower.contains(" /q");
    if looks_like_powershell(command) { return ("powershell", command.to_string()); }
    if cmd_only { return ("cmd", command.to_string()); }
    ("powershell", command.to_string())
}

fn is_dangerous_command(command: &str) -> bool {
    let c = command.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| c.contains(n));
    has(&["remove-item", "rmdir", "erase", "diskpart", "clear-disk", "shutdown", "restart-computer", "stop-computer", "bcdedit", "vssadmin", "wbadmin", "takeown", "icacls", "schtasks", "format ", "format-volume"])
        || has(&["cipher /w", "net user", "net localgroup", "set-itemproperty", "set-mppreference", "disable-windowsoptionalfeature", "invoke-expression", "iex", "-encodedcommand", "-enc ", "stop-process", "taskkill", "start-process"])
        || ["del ", "rd /s", "rm -", "ri -r", "reg delete", "reg add", "reg import", "reg load", "sc create", "sc delete", "sc config", "netsh firewall", "netsh advfirewall", "remove-item"]
            .iter().any(|n| c.contains(n))
        || (has(&["curl", "wget", "iwr", "irm", "invoke-webrequest", "invoke-restmethod", "bitsadmin", "certutil"])
            && has(&["iex", "invoke-expression", "| powershell", "| cmd", "| sh", "| bash"]))
        || (c.contains("kill ") && !c.contains("kill -"))
}

fn cap_text(raw: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(raw).to_string();
    text.chars().take(max).collect()
}

fn run_shell(command_id: &str, shell: &str, script: &str, cwd: &Path, timeout_ms: u64) -> Value {
    let started = std::time::Instant::now();
    let mut cmd = if shell == "cmd" {
        let mut c = Command::new("cmd.exe");
        c.args(["/D", "/S", "/C", script]);
        c
    } else {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
        c
    };
    cmd.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return json!({ "success": false, "commandId": command_id, "stdout": "", "stderr": "", "error": e.to_string(), "cancelled": false, "exitCode": -1, "shell": shell, "fellBack": false }),
    };
    let pid = child.id();
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    active_commands().lock().unwrap().insert(command_id.to_string(), RunningCommand { pid, cancelled: cancelled.clone() });
    let out_handle = child.stdout.take().map(|out| std::thread::spawn(move || { use std::io::Read; let mut buf = Vec::new(); let mut reader = out; let _ = reader.read_to_end(&mut buf); buf }));
    let err_handle = child.stderr.take().map(|err| std::thread::spawn(move || { use std::io::Read; let mut buf = Vec::new(); let mut reader = err; let _ = reader.read_to_end(&mut buf); buf }));
    let (mut exit_code, mut timed_out) = (-1i64, false);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => { exit_code = status.code().map(|c| c as i64).unwrap_or(-1); break; }
            Ok(None) => {}
            Err(_) => break,
        }
        if started.elapsed().as_millis() as u64 > timeout_ms {
            timed_out = true;
            kill_tree(pid);
            let _ = child.wait();
            exit_code = -1;
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let stdout = out_handle.and_then(|h| h.join().ok()).map(|b| cap_text(&b, 100_000)).unwrap_or_default();
    let stderr = err_handle.and_then(|h| h.join().ok()).map(|b| cap_text(&b, 50_000)).unwrap_or_default();
    active_commands().lock().unwrap().remove(command_id);
    let was_cancelled = cancelled.load(std::sync::atomic::Ordering::SeqCst);
    let success = exit_code == 0 && !timed_out && !was_cancelled;
    let error = if was_cancelled { "Command cancelled by user.".to_string() }
        else if timed_out { format!("Command timed out after {}s.", timeout_ms / 1000) }
        else if exit_code != 0 {
            let first = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(400).collect::<String>();
            if first.is_empty() { format!("Command failed (exit code {exit_code}).") } else { first }
        } else { String::new() };
    json!({
        "success": success, "commandId": command_id, "stdout": stdout, "stderr": stderr,
        "error": if error.is_empty() { Value::Null } else { json!(error) },
        "cancelled": was_cancelled, "exitCode": exit_code, "shell": shell, "fellBack": false, "timedOut": timed_out,
    })
}

fn exec_command(payload: &Value) -> Value {
    let obj = match payload.as_object() { Some(o) => o, None => return json!({ "success": false, "error": "system-exec-command: payload must be an object" }) };
    let command = obj.get("command").and_then(|v| v.as_str()).unwrap_or("");
    if command.trim().is_empty() { return json!({ "success": false, "error": "command is required" }); }
    if command.len() > 16000 { return json!({ "success": false, "error": "command is too long" }); }
    let command_id = obj.get("commandId").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string())
        .unwrap_or_else(|| format!("cmd-{}-{:06x}", localdata::now_ms(), (localdata::now_ms() as u32) & 0xffffff));
    let working_dir = obj.get("workingDir").and_then(|v| v.as_str()).unwrap_or("");
    if !working_dir.is_empty() && !Path::new(working_dir).is_dir() {
        return json!({ "success": false, "error": "workingDir is not an existing directory", "commandId": command_id });
    }
    if is_dangerous_command(command) && !confirm_box("Fonix wants to run a command that can change or delete things:", command) {
        return json!({ "success": false, "error": "Command was denied by the user", "denied": true, "commandId": command_id });
    }
    let timeout = obj.get("timeout").and_then(|v| v.as_f64()).filter(|n| n.is_finite()).map(|n| n as u64).unwrap_or(30_000).clamp(5_000, 300_000);
    let cwd = if working_dir.is_empty() {
        std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
    } else { PathBuf::from(working_dir) };
    let (shell, script) = classify_windows_command(command);
    let result = run_shell(&command_id, shell, &script, &cwd, timeout);
    if result.get("success").and_then(|v| v.as_bool()) != Some(true) {
        if let Some(error) = result.get("error").and_then(|v| v.as_str()) {
            if !error.is_empty() { eprintln!("[os_exec] {shell} exit={:?}: {error}", result.get("exitCode")); }
        }
    }
    result
}

// ── open target (system-open) ──────────────────────────────────────────────

const EXECUTABLE_EXT: &[&str] = &[
    ".exe", ".com", ".bat", ".cmd", ".ps1", ".psm1", ".vbs", ".vbe", ".js", ".jse", ".wsf", ".wsh",
    ".msi", ".msp", ".scr", ".lnk", ".hta", ".jar", ".reg", ".cpl", ".dll", ".appx", ".msix",
];

fn classify_open_target(target: &str) -> (&'static str, String, bool) {
    let scheme_like = {
        let b = target.as_bytes();
        !b.is_empty() && b[0].is_ascii_alphabetic()
            && target.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')).count() > 0
            && target[target.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')).map(|c| c.len_utf8()).sum::<usize>()..].starts_with(':')
            && !(target.len() > 1 && target.as_bytes()[1] == b':')
    };
    if scheme_like {
        match reqwest::Url::parse(target) {
            Err(_) => ("blocked", target.to_string(), false),
            Ok(u) => match u.scheme() {
                "http" | "https" | "mailto" | "tel" => ("web", u.to_string(), false),
                _ => ("blocked", target.to_string(), false),
            },
        }
    } else {
        let ext = Path::new(target).extension().map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase())).unwrap_or_default();
        ("file", target.to_string(), EXECUTABLE_EXT.contains(&ext.as_str()))
    }
}

fn system_open(payload: &Value) -> Result<Value, String> {
    let target = payload.get("target").and_then(|v| v.as_str()).unwrap_or("");
    if target.is_empty() { return Err("target is required".into()); }
    if target.len() > 2048 || target.contains('\0') { return Err("target is too long".into()); }
    let (kind, target, risky) = classify_open_target(target);
    if kind == "blocked" { return Err("This kind of link cannot be opened".into()); }
    if kind == "file" && risky && !confirm_box("Fonix wants to run or open a program:", &target) {
        return Err("Open was denied by the user".into());
    }
    let ok = if kind == "web" { localdata::open_url(&target) } else { localdata::open_path(Path::new(&target)) };
    if ok { Ok(json!(true)) } else { Err("Could not open that".into()) }
}

fn resolve_target_path(raw: &str) -> String {
    let documents = localdata::documents_dir();
    if raw.is_empty() { return raw.to_string(); }
    let fixed = raw.replace("${resolvedNotesPath}", "").replace("$resolvedNotesPath}", "").replace("$resolvedNotesPath", "");
    if raw.contains("${resolvedNotesPath}") || raw.contains("$resolvedNotesPath") {
        let rest = fixed.trim_start_matches(['\\', '/']);
        if rest.is_empty() { return documents.join("Fonix Data").to_string_lossy().to_string(); }
        return documents.join("Fonix Data").join(rest).to_string_lossy().to_string();
    }
    if Path::new(raw).is_absolute() { return raw.to_string(); }
    let normalized = raw.replace('/', "\\");
    if let Some(rest) = normalized.strip_prefix("Documents\\") {
        return documents.join(rest).to_string_lossy().to_string();
    }
    if normalized.starts_with("Fonix Data\\") {
        return documents.join(&normalized).to_string_lossy().to_string();
    }
    documents.join("Fonix Data").join(&normalized).to_string_lossy().to_string()
}

fn fs_op(payload: &Value) -> Result<Value, String> {
    let obj = payload.as_object().ok_or("system-fs-op: payload must be an object")?;
    let operation = obj.get("operation").and_then(|v| v.as_str()).unwrap_or("");
    if operation.is_empty() || operation.len() > 32 { return Err("operation is required".into()); }
    let raw_path = obj.get("path").and_then(|v| v.as_str()).unwrap_or("");
    if raw_path.is_empty() { return Err("path is required".into()); }
    let raw_dest = obj.get("dest").and_then(|v| v.as_str()).unwrap_or("");
    let content = match obj.get("content") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return Err("content must be a string".into()),
    };
    if content.len() > 50 * 1024 * 1024 { return Err("content is too large".into()); }
    let resolved = resolve_target_path(raw_path);
    let resolved_dest = if raw_dest.is_empty() { String::new() } else { resolve_target_path(raw_dest) };
    assert_fs_allowed(Path::new(&resolved), operation)?;
    if !resolved_dest.is_empty() { assert_fs_allowed(Path::new(&resolved_dest), "write-file")?; }
    if operation == "delete" {
        let data_dir = localdata::documents_dir().join("Fonix Data");
        if !is_inside(&real_resolve(Path::new(&resolved)), &real_resolve(&data_dir))
            && !confirm_box("Fonix wants to permanently delete:", &resolved) {
            return Err("Delete was denied by the user".into());
        }
    }
    let p = PathBuf::from(&resolved);
    Ok(match operation {
        "read-dir" => json!(std::fs::read_dir(&p).map_err(|e| e.to_string())?
            .flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>()),
        "create-dir" => { let _ = std::fs::create_dir_all(&p); json!(true) }
        "write-file" => {
            if let Some(dir) = p.parent() { let _ = std::fs::create_dir_all(dir); }
            std::fs::write(&p, content).map_err(|e| e.to_string())?;
            json!(true)
        }
        "read-file" => json!(std::fs::read_to_string(&p).map_err(|e| e.to_string())?),
        "delete" => {
            if p.is_dir() { let _ = std::fs::remove_dir_all(&p); } else { let _ = std::fs::remove_file(&p); }
            json!(true)
        }
        "exists" => json!(p.exists()),
        "rename" => { std::fs::rename(&p, &resolved_dest).map_err(|e| e.to_string())?; json!(true) }
        "copy-file" => { std::fs::copy(&p, &resolved_dest).map_err(|e| e.to_string())?; json!(true) }
        _ => Value::Null,
    })
}

// ── picker / clipboard / notification ───────────────────────────────────────

fn mime_of(path: &str) -> &'static str {
    match Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "txt" | "md" => "text/plain",
        "json" => "application/json",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mpeg" | "mp4" => "video/mpeg",
        _ => "application/octet-stream",
    }
}

fn pick_and_read_files(opts: Option<&Value>) -> Value {
    use base64::Engine;
    let any_type = opts.and_then(|v| v.as_object()).and_then(|o| o.get("anyType")).and_then(|v| v.as_bool()).unwrap_or(false);
    let filter = if any_type { "All Files (*.*)|*.*" } else { "Multimodal Files|*.jpg;*.png;*.jpeg;*.webp;*.pdf;*.doc;*.docx;*.txt;*.mp3;*.wav;*.mpeg" };
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; \
         $d.Multiselect = $true; $d.Filter = '{}'; \
         if ($d.ShowDialog() -eq 'OK') {{ $d.FileNames | ConvertTo-Json -Compress }} else {{ '[]' }}",
        filter.replace('\'', "''")
    );
    let out = powershell_output(&script, None, true).unwrap_or_default();
    let trimmed = out.trim();
    let paths: Vec<String> = serde_json::from_str::<Value>(trimmed).ok()
        .map(|v| match v { Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(), Value::String(s) => vec![s], _ => Vec::new() })
        .unwrap_or_default();
    let results: Vec<Value> = paths.into_iter().filter_map(|path| {
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > 50 * 1024 * 1024 { return None; }
        let bytes = std::fs::read(&path).ok()?;
        Some(json!({
            "name": Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
            "mimeType": mime_of(&path),
            "path": path,
        }))
    }).collect();
    json!(results)
}

fn clipboard_read() -> Value {
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$text = ''
$html = ''
$image = $null
try { $text = [System.Windows.Forms.Clipboard]::GetText([System.Windows.Forms.TextDataFormat]::Text) } catch {}
try { $html = [System.Windows.Forms.Clipboard]::GetText([System.Windows.Forms.TextDataFormat]::Html) } catch {}
try {
  $img = [System.Windows.Forms.Clipboard]::GetImage()
  if ($img -ne $null) {
    $ms = New-Object System.IO.MemoryStream
    $img.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $image = 'data:image/png;base64,' + [Convert]::ToBase64String($ms.ToArray())
    $ms.Dispose(); $img.Dispose()
  }
} catch {}
@{ text = [string]$text; html = [string]$html; image = $image } | ConvertTo-Json -Compress
"#;
    match powershell_output(script, None, true) {
        Some(out) => serde_json::from_str::<Value>(out.trim()).unwrap_or_else(|_| json!({ "text": "", "html": "", "image": Value::Null })),
        None => json!({ "error": "Could not read the clipboard." }),
    }
}

fn clipboard_write(payload: &Value) -> Value {
    let obj = payload.as_object().cloned().unwrap_or_default();
    let text = obj.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let html = obj.get("html").and_then(|v| v.as_str()).unwrap_or("");
    let image = obj.get("image").and_then(|v| v.as_str()).unwrap_or("");
    let mut image_path = String::new();
    if !image.is_empty() {
        use base64::Engine;
        let b64 = image.split(',').last().unwrap_or("").trim();
        if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) {
            let path = std::env::temp_dir().join(format!("fonix-clip-{}.png", localdata::now_ms()));
            if std::fs::write(&path, bytes).is_ok() { image_path = path.to_string_lossy().to_string(); }
        }
    }
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$text = $env:FONIX_CLIP_TEXT
$html = $env:FONIX_CLIP_HTML
$image = $env:FONIX_CLIP_IMAGE
if ($text) { [System.Windows.Forms.Clipboard]::SetText($text) }
if ($html) { [System.Windows.Forms.Clipboard]::SetText($html, [System.Windows.Forms.TextDataFormat]::Html) }
if ($image -and (Test-Path $image)) {
  $img = [System.Drawing.Image]::FromFile($image)
  [System.Windows.Forms.Clipboard]::SetImage($img)
  $img.Dispose()
}
'success'
"#;
    let mut cmd = crate::util::hidden("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .env("FONIX_CLIP_TEXT", text)
        .env("FONIX_CLIP_HTML", html)
        .env("FONIX_CLIP_IMAGE", &image_path);
    let result = match cmd.output() {
        Ok(o) if o.status.success() => json!({ "success": true }),
        _ => json!({ "error": "Could not write to the clipboard." }),
    };
    if !image_path.is_empty() { let _ = std::fs::remove_file(image_path); }
    result
}

fn send_notification(payload: &Value) -> Value {
    let title = payload.get("title").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or("Fonix");
    let body = payload.get("body").and_then(|v| v.as_str()).unwrap_or("");
    let script = r#"
$ErrorActionPreference = 'Stop'
try {
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
  $xml = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02)
  $texts = $xml.GetElementsByTagName('text')
  $texts.Item(0).AppendChild($xml.CreateTextNode($env:FONIX_NOTE_TITLE)) | Out-Null
  $texts.Item(1).AppendChild($xml.CreateTextNode($env:FONIX_NOTE_BODY)) | Out-Null
  $toast = New-Object Windows.UI.Notifications.ToastNotification $xml
  [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Fonix').Show($toast)
  'ok'
} catch { $_.Exception.Message }
"#;
    let mut cmd = crate::util::hidden("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("FONIX_NOTE_TITLE", title)
        .env("FONIX_NOTE_BODY", body);
    match cmd.output() {
        // The WinRT call can succeed while Windows refuses to show the toast (Focus Assist);
        // like Electron's Notification we report success as long as it was handed over.
        Ok(_) => json!({ "success": true }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

// ── visual hub captures ───────────────────────────────────────────────────

static ZOOM: Mutex<f64> = Mutex::new(1.0);

fn zoom_factor() -> f64 { *ZOOM.lock().unwrap() }

pub fn set_zoom(factor: f64) {
    if factor.is_finite() && factor > 0.1 && factor < 4.0 { *ZOOM.lock().unwrap() = factor; }
}

fn capture_rect(window: &WebviewWindow, rect: &Value) -> Value {
    let scale = window.scale_factor().unwrap_or(1.0);
    let origin = window.outer_position().map(|p| (p.x as f64, p.y as f64)).unwrap_or((0.0, 0.0));
    let zoom = zoom_factor();
    let num = |key: &str| rect.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let x = (origin.0 + num("x").max(0.0) * zoom * scale).round() as i64;
    let y = (origin.1 + num("y").max(0.0) * zoom * scale).round() as i64;
    let width = (num("width") * zoom * scale).round() as i64;
    let height = (num("height") * zoom * scale).round() as i64;
    if width <= 0 || height <= 0 { return json!({ "success": false, "error": "invalid_area" }); }
    let png = std::env::temp_dir().join(format!("fonix-visual-{}.png", localdata::now_ms()));
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         $bmp = New-Object System.Drawing.Bitmap({width},{height}); \
         $g = [System.Drawing.Graphics]::FromImage($bmp); \
         $g.CopyFromScreen({x},{y},0,0,$bmp.Size); \
         $bmp.Save('{}',[System.Drawing.Imaging.ImageFormat]::Png); \
         $g.Dispose(); $bmp.Dispose()",
        png.to_string_lossy().replace('\'', "''")
    );
    if powershell_output(&script, None, true).is_none() {
        let _ = std::fs::remove_file(&png);
        return json!({ "success": false, "error": "empty_capture" });
    }
    let dir = localdata::downloads();
    let _ = std::fs::create_dir_all(&dir);
    let dest = dir.join(format!("stonic_visual_{}.png", localdata::now_ms()));
    match std::fs::rename(&png, &dest) {
        Ok(()) => json!({ "success": true, "path": dest.to_string_lossy() }),
        Err(e) => { let _ = std::fs::remove_file(&png); json!({ "success": false, "error": e.to_string() }) }
    }
}

fn browser_engine() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join("Microsoft").join("Edge").join("Application").join("msedge.exe")),
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Microsoft").join("Edge").join("Application").join("msedge.exe")),
        std::env::var_os("ProgramFiles").map(|b| PathBuf::from(b).join("Google").join("Chrome").join("Application").join("chrome.exe")),
        std::env::var_os("ProgramFiles(x86)").map(|b| PathBuf::from(b).join("Google").join("Chrome").join("Application").join("chrome.exe")),
    ];
    candidates.into_iter().flatten().find(|p| p.exists())
}

fn capture_page(payload: &Value) -> Value {
    let html = payload.get("html").and_then(|v| v.as_str()).unwrap_or("");
    if html.trim().is_empty() { return json!({ "success": false, "error": "empty_page" }); }
    let width = payload.get("width").and_then(|v| v.as_u64()).unwrap_or(1280).clamp(320, 2400);
    let height = payload.get("height").and_then(|v| v.as_u64()).unwrap_or(800).clamp(200, 20000);
    let Some(engine) = browser_engine() else { return json!({ "success": false, "error": "No browser engine (Edge or Chrome) was found for the page capture." }); };
    let stamp = localdata::now_ms();
    let source = std::env::temp_dir().join(format!("fonix-page-{stamp}.html"));
    let shot = std::env::temp_dir().join(format!("fonix-page-{stamp}.png"));
    if std::fs::write(&source, html).is_err() { return json!({ "success": false, "error": "Could not write the page." }); }
    let profile = std::env::temp_dir().join(format!("fonix-headless-{stamp}"));
    let mut cmd = crate::util::hidden(&engine);
    cmd.args([
        "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
        &format!("--user-data-dir={}", profile.display()),
        &format!("--window-size={width},{height}"),
        &format!("--screenshot={}", shot.display()),
        &format!("file:///{}", source.to_string_lossy().replace('\\', "/")),
    ]);
    let _ = cmd.output();
    let _ = std::fs::remove_file(&source);
    let _ = std::fs::remove_dir_all(&profile);
    if !shot.exists() { return json!({ "success": false, "error": "The capture produced no image." }); }
    let slug: String = payload.get("title").and_then(|v| v.as_str()).unwrap_or("")
        .chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' }).collect::<String>()
        .split_whitespace().collect::<Vec<_>>().join("-").chars().take(48).collect::<String>().to_ascii_lowercase();
    let dir = localdata::downloads();
    let _ = std::fs::create_dir_all(&dir);
    let dest = dir.join(format!("stonic_visual_{}{}.png", if slug.is_empty() { String::new() } else { format!("{slug}_") }, localdata::now_ms()));
    match std::fs::rename(&shot, &dest) {
        Ok(()) => json!({ "success": true, "path": dest.to_string_lossy(), "width": width, "height": height }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    }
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
        "clipboard-read" => clipboard_read(),
        "clipboard-write" => clipboard_write(a0.unwrap_or(&Value::Null)),
        "send-notification" => send_notification(a0.unwrap_or(&Value::Null)),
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
        "pick-and-read-files" => {
            let opts = a0.cloned();
            match tauri::async_runtime::spawn_blocking(move || pick_and_read_files(opts.as_ref())).await {
                Ok(v) => v,
                Err(_) => json!([]),
            }
        }
        "search-files-content" => search_files_content(args),
        "system-fs-op" => {
            let payload = a0.cloned().unwrap_or(Value::Null);
            return Some(match tauri::async_runtime::spawn_blocking(move || fs_op(&payload)).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(e.to_string()),
            });
        }
        "system-open" => {
            let payload = a0.cloned().unwrap_or(Value::Null);
            return Some(match tauri::async_runtime::spawn_blocking(move || system_open(&payload)).await {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(e.to_string()),
            });
        }
        "system-exec-command" => {
            let payload = a0.cloned().unwrap_or(Value::Null);
            match tauri::async_runtime::spawn_blocking(move || exec_command(&payload)).await {
                Ok(v) => v,
                Err(e) => json!({ "success": false, "error": e.to_string() }),
            }
        }
        "system-cancel-command" => {
            let command_id = a0.and_then(|v| v.as_object()).and_then(|o| o.get("commandId")).and_then(|v| v.as_str()).unwrap_or("").to_string();
            if command_id.is_empty() || command_id.len() > 128 { return Some(Ok(json!({ "success": false, "error": "commandId is required" }))); }
            let running = active_commands().lock().unwrap().get(&command_id).map(|r| (r.pid, r.cancelled.clone()));
            match running {
                None => json!({ "success": false, "commandId": command_id, "alreadyFinished": true }),
                Some((pid, flag)) => {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    kill_tree(pid);
                    json!({ "success": true, "commandId": command_id })
                }
            }
        }
        "visual-hub-capture" => capture_rect(window, a0.unwrap_or(&Value::Null)),
        "visual-hub-capture-page" => {
            let payload = a0.cloned().unwrap_or(Value::Null);
            match tauri::async_runtime::spawn_blocking(move || capture_page(&payload)).await {
                Ok(v) => v,
                Err(e) => json!({ "success": false, "error": e.to_string() }),
            }
        }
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
    let meta_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if meta_len > 80 * 1024 * 1024 { return err("File is too large to read."); }
    if ["pdf", "docx", "xlsx"].contains(&ext.as_str()) {
        let Ok(bytes) = std::fs::read(path) else { return err("File not found") };
        let text = match ext.as_str() {
            "pdf" => crate::docread::pdf_text(&bytes),
            "docx" => crate::docread::docx_text(&bytes),
            _ => crate::docread::xlsx_text(&bytes),
        };
        return match text {
            Some(text) => json!({ "content": text }),
            None => err(&format!("Could not read any text from this .{ext} file.")),
        };
    }
    if ["doc", "xls", "ppt", "pptx"].contains(&ext.as_str()) {
        // Electron's readers only handled pdf/docx/xlsx; these were the binary fallback there too.
        return json!({ "content": format!("[Binary/Image File: {}]. The content of this file is visual or binary.", path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()) });
    }
    let text_exts = ["txt", "md", "json", "js", "ts", "tsx", "css", "html", "py", "rs", "csv", "log", "ini", "toml", "yaml", "yml", "xml"];
    let is_text = text_exts.contains(&ext.as_str());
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

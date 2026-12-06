//! Media — port of `Stonic/services/media-browser.js` and
//! `Stonic/services/media-finder.js`.
//!
//! `media:play` searches YouTube (no API key: the results page's own
//! `ytInitialData`), picks the best match and opens it in the user's default
//! browser. `media:control` drives Windows' GlobalSystemMediaTransportControls
//! through PowerShell, exactly like the Electron build (pause / resume / next /
//! previous / quiet), so it works with Chrome, Edge, Spotify and anything else
//! that reports to Windows.

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/132.0.0.0 Safari/537.36";
const YT: &str = "https://www.youtube.com";
const MAX_ITEMS: usize = 10;
const CONTROL_TIMEOUT_MS: u64 = 9_000;

// ── YouTube search ─────────────────────────────────────────────────────────

#[derive(Clone)]
struct Item {
    id: String,
    title: String,
    channel: String,
    duration: String,
    duration_sec: u64,
    views: String,
    published: String,
    live: bool,
    verified: bool,
    artist: bool,
}

fn text_of(node: &Value) -> String {
    match node {
        Value::String(s) => s.clone(),
        Value::Object(o) => {
            if let Some(s) = o.get("simpleText").and_then(|v| v.as_str()) { return s.to_string(); }
            if let Some(s) = o.get("content").and_then(|v| v.as_str()) { return s.to_string(); }
            if let Some(runs) = o.get("runs").and_then(|v| v.as_array()) {
                return runs.iter().map(|r| r.get("text").and_then(|v| v.as_str()).unwrap_or("")).collect();
            }
            String::new()
        }
        _ => String::new(),
    }
}

fn clean(value: &str, max: usize) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

fn duration_seconds(label: &str) -> u64 {
    let parts: Vec<&str> = label.trim().split(':').collect();
    if parts.len() < 2 || parts.len() > 3 { return 0; }
    let nums: Option<Vec<u64>> = parts.iter().map(|p| p.parse().ok()).collect();
    match nums.as_deref() {
        Some([m, s]) => m * 60 + s,
        Some([h, m, s]) => h * 3600 + m * 60 + s,
        _ => 0,
    }
}

fn yt_id_ok(id: &str) -> bool {
    id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn badge_flags(badges: Option<&Value>) -> (bool, bool, bool) {
    let mut verified = false;
    let mut artist = false;
    let mut live = false;
    if let Some(list) = badges.and_then(|v| v.as_array()) {
        for b in list {
            let style = b.get("metadataBadgeRenderer").and_then(|m| m.get("style")).and_then(|v| v.as_str()).unwrap_or("");
            if style.contains("VERIFIED_ARTIST") { artist = true; }
            if style.contains("VERIFIED") { verified = true; }
            if style.contains("LIVE") { live = true; }
        }
    }
    (verified, artist, live)
}

fn from_video_renderer(v: &Value) -> Option<Item> {
    let id = v.get("videoId").and_then(|x| x.as_str()).unwrap_or("");
    if !yt_id_ok(id) { return None; }
    let (verified, artist, _) = badge_flags(v.get("ownerBadges"));
    let (_, _, live_badge) = badge_flags(v.get("badges"));
    let overlays = v.get("thumbnailOverlays").map(|o| o.to_string()).unwrap_or_default();
    let duration = text_of(v.get("lengthText").unwrap_or(&Value::Null));
    let views = {
        let short = text_of(v.get("shortViewCountText").unwrap_or(&Value::Null));
        if short.is_empty() { text_of(v.get("viewCountText").unwrap_or(&Value::Null)) } else { short }
    };
    let live = live_badge || overlays.contains("\"style\":\"LIVE\"") || (duration.is_empty() && views.to_ascii_lowercase().contains("watching"));
    let channel = {
        let a = text_of(v.get("ownerText").unwrap_or(&Value::Null));
        if !a.is_empty() { a } else {
            let b = text_of(v.get("longBylineText").unwrap_or(&Value::Null));
            if !b.is_empty() { b } else { text_of(v.get("shortBylineText").unwrap_or(&Value::Null)) }
        }
    };
    Some(Item {
        id: id.to_string(),
        title: { let t = clean(&text_of(v.get("title").unwrap_or(&Value::Null)), 200); if t.is_empty() { "YouTube video".into() } else { t } },
        channel: clean(&channel, 80),
        duration_sec: duration_seconds(&duration),
        duration,
        views: clean(&views, 40),
        published: clean(&text_of(v.get("publishedTimeText").unwrap_or(&Value::Null)), 40),
        live, verified, artist,
    })
}

fn from_lockup(l: &Value) -> Option<Item> {
    if l.get("contentType").and_then(|v| v.as_str()) != Some("LOCKUP_CONTENT_TYPE_VIDEO") { return None; }
    let id = l.get("contentId").and_then(|v| v.as_str()).unwrap_or("");
    if !yt_id_ok(id) { return None; }
    let meta = l.pointer("/metadata/lockupMetadataViewModel");
    let rows = meta.and_then(|m| m.pointer("/metadata/contentMetadataViewModel/metadataRows"))
        .and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let parts: Vec<Vec<String>> = rows.iter().map(|r| {
        r.get("metadataParts").and_then(|v| v.as_array()).map(|a| a.iter()
            .map(|p| text_of(p.get("text").unwrap_or(&Value::Null)))
            .filter(|s| !s.is_empty()).collect()).unwrap_or_default()
    }).collect();
    let flat: Vec<String> = parts.iter().flatten().cloned().collect();
    let image = l.get("contentImage").map(|v| v.to_string()).unwrap_or_default();
    let duration = image.split("\"text\":\"").nth(1).and_then(|s| s.split('"').next())
        .filter(|s| s.chars().all(|c| c.is_ascii_digit() || c == ':')).map(|s| s.to_string()).unwrap_or_default();
    let live = image.contains("\"text\":\"LIVE\"") || flat.iter().any(|p| p.to_ascii_lowercase().contains("watching"));
    let channel = parts.first().and_then(|p| p.first()).cloned().unwrap_or_default();
    let views = flat.iter().find(|p| p.to_ascii_lowercase().contains("view") || p.to_ascii_lowercase().contains("watching")).cloned().unwrap_or_default();
    let published = flat.iter().find(|p| p.to_ascii_lowercase().contains("ago") || p.to_ascii_lowercase().contains("streamed")).cloned().unwrap_or_default();
    Some(Item {
        id: id.to_string(),
        title: { let t = clean(&text_of(meta.and_then(|m| m.get("title")).unwrap_or(&Value::Null)), 200); if t.is_empty() { "YouTube video".into() } else { t } },
        channel: clean(&channel, 80),
        duration_sec: duration_seconds(&duration),
        duration,
        views: clean(&views, 40),
        published: clean(&published, 40),
        live, verified: false, artist: false,
    })
}

fn skip_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.starts_with("ad") || k.contains("adslot") || k.contains("adlayout")
        || ["pyv", "reelshelf", "shortslockup", "reelitem", "playlistrenderer", "radiorenderer", "channelrenderer", "movierenderer"]
            .iter().any(|s| k == *s)
}

fn collect_videos(root: &Value, limit: usize) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    fn visit(node: &Value, depth: usize, out: &mut Vec<Item>, limit: usize) {
        if out.len() >= limit || depth > 60 { return; }
        match node {
            Value::Array(list) => { for child in list { visit(child, depth + 1, out, limit); } }
            Value::Object(map) => {
                let item = if let Some(v) = map.get("videoRenderer") { from_video_renderer(v) }
                    else if let Some(v) = map.get("compactVideoRenderer") { from_video_renderer(v) }
                    else if let Some(v) = map.get("lockupViewModel") { from_lockup(v) }
                    else { None };
                let is_video_node = map.contains_key("videoRenderer") || map.contains_key("compactVideoRenderer") || map.contains_key("lockupViewModel");
                if is_video_node {
                    if let Some(item) = item {
                        if !out.iter().any(|o| o.id == item.id) { out.push(item); }
                    }
                    return;
                }
                for (key, value) in map {
                    if skip_key(key) { continue; }
                    visit(value, depth + 1, out, limit);
                }
            }
            _ => {}
        }
    }
    visit(root, 0, &mut out, limit);
    out
}

fn extract_json_object(src: &[u8], start: usize) -> Option<&[u8]> {
    if src.get(start) != Some(&b'{') { return None; }
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    for i in start..src.len() {
        let ch = src[i];
        if in_string {
            if escaped { escaped = false; }
            else if ch == b'\\' { escaped = true; }
            else if ch == b'"' { in_string = false; }
            continue;
        }
        if ch == b'"' { in_string = true; }
        else if ch == b'{' { depth += 1; }
        else if ch == b'}' {
            depth -= 1;
            if depth == 0 { return Some(&src[start..=i]); }
        }
    }
    None
}

fn parse_initial_data(html: &str) -> Option<Value> {
    let bytes = html.as_bytes();
    for marker in ["var ytInitialData = ", "window[\"ytInitialData\"] = ", "ytInitialData = "] {
        let Some(at) = html.find(marker) else { continue };
        let mut start = at + marker.len();
        while bytes.get(start) == Some(&b' ') { start += 1; }
        let Some(json_bytes) = extract_json_object(bytes, start) else { continue };
        if let Ok(value) = serde_json::from_slice::<Value>(json_bytes) { return Some(value); }
    }
    None
}

fn normalize(value: &str) -> String {
    value.to_lowercase().chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace().collect::<Vec<_>>().join(" ")
}

const STOP_WORDS: &[&str] = &[
    "the", "a", "an", "by", "of", "and", "ka", "ki", "ke", "ko", "se", "wala", "wali",
    "song", "songs", "gaana", "gana", "video", "play", "chalao", "please", "mujhe", "mere", "liye",
];
const VARIANTS: &[&str] = &[
    "cover", "karaoke", "reaction", "slowed", "reverb", "lofi", "lo fi", "nightcore", "8d", "instrumental",
    "ringtone", "status", "remix", "mashup", "sped up", "tutorial", "piano", "guitar", "dance", "shorts",
];

fn long_ok(q: &str) -> bool {
    ["mix", "playlist", "jukebox", "nonstop", "non stop", "mashup", "album", "podcast", "episode", "movie", "lecture", "live", "compilation", "hours", "ghante", "naat", "qawwali", "bayan", "dars", "interview", "documentary", "full"]
        .iter().any(|w| q.contains(w))
}

fn rank_for_play(query: &str, items: &[Item]) -> Vec<Item> {
    let q = normalize(query);
    let tokens: Vec<&str> = q.split(' ').filter(|t| t.len() > 1 && !STOP_WORDS.contains(t)).collect();
    let mut scored: Vec<(f64, usize, Item)> = items.iter().enumerate().map(|(idx, item)| {
        let title = normalize(&item.title);
        let hay = format!("{title} {}", normalize(&item.channel));
        let mut score = 100.0 - idx as f64 * 5.0;
        if !tokens.is_empty() {
            let hits = tokens.iter().filter(|t| hay.contains(**t)).count();
            score += (hits as f64 / tokens.len() as f64) * 30.0;
        }
        if VARIANTS.iter().any(|v| title.contains(v) && !q.contains(v)) { score -= 35.0; }
        if item.live && !q.contains("live") { score -= 60.0; }
        if item.duration_sec > 15 * 60 && !long_ok(&q) { score -= 30.0; }
        if item.duration_sec > 0 && item.duration_sec < 60 { score -= 20.0; }
        if item.artist { score += 12.0; } else if item.verified { score += 5.0; }
        if title.contains("official") && !q.contains("official") { score += 6.0; }
        (score, idx, item.clone())
    }).collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

async fn youtube_search(query: &str, filter: &str) -> Result<Vec<Item>, String> {
    let url = format!("{YT}/results?search_query={}&hl=en{}",
        percent_encoding::utf8_percent_encode(query, percent_encoding::NON_ALPHANUMERIC),
        if filter.is_empty() { String::new() } else { format!("&sp={filter}") });
    let client = reqwest::Client::builder()
        .user_agent(UA)
        .timeout(std::time::Duration::from_secs(9))
        .build().map_err(|e| e.to_string())?;
    let html = client.get(&url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Cookie", "CONSENT=YES+1; SOCS=CAI")
        .send().await.map_err(|e| e.to_string())?
        .text().await.map_err(|e| e.to_string())?;
    let data = parse_initial_data(&html).ok_or_else(|| "YouTube's answer could not be read".to_string())?;
    let contents = data.pointer("/contents/twoColumnSearchResultsRenderer/primaryContents")
        .unwrap_or_else(|| data.get("contents").unwrap_or(&data));
    Ok(collect_videos(contents, 30))
}

// ── links ──────────────────────────────────────────────────────────────────

struct Link { platform: &'static str, id: String, page_url: String }

fn platform_of(host: &str) -> Option<&'static str> {
    let table: [(&str, &[&str]); 6] = [
        ("youtube", &["youtube.com", "youtu.be", "youtube-nocookie.com"]),
        ("tiktok", &["tiktok.com"]),
        ("instagram", &["instagram.com"]),
        ("facebook", &["facebook.com", "fb.watch"]),
        ("vimeo", &["vimeo.com"]),
        ("dailymotion", &["dailymotion.com", "dai.ly"]),
    ];
    table.into_iter().find(|(_, domains)| domains.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))).map(|(p, _)| p)
}

fn parse_link(raw: &str) -> Option<Link> {
    let url = reqwest::Url::parse(raw.trim()).ok()?;
    if url.scheme() != "https" && url.scheme() != "http" { return None; }
    let host = url.host_str()?.to_lowercase();
    let host = host.trim_start_matches("www.").trim_start_matches("m.").trim_start_matches("music.").to_string();
    let platform = platform_of(&host)?;
    let path = url.path();
    match platform {
        "youtube" => {
            let id = if host == "youtu.be" {
                path.split('/').nth(1).unwrap_or("").to_string()
            } else {
                url.query_pairs().find(|(k, _)| k == "v").map(|(_, v)| v.to_string()).unwrap_or_default()
            };
            let id = if id.is_empty() {
                ["embed", "shorts", "live", "v"].iter().find_map(|kind| path.strip_prefix(&format!("/{kind}/")))
                    .and_then(|rest| rest.split('/').next()).filter(|s| yt_id_ok(s)).unwrap_or("").to_string()
            } else { id };
            if !yt_id_ok(&id) { return None; }
            Some(Link { platform: "youtube", page_url: format!("{YT}/watch?v={id}"), id })
        }
        "tiktok" => {
            let id = path.split("/video/").nth(1).and_then(|s| s.split(['/', '?']).next()).filter(|s| s.len() >= 8)?.to_string();
            Some(Link { platform: "tiktok", id, page_url: format!("https://www.tiktok.com{}", path) })
        }
        "instagram" => {
            let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
            if parts.len() < 2 || !["reel", "reels", "p", "tv"].contains(&parts[0]) { return None; }
            let kind = if parts[0] == "reels" { "reel" } else { parts[0] };
            Some(Link { platform: "instagram", id: parts[1].to_string(), page_url: format!("https://www.instagram.com/{kind}/{}/", parts[1]) })
        }
        "facebook" => {
            let is_video = path.contains("/videos/") || path.contains("/watch") || path.contains("/reel/") || path.contains("/share/") || host == "fb.watch";
            if !is_video { return None; }
            let page = format!("https://{host}{path}");
            Some(Link { platform: "facebook", id: page.clone(), page_url: page })
        }
        "vimeo" => {
            let id = path.trim_start_matches("/video/").trim_start_matches('/').split('/').next()?;
            if id.len() < 5 || !id.chars().all(|c| c.is_ascii_digit()) { return None; }
            Some(Link { platform: "vimeo", id: id.to_string(), page_url: format!("https://vimeo.com/{id}") })
        }
        "dailymotion" => {
            let id = if host == "dai.ly" { path.split('/').nth(1) } else { path.split("/video/").nth(1).and_then(|s| s.split(['/', '_']).next()) }?;
            Some(Link { platform: "dailymotion", id: id.to_string(), page_url: format!("https://www.dailymotion.com/video/{id}") })
        }
        _ => None,
    }
}

fn is_allowed_external(raw: &str) -> bool {
    reqwest::Url::parse(raw).ok()
        .filter(|u| u.scheme() == "https")
        .and_then(|u| u.host_str().map(|h| h.to_lowercase()))
        .map(|h| platform_of(h.trim_start_matches("www.").trim_start_matches("m.")).is_some())
        .unwrap_or(false)
}

// ── Windows media control (SMTC) ───────────────────────────────────────────

const SMTC_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false
$Action = '__ACTION__'
$Hint = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__HINT__'))
function Emit($o) { [Console]::Out.WriteLine(($o | ConvertTo-Json -Compress)) }
function Norm([string]$t) { if (-not $t) { return '' }; return ($t.ToLowerInvariant() -replace '[^\p{L}\p{N}]', '') }
try {
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -match '^IAsyncOperation.1$'
  } | Select-Object -First 1
  function Await($op, [Type]$type) {
    $t = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
    if (-not $t.Wait(4000)) { throw 'media API timeout' }
    return $t.Result
  }
  $M = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime]
  $P = [Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties, Windows.Media.Control, ContentType = WindowsRuntime]
  $mgr = Await ($M::RequestAsync()) $M
  $cur = $mgr.GetCurrentSession()
  $curApp = if ($cur) { $cur.SourceAppUserModelId } else { '' }
  $hint = Norm $Hint
  function TitleOf($s) { try { return [string](Await ($s.TryGetMediaPropertiesAsync()) $P).Title } catch { return '' } }
  $all = @()
  foreach ($s in $mgr.GetSessions()) {
    $title = TitleOf $s
    $n = Norm $title
    $all += [pscustomobject]@{
      s = $s; app = $s.SourceAppUserModelId; title = $title
      status = [string]$s.GetPlaybackInfo().PlaybackStatus
      current = ($s.SourceAppUserModelId -eq $curApp)
      hinted = ($hint.Length -ge 4 -and $n.Length -ge 4 -and ($n.Contains($hint) -or $hint.Contains($n)))
    }
  }
  function Pick($rows) { foreach ($r in $rows) { if ($r) { return $r } }; return $null }
  $playing = @($all | Where-Object { $_.status -eq 'Playing' })
  $paused = @($all | Where-Object { $_.status -eq 'Paused' })
  if ($Action -eq 'quiet') {
    $n = 0
    foreach ($r in $playing) { if (Await ($r.s.TryPauseAsync()) ([bool])) { $n++ } }
    Emit @{ ok = $true; action = $Action; paused = $n }
    exit 0
  }
  if (-not $all.Count) { Emit @{ ok = $false; action = $Action; reason = 'none' }; exit 0 }
  $target = $null
  if ($Action -eq 'pause') {
    $target = Pick @(($playing | Where-Object hinted | Select-Object -First 1), ($playing | Where-Object current | Select-Object -First 1), ($playing | Select-Object -First 1))
    if (-not $target) { Emit @{ ok = $true; action = $Action; already = 'paused' }; exit 0 }
    $done = Await ($target.s.TryPauseAsync()) ([bool])
  } elseif ($Action -eq 'resume') {
    if ($playing.Count) { $r = $playing[0]; Emit @{ ok = $true; action = $Action; already = 'playing'; title = $r.title; app = $r.app }; exit 0 }
    $target = Pick @(($paused | Where-Object hinted | Select-Object -First 1), ($paused | Where-Object current | Select-Object -First 1), ($paused | Select-Object -First 1))
    if (-not $target) { Emit @{ ok = $false; action = $Action; reason = 'none' }; exit 0 }
    $done = Await ($target.s.TryPlayAsync()) ([bool])
  } else {
    $target = Pick @(($all | Where-Object hinted | Select-Object -First 1), ($playing | Select-Object -First 1), ($all | Where-Object current | Select-Object -First 1), $all[0])
    $before = $target.title
    if ($Action -eq 'next') { $done = Await ($target.s.TrySkipNextAsync()) ([bool]) } else { $done = Await ($target.s.TrySkipPreviousAsync()) ([bool]) }
    for ($i = 0; $i -lt 12 -and $done; $i++) {
      Start-Sleep -Milliseconds 250
      $now = TitleOf $target.s
      if ($now -and $now -ne $before) { $target.title = $now; break }
    }
  }
  Emit @{ ok = [bool]$done; action = $Action; title = $target.title; app = $target.app }
} catch {
  Emit @{ ok = $false; action = $Action; reason = 'error'; error = [string]$_.Exception.Message }
}
"#;

fn utf16le_base64(text: &str) -> String {
    use base64::Engine;
    let mut bytes = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        bytes.push((unit & 0xff) as u8);
        bytes.push((unit >> 8) as u8);
    }
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn run_media_control(action: &str, hint: &str) -> Value {
    use base64::Engine;
    if !["pause", "resume", "next", "previous", "quiet"].contains(&action) {
        return json!({ "ok": false, "action": action, "reason": "error", "error": format!("Unknown media action \"{action}\"") });
    }
    if !cfg!(windows) { return json!({ "ok": false, "action": action, "reason": "unsupported" }); }
    let hint64 = base64::engine::general_purpose::STANDARD.encode(hint.chars().take(200).collect::<String>());
    let script = SMTC_SCRIPT.replace("__ACTION__", action).replace("__HINT__", &hint64);
    let mut cmd = util::hidden("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &utf16le_base64(&script)]);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return json!({ "ok": false, "action": action, "reason": "error", "error": e.to_string() }),
    };
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if started.elapsed().as_millis() as u64 > CONTROL_TIMEOUT_MS {
                    let _ = child.kill();
                    return json!({ "ok": false, "action": action, "reason": "timeout" });
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => return json!({ "ok": false, "action": action, "reason": "error", "error": e.to_string() }),
        }
    }
    let out = child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let line = out.lines().map(|l| l.trim_start_matches('\u{feff}').trim()).filter(|l| !l.is_empty()).last().unwrap_or("");
    serde_json::from_str(line).unwrap_or_else(|_| json!({ "ok": false, "action": action, "reason": "error", "error": "no answer from media control" }))
}

// ── browser state ──────────────────────────────────────────────────────────

fn last_state() -> &'static std::sync::Mutex<Option<(String, Vec<Item>)>> {
    static LAST: std::sync::OnceLock<std::sync::Mutex<Option<(String, Vec<Item>)>>> = std::sync::OnceLock::new();
    LAST.get_or_init(|| std::sync::Mutex::new(None))
}

fn brief(item: &Item) -> Value {
    json!({
        "title": item.title,
        "channel": item.channel,
        "platform": "YouTube",
        "duration": item.duration,
        "published": item.published,
        "live": item.live,
    })
}

async fn play(args: Map<String, Value>) -> Value {
    if crate::facelock::is_enabled_locked() {
        return json!({ "ok": false, "code": "LOCKED", "error": "Fonix is locked right now." });
    }
    let query = clean(args.get("query").and_then(|v| v.as_str()).unwrap_or(""), 200);
    let mode = if args.get("mode").and_then(|v| v.as_str()) == Some("latest") { "latest" } else { "play" };
    let url = args.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();

    let item: Item;
    let list: Vec<Item>;
    if !url.is_empty() {
        let Some(link) = parse_link(&url) else {
            return json!({ "ok": false, "code": "UNSUPPORTED_LINK", "error": "This link is not a video link Fonix can play (YouTube, TikTok, Instagram, Facebook, Vimeo, Dailymotion)." });
        };
        if link.platform == "youtube" {
            item = Item {
                id: link.id.clone(), title: "YouTube video".into(), channel: String::new(),
                duration: String::new(), duration_sec: 0, views: String::new(), published: String::new(),
                live: false, verified: false, artist: false,
            };
            list = Vec::new();
        } else {
            item = Item {
                id: link.id.clone(), title: format!("{} video", link.platform), channel: String::new(),
                duration: String::new(), duration_sec: 0, views: String::new(), published: String::new(),
                live: false, verified: false, artist: false,
            };
            list = Vec::new();
        }
        let quiet = run_media_control("quiet", "");
        let _ = quiet;
        if !util::open_url(&link.page_url) {
            return json!({ "ok": false, "code": "BROWSER_FAILED", "error": "The browser did not open." });
        }
        *last_state().lock().unwrap_or_else(|e| e.into_inner()) = Some((item.title.clone(), vec![item.clone()]));
        return json!({ "ok": true, "mode": mode, "query": if query.is_empty() { item.title.clone() } else { query }, "notice": "", "playing": brief(&item), "list": [] });
    }

    if query.is_empty() {
        return json!({ "ok": false, "code": "EMPTY_QUERY", "error": "Tell me what to play — a song, a video, or a person or topic." });
    }

    let results = match youtube_search(&query, "").await {
        Ok(r) => r,
        Err(e) => return json!({ "ok": false, "code": "SEARCH_FAILED", "error": format!("Could not reach YouTube right now ({e}). Check the internet connection.") }),
    };
    if results.is_empty() {
        return json!({ "ok": false, "code": "NOT_FOUND", "error": format!("No video found for \"{query}\".") });
    }
    let ranked = rank_for_play(&query, &results);
    let best = ranked[0].clone();
    let page = format!("{YT}/watch?v={}", best.id);
    if !is_allowed_external(&page) {
        return json!({ "ok": false, "code": "UNSUPPORTED_LINK", "error": "This video link cannot be opened." });
    }
    let _ = run_media_control("quiet", "");
    if !util::open_url(&page) {
        return json!({ "ok": false, "code": "BROWSER_FAILED", "error": "The browser did not open." });
    }
    list = ranked.iter().take(MAX_ITEMS).cloned().collect();
    *last_state().lock().unwrap_or_else(|e| e.into_inner()) = Some((best.title.clone(), list.clone()));
    json!({
        "ok": true,
        "mode": mode,
        "query": query,
        "notice": "",
        "playing": brief(&best),
        "list": if mode == "latest" { list.iter().enumerate().take(7).map(|(i, it)| {
            let mut v = brief(it);
            v["n"] = json!(i + 1);
            v
        }).collect::<Vec<_>>() } else { Vec::new() },
    })
}

async fn control(args: Map<String, Value>) -> Value {
    let mut action = args.get("action").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    if action == "close" || action == "stop" { action = "pause".into(); }
    if action == "pick" {
        if crate::facelock::is_enabled_locked() {
            return json!({ "ok": false, "code": "LOCKED", "error": "Fonix is locked right now." });
        }
        let n = args.get("number").and_then(|v| v.as_f64()).unwrap_or(0.0).floor() as usize;
        let last = last_state().lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some((_, items)) = last else {
            return json!({ "ok": false, "code": "NO_LIST", "error": "Nothing was searched yet." });
        };
        let Some(item) = n.checked_sub(1).and_then(|i| items.get(i)) else {
            return json!({ "ok": false, "code": "NO_LIST", "error": format!("There is no number {n} in the last list.") });
        };
        let page = format!("{YT}/watch?v={}", item.id);
        if !util::open_url(&page) {
            return json!({ "ok": false, "code": "BROWSER_FAILED", "error": "The browser did not open." });
        }
        let (title, playing) = (item.title.clone(), brief(item));
        *last_state().lock().unwrap_or_else(|e| e.into_inner()) = Some((title, items));
        return json!({ "ok": true, "result": "Opened it in their browser.", "playing": playing });
    }
    if !["pause", "resume", "next", "previous"].contains(&action.as_str()) {
        return json!({ "ok": false, "code": "BAD_ACTION", "error": format!("Unknown action \"{action}\".") });
    }
    let hint = last_state().lock().unwrap_or_else(|e| e.into_inner()).clone().map(|(t, _)| t).unwrap_or_default();
    let reply = run_media_control(&action, &hint);
    if reply.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return match reply.get("reason").and_then(|v| v.as_str()) {
            Some("none") => json!({ "ok": false, "code": "NOTHING_PLAYING", "error": "Nothing is playing in the browser right now." }),
            Some("unsupported") => json!({ "ok": false, "code": "UNSUPPORTED", "error": "Media control works on Windows only." }),
            _ => json!({ "ok": false, "code": "CONTROL_FAILED", "error": "The browser did not take the command. They can use the play/pause button there." }),
        };
    }
    let already = reply.get("already").and_then(|v| v.as_str()).unwrap_or("");
    let title = reply.get("title").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let result = match already {
        "paused" => "It was already paused.",
        "playing" => "It is already playing.",
        _ => match action.as_str() {
            "pause" => "Paused.",
            "resume" => "Playing again.",
            "next" => "Skipped to the next video.",
            _ => "Went back.",
        },
    };
    let mut out = json!({ "ok": true, "result": result });
    if !title.is_empty() && action != "pause" {
        out["playing"] = json!({ "title": title.chars().take(200).collect::<String>() });
    }
    out
}

pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let obj = util::arg_obj(args).cloned().unwrap_or_default();
    match channel {
        "media:play" => Some(Ok(play(obj).await)),
        "media:control" => Some(Ok(control(obj).await)),
        _ => None,
    }
}

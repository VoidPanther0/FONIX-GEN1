//! Visual memory — port of `Stonic/services/visual-memory/*` and
//! `Stonic/main/ipc/visual-memory-handlers.js`.
//!
//! Two separate stores, exactly as in Electron:
//!
//! * Photos + their notes live inside the account's memory folder
//!   (`…\Memory\<account>\photo-memory\`), so the AI can recall them like any
//!   other note.
//! * Face numbers live **outside** the memory folder, in
//!   `%APPDATA%\Fonix_Gen1\Faces\<account>.json`, because anything under the
//!   memory folder is readable by the model. They are never uploaded and have
//!   no relation to Face Lock.
//!
//! Image resizing/EXIF rotation uses Windows' own `System.Drawing` through
//! PowerShell (no extra crates), which also strips EXIF/GPS by re-encoding.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const DIM: usize = 128;
const MAX_PEOPLE: usize = 24;
const MAX_TEMPLATES: usize = 12;
const MATCH_THRESHOLD: f64 = 0.5;
const UNKNOWN_BELOW: f64 = 0.3;
const MAX_FRAMES: usize = 4;
const MAX_FACES_PER_FRAME: usize = 4;
const MAX_INPUT_BYTES: usize = 40 * 1024 * 1024;
const MEMORY_MAX_SIDE: u32 = 1600;
const MEMORY_QUALITY: u32 = 85;
const THUMB_SIDE: u32 = 360;
const THUMB_QUALITY: u32 = 78;
const FACE_PHOTO_SIDE: u32 = 1024;

// ── small text helpers ──────────────────────────────────────────────────────

fn clean(value: &str, max: usize) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if (c as u32) < 0x20 && c != '\n' && c != '\t' { out.push(' '); }
        else if c == '\u{7f}' { out.push(' '); }
        else { out.push(c); }
        if out.chars().count() >= max * 2 { break; }
    }
    let joined = out.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(max).collect()
}

fn one_line(value: &str, max: usize) -> String { clean(value, max) }

/// Keeps line breaks (story / note body) but drops control characters and
/// collapses runs of blank lines, like the Electron `clean(...)` did.
fn multiline(value: &str, max: usize) -> String {
    let mut out = String::new();
    for c in value.replace("\r\n", "\n").replace('\r', "\n").chars() {
        if c == '\n' || c == '\t' { out.push(c); }
        else if (c as u32) < 0x20 || c as u32 == 0x7f { out.push(' '); }
        else { out.push(c); }
        if out.chars().count() >= max * 2 { break; }
    }
    let text = out.replace(' ', " ");
    let text = text.split('\n').map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    let text = text.chars().take(max).collect::<String>();
    text.trim().to_string()
}

fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in title.chars() {
        let c = match c { '’' | '‘' | '\'' | '`' => continue, _ => c };
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= 48 { break; }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "photo".into() } else { out }
}

fn today() -> String {
    util::now_iso().split('T').next().unwrap_or("").to_string()
}

fn mtime_ms(path: &Path) -> i64 {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn date_from_name(rel: &str) -> i64 {
    // 2026-11-23-… → midnight (UTC is close enough for a display date).
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let parts: Vec<&str> = name.split('-').collect();
    if parts.len() < 3 { return 0; }
    let (Ok(y), Ok(m), Ok(d)) = (parts[0].parse::<i64>(), parts[1].parse::<i64>(), parts[2].parse::<i64>()) else { return 0 };
    if !(1970..=3000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) { return 0; }
    // days since epoch (civil algorithm)
    let yy = if m <= 2 { y - 1 } else { y };
    let era = if yy >= 0 { yy } else { yy - 399 } / 400;
    let yoe = (yy - era * 400) as i64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    days * 86_400_000
}

// ── note parsing ────────────────────────────────────────────────────────────

struct NoteMeta {
    name: String,
    description: String,
    image: String,
    body: String,
}

fn unquote(value: &str) -> String {
    let s = value.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        if let Ok(v) = serde_json::from_str::<String>(s) { return v; }
    }
    s.trim_matches('"').trim_matches('\'').to_string()
}

fn parse_note(raw: &str) -> NoteMeta {
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim_start_matches('\u{feff}');
    let mut name = String::new();
    let mut description = String::new();
    let mut image = String::new();
    let mut body = text.to_string();
    if let Some(rest) = text.strip_prefix("---") {
        let rest = rest.trim_start_matches(['\n', '\r']);
        if let Some(end) = rest.find("\n---") {
            let block = &rest[..end];
            let consumed = text.len() - rest.len() + end + 4;
            body = text[consumed..].trim_start_matches(['\n', '\r']).to_string();
            for line in block.lines() {
                if line.starts_with([' ', '\t']) { continue; }
                let Some(colon) = line.find(':') else { continue };
                let key = line[..colon].trim().to_lowercase();
                let value = unquote(&line[colon + 1..]);
                match key.as_str() {
                    "name" => name = value,
                    "description" => description = value,
                    "image" => image = value,
                    _ => {}
                }
            }
        }
    }
    if description.is_empty() {
        description = body.lines()
            .map(|l| l.trim_start_matches(['#', '>', '*', '-', ' ']).trim())
            .find(|l| !l.is_empty()).unwrap_or("").to_string();
    }
    NoteMeta { name, description, image, body }
}

fn valid_image_name(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    name.len() <= 155
        && name.chars().next().map(|c| c.is_ascii_alphanumeric()).unwrap_or(false)
        && !name.contains('/') && !name.contains('\\')
        && (lowered.ends_with(".jpg") || lowered.ends_with(".jpeg") || lowered.ends_with(".png") || lowered.ends_with(".webp"))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
    let tmp = path.with_file_name(format!(".tmp-{}-{}", std::process::id(), util::now_ms()));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => { let _ = std::fs::remove_file(&tmp); Err(e) }
    }
}

// ── image pipeline (System.Drawing) ─────────────────────────────────────────

fn ps_quote(path: &Path) -> String { path.to_string_lossy().replace('\'', "''") }

fn temp_path(ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!("fonix-photo-{}-{}.{}", std::process::id(), util::now_ms(), ext))
}

/// Re-encodes any picture Windows can read as a straight (EXIF-rotated) JPEG,
/// at most `max_side` pixels. Returns `None` when the bytes are not a picture.
fn encode_jpeg(bytes: &[u8], max_side: u32, quality: u32) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT_BYTES { return None; }
    let ext = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "png" }
        else if bytes.starts_with(&[0xff, 0xd8, 0xff]) { "jpg" }
        else if bytes.starts_with(b"GIF8") { "gif" }
        else if bytes.starts_with(b"BM") { "bmp" }
        else { "img" };
    let input = temp_path(ext);
    let output = temp_path("jpg");
    if std::fs::write(&input, bytes).is_err() { return None; }
    let script = format!(
        "Add-Type -AssemblyName System.Drawing; \
         $src=[System.Drawing.Image]::FromFile('{inp}'); \
         try {{ \
           $o=1; try {{ $p=$src.GetPropertyItem(274); $o=[BitConverter]::ToUInt16($p.Value,0) }} catch {{ $o=1 }}; \
           switch ($o) {{ \
             2 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::RotateNoneFlipX) }} \
             3 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::Rotate180FlipNone) }} \
             4 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::RotateNoneFlipY) }} \
             5 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::Rotate90FlipX) }} \
             6 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::Rotate90FlipNone) }} \
             7 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::Rotate270FlipX) }} \
             8 {{ $src.RotateFlip([System.Drawing.RotateFlipType]::Rotate270FlipNone) }} \
           }}; \
           $w=$src.Width; $h=$src.Height; $max={max}; \
           if ($w -gt $max -or $h -gt $max) {{ \
             if ($w -ge $h) {{ $nw=$max; $nh=[int][Math]::Round($h*($max/$w)) }} else {{ $nh=$max; $nw=[int][Math]::Round($w*($max/$h)) }} \
           }} else {{ $nw=$w; $nh=$h }}; \
           $bmp=New-Object System.Drawing.Bitmap($nw,$nh); \
           $g=[System.Drawing.Graphics]::FromImage($bmp); \
           $g.InterpolationMode=[System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic; \
           $g.DrawImage($src,0,0,$nw,$nh); \
           $codec=[System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object {{ $_.MimeType -eq 'image/jpeg' }}; \
           $params=New-Object System.Drawing.Imaging.EncoderParameters(1); \
           $params.Param[0]=New-Object System.Drawing.Imaging.EncoderParameter([System.Drawing.Imaging.Encoder]::Quality,[long]{quality}); \
           $bmp.Save('{out}', $codec, $params); \
           $g.Dispose(); $bmp.Dispose() \
         }} finally {{ $src.Dispose() }}",
        inp = ps_quote(&input), out = ps_quote(&output), max = max_side, quality = quality
    );
    let ok = util::powershell(&script, None, false).is_some();
    let data = if ok { std::fs::read(&output).ok() } else { None };
    let _ = std::fs::remove_file(&input);
    let _ = std::fs::remove_file(&output);
    match data {
        Some(d) if d.starts_with(&[0xff, 0xd8]) => Some(d),
        _ => None,
    }
}

/// Re-encodes arbitrary picture bytes as a `data:image/jpeg;base64,…` URL.
/// Used by awareness screenshots (same Windows pipeline as photo memories).
pub fn jpeg_data_url(bytes: &[u8], max_side: u32, quality: u32) -> Option<String> {
    let jpeg = encode_jpeg(bytes, max_side, quality)?;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

fn thumbnail_data_url(path: &Path, side: u32) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > MAX_INPUT_BYTES { return None; }
    let side = side.clamp(64, 1600);
    let jpeg = encode_jpeg(&bytes, side, THUMB_QUALITY)?;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

fn clipboard_png() -> Option<Vec<u8>> {
    let out = temp_path("png");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; \
         $img=[System.Windows.Forms.Clipboard]::GetImage(); \
         if ($img -ne $null) {{ $img.Save('{}',[System.Drawing.Imaging.ImageFormat]::Png); $img.Dispose(); 'ok' }}",
        ps_quote(&out)
    );
    let said = util::powershell(&script, None, true).unwrap_or_default();
    let data = std::fs::read(&out).ok();
    let _ = std::fs::remove_file(&out);
    if said.contains("ok") { data } else { None }
}

fn bytes_from_data_url(data: &str) -> Option<Vec<u8>> {
    let text = data.trim();
    if text.is_empty() { return None; }
    let b64 = if text.starts_with("data:") { text.split_once(',')?.1 } else { text };
    let compact: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() < 8 || !compact.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')) { return None; }
    base64::engine::general_purpose::STANDARD.decode(compact).ok().filter(|b| !b.is_empty())
}

// ── photo memory ────────────────────────────────────────────────────────────

fn photo_dir() -> Option<PathBuf> { crate::file_memory::photo_dir() }

fn note_rel(path: &str) -> String {
    let value = path.replace('\\', "/");
    value.trim_start_matches("/memories/").trim_start_matches("memories/").trim_start_matches('/').to_string()
}

fn check_photo_rel(path: &str) -> Result<String, String> {
    let rel = note_rel(path);
    if !rel.starts_with("photo-memory/") || !rel.ends_with(".md") || rel.contains("..") || rel.contains(':') {
        return Err("That is not a photo memory.".into());
    }
    let base = rel.trim_end_matches(".md");
    let name = base.rsplit('/').next().unwrap_or("");
    if name.is_empty() || !name.chars().next().map(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).unwrap_or(false) {
        return Err("That is not a photo memory.".into());
    }
    Ok(rel)
}

fn image_of(note: &NoteMeta) -> Option<String> {
    if !valid_image_name(&note.image) { return None; }
    Some(format!("photo-memory/{}", note.image))
}

struct PhotoEntry { rel: String, title: String, description: String, image: String, updated: i64 }

fn scan_photos(dir: &Path) -> Vec<PhotoEntry> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.to_ascii_lowercase().ends_with(".md") { continue; }
        let Ok(raw) = std::fs::read_to_string(entry.path()) else { continue };
        let note = parse_note(&raw);
        let image = image_of(&note).map(|p| p.trim_start_matches("photo-memory/").to_string()).unwrap_or_default();
        out.push(PhotoEntry {
            rel: format!("photo-memory/{name}"),
            title: if note.name.is_empty() { name.trim_end_matches(".md").to_string() } else { note.name },
            description: note.description,
            image,
            updated: mtime_ms(&entry.path()),
        });
    }
    out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.rel.cmp(&b.rel)));
    out
}

fn free_base(dir: &Path, base: &str) -> Option<String> {
    for n in 1..1000 {
        let candidate = if n == 1 { base.to_string() } else { format!("{base}-{n}") };
        if !dir.join(format!("{candidate}.md")).exists() && !dir.join(format!("{candidate}.jpg")).exists() {
            return Some(candidate);
        }
    }
    None
}

fn describe(title: &str, people: &[String], feeling: &str) -> String {
    let mut head = format!("Photo of {title}");
    if !people.is_empty() { head.push_str(&format!(" with {}", people.join(", "))); }
    if !feeling.is_empty() { head.push_str(&format!(" — {feeling}")); }
    one_line(&head, 300)
}

fn index_line(rel: &str, title: &str, people: &[String], feeling: &str, story: &str) -> String {
    let head = format!("- [{}]({rel})", one_line(title, 90).replace(['[', ']', '(', ')'], ""));
    let suffix = " (photo)";
    let mut hook = [if people.is_empty() { String::new() } else { format!("with {}", people.join(", ")) }, feeling.to_string()]
        .into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" — ");
    if hook.is_empty() && !story.is_empty() {
        hook = story.split(['.', '!', '?']).next().unwrap_or("").trim().to_string();
    }
    let hook = one_line(&hook, 200);
    let room = 150usize.saturating_sub(head.chars().count() + suffix.chars().count() + 3);
    if hook.is_empty() || room < 8 { return format!("{head}{suffix}"); }
    let clipped: String = if hook.chars().count() > room {
        format!("{}…", hook.chars().take(room.saturating_sub(1)).collect::<String>().trim_end())
    } else { hook };
    format!("{head} — {clipped}{suffix}")
}

fn note_text(image: &str, title: &str, story: &str, people: &[String], feeling: &str) -> String {
    let mut lines = vec![
        "---".to_string(),
        format!("name: {}", slugify(title)),
        format!("description: {}", json!(describe(title, people, feeling))),
        format!("image: {image}"),
        "metadata:".to_string(),
        "  type: user".to_string(),
        "  node_type: memory".to_string(),
        format!("  modified: {}", util::now_iso()),
        "---".to_string(),
        String::new(),
        format!("Photo memory, saved {}. The picture is `{image}` in this same folder.", util::now_iso().split('T').next().unwrap_or("")),
        String::new(),
        format!("- What: {title}"),
    ];
    if !people.is_empty() { lines.push(format!("- Who: {}", people.join(", "))); }
    if !feeling.is_empty() { lines.push(format!("- Feeling: {feeling}")); }
    if !story.is_empty() { lines.push(String::new()); lines.push(story.to_string()); }
    lines.join("\n") + "\n"
}

fn save_photo(
    bytes: &[u8], title: &str, story: &str, people: &[String], feeling: &str,
) -> Value {
    let Some(dir) = photo_dir() else {
        return json!({ "ok": false, "text": "Memory is not available until they sign in to Fonix." });
    };
    let title = one_line(title, 90);
    if title.is_empty() { return json!({ "ok": false, "text": "A photo memory needs a short title (what it is)." }); }
    if bytes.len() > MAX_INPUT_BYTES { return json!({ "ok": false, "text": "That picture is too large to keep (over 40 MB)." }); }
    let Some(jpeg) = encode_jpeg(bytes, MEMORY_MAX_SIDE, MEMORY_QUALITY) else {
        return json!({ "ok": false, "text": "That picture could not be read. JPG and PNG pictures work." });
    };
    let base = format!("{}-{}", today(), slugify(&title));
    let Some(base) = free_base(&dir, &base) else {
        return json!({ "ok": false, "text": "Too many photos with that name today. Give it a different title." });
    };
    let image_name = format!("{base}.jpg");
    let jpg = dir.join(&image_name);
    let md = dir.join(format!("{base}.md"));
    if write_atomic(&jpg, &jpeg).is_err() {
        return json!({ "ok": false, "text": "The photo memory could not be saved right now. Nothing was changed." });
    }
    if write_atomic(&md, note_text(&image_name, &title, story, people, feeling).as_bytes()).is_err() {
        let _ = std::fs::remove_file(&jpg);
        return json!({ "ok": false, "text": "The photo memory could not be saved right now. Nothing was changed." });
    }
    let rel = format!("photo-memory/{base}.md");
    crate::file_memory::append_photo_index(&index_line(&rel, &title, people, feeling, story));
    json!({
        "ok": true,
        "text": format!("Saved the photo memory \"{title}\" (/memories/{rel})."),
        "path": format!("/memories/{rel}"),
        "image": format!("/memories/photo-memory/{image_name}"),
        "title": title,
    })
}

fn picture_input(image: &Value) -> Result<Vec<u8>, String> {
    let src = image.as_object().cloned().unwrap_or_default();
    if src.get("clipboard").and_then(|v| v.as_bool()) == Some(true) {
        return clipboard_png().ok_or_else(|| "There is no picture on the clipboard. Copy a picture first.".to_string());
    }
    if let Some(path) = src.get("path").and_then(|v| v.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let file = PathBuf::from(path);
        if !file.is_absolute() { return Err("That picture path is not usable.".into()); }
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !["jpg", "jpeg", "png", "webp", "gif", "bmp"].contains(&ext.as_str()) {
            return Err("That file is not a picture Fonix can keep (JPG or PNG).".into());
        }
        if file.to_string_lossy().to_ascii_lowercase().starts_with(&faces_root().to_string_lossy().to_ascii_lowercase()) {
            return Err("That file cannot be used.".into());
        }
        let meta = std::fs::metadata(&file).map_err(|_| "That picture was not found on this PC.".to_string())?;
        if !meta.is_file() { return Err("That is not a picture file.".into()); }
        if meta.len() as usize > MAX_INPUT_BYTES { return Err("That picture is too large to keep (over 40 MB).".into()); }
        return std::fs::read(&file).map_err(|_| "That picture could not be opened.".to_string());
    }
    let data = src.get("data").and_then(|v| v.as_str()).unwrap_or("");
    if data.len() > crate::file_memory::max_image_chars() { return Err("That picture is too large to keep (over 40 MB).".into()); }
    bytes_from_data_url(data).ok_or_else(|| "There was no picture to save.".to_string())
}

fn photos_value() -> Value {
    let Some(dir) = photo_dir() else { return json!({ "ok": false, "reason": "signed_out", "photos": [] }); };
    let photos: Vec<Value> = scan_photos(&dir).into_iter().map(|p| {
        let exists = !p.image.is_empty() && dir.join(&p.image).exists();
        json!({
            "path": format!("/memories/{}", p.rel),
            "rel": p.rel,
            "image": format!("photo-memory/{}", p.image),
            "title": p.title,
            "description": p.description,
            "updatedAt": p.updated,
            "createdAt": if date_from_name(&p.rel) > 0 { date_from_name(&p.rel) } else { p.updated },
            "missing": !exists,
        })
    }).collect();
    json!({ "ok": true, "photos": photos })
}

fn thumb_value(path: &str, side: Option<u32>) -> Value {
    let Some(dir) = photo_dir() else { return json!({ "ok": false, "text": "Memory is not available." }); };
    let Ok(rel) = check_photo_rel(path) else { return json!({ "ok": false, "text": "That is not a photo memory." }); };
    let target = dir.join(rel.trim_start_matches("photo-memory/"));
    let Ok(raw) = std::fs::read_to_string(&target) else { return json!({ "ok": false, "text": "This photo memory is gone." }); };
    let note = parse_note(&raw);
    let Some(image_rel) = image_of(&note) else { return json!({ "ok": false, "text": "This memory has no picture." }); };
    let image = dir.join(image_rel.trim_start_matches("photo-memory/"));
    match thumbnail_data_url(&image, side.unwrap_or(THUMB_SIDE)) {
        Some(data) => json!({ "ok": true, "dataUrl": data }),
        None => json!({ "ok": false, "text": "The picture could not be read." }),
    }
}

fn open_value(path: &str) -> Value {
    let Some(dir) = photo_dir() else { return json!({ "ok": false, "text": "Memory is not available." }); };
    let Ok(rel) = check_photo_rel(path) else { return json!({ "ok": false, "text": "That is not a photo memory." }); };
    let target = dir.join(rel.trim_start_matches("photo-memory/"));
    let Ok(raw) = std::fs::read_to_string(&target) else { return json!({ "ok": false, "text": "This photo memory is gone." }); };
    let note = parse_note(&raw);
    let mut data_url = String::new();
    if let Some(image_rel) = image_of(&note) {
        let image = dir.join(image_rel.trim_start_matches("photo-memory/"));
        if image.exists() { data_url = thumbnail_data_url(&image, 1600).unwrap_or_default(); }
    }
    json!({
        "ok": true,
        "path": format!("/memories/{rel}"),
        "title": note.name,
        "description": note.description,
        "body": note.body.trim_start_matches('\n'),
        "dataUrl": data_url,
        "missing": data_url.is_empty(),
    })
}

fn update_value(path: &str, description: Option<&str>, body: Option<&str>) -> Value {
    let Some(dir) = photo_dir() else { return json!({ "ok": false, "text": "Memory is not available." }); };
    let Ok(rel) = check_photo_rel(path) else { return json!({ "ok": false, "text": "That is not a photo memory." }); };
    let target = dir.join(rel.trim_start_matches("photo-memory/"));
    let Ok(raw) = std::fs::read_to_string(&target) else { return json!({ "ok": false, "text": "This photo memory is gone." }); };
    let note = parse_note(&raw);
    let mut next = raw.clone();
    if let Some(desc) = description {
        let desc = one_line(desc, 300);
        let head_end = raw.find("\n---").map(|i| i + 4).unwrap_or(0);
        if head_end == 0 { return json!({ "ok": false, "text": "This photo memory has no header and cannot be edited here." }); }
        let head = &raw[..head_end];
        let replaced = if let Some(at) = head.find("\ndescription:") {
            let start = at + 1;
            let end = head[start..].find('\n').map(|i| start + i).unwrap_or(head.len());
            format!("{}description: {}{}", &head[..start], json!(desc), &head[end..])
        } else {
            head.replace("\nmetadata:", &format!("\ndescription: {}\nmetadata:", json!(desc)))
        };
        next = format!("{replaced}{}", &raw[head_end..]);
        let title = note.body.lines().find_map(|l| l.strip_prefix("- What:")).unwrap_or(note.name.as_str()).trim().to_string();
        let hook = {
            let mut h = one_line(&desc, 300);
            if let Some(rest) = h.strip_prefix("Photo of ") { h = rest.to_string(); }
            if !title.is_empty() && h.to_ascii_lowercase().starts_with(&title.to_ascii_lowercase()) {
                let rest = h[title.len()..].to_string();
                if rest.is_empty() || rest.starts_with([' ', ',', '.', ':', ';', '—', '-']) {
                    h = rest.trim_start_matches([' ', ',', '.', ':', ';', '—', '-']).to_string();
                }
            }
            h
        };
        crate::file_memory::remove_photo_pointers(&rel);
        crate::file_memory::append_photo_index(&index_line(&rel, &title, &[], &hook, ""));
    }
    if let Some(body) = body {
        let body = multiline(body, 12_000);
        let head_end = next.find("\n---").map(|i| i + 4).unwrap_or(0);
        let head = &next[..head_end];
        next = format!("{head}\n\n{}\n", body.trim_start_matches('\n'));
    }
    if write_atomic(&target, next.as_bytes()).is_err() { return json!({ "ok": false, "text": "It was not saved." }); }
    json!({ "ok": true, "text": "Saved." })
}

fn forget_value(path: &str) -> Value {
    let Some(dir) = photo_dir() else { return json!({ "ok": false, "text": "Memory is not available." }); };
    let Ok(rel) = check_photo_rel(path) else { return json!({ "ok": false, "text": "That is not a photo memory." }); };
    let target = dir.join(rel.trim_start_matches("photo-memory/"));
    let image = std::fs::read_to_string(&target).ok().and_then(|raw| image_of(&parse_note(&raw)));
    let same = target.with_extension("jpg");
    let _ = std::fs::remove_file(&target);
    let _ = std::fs::remove_file(&same);
    if let Some(image) = image { let _ = std::fs::remove_file(dir.join(image.trim_start_matches("photo-memory/"))); }
    crate::file_memory::remove_photo_pointers(&rel);
    json!({ "ok": true, "text": "Forgotten." })
}

// ── faces ───────────────────────────────────────────────────────────────────

fn faces_root() -> PathBuf { util::app_data().join("Fonix_Gen1").join("Faces") }

fn owner() -> String {
    let owner = crate::file_memory::owner();
    if owner.len() <= 80 && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { owner } else { String::new() }
}

fn face_file() -> Option<PathBuf> {
    let owner = owner();
    if owner.is_empty() { None } else { Some(faces_root().join(format!("{owner}.json"))) }
}

fn face_photo_path(id: &str) -> Option<PathBuf> {
    let owner = owner();
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    if owner.is_empty() || safe.is_empty() { None } else { Some(faces_root().join(format!("{owner}-{safe}.jpg"))) }
}

#[derive(Clone)]
struct Person {
    id: String,
    name: String,
    relation: String,
    templates: Vec<Vec<f64>>,
    photo: bool,
    memory: String,
    created: i64,
    updated: i64,
}

fn normalize(raw: &Value) -> Option<Vec<f64>> {
    let arr = raw.as_array()?;
    if arr.len() != DIM { return None; }
    let mut out = Vec::with_capacity(DIM);
    let mut sum = 0.0f64;
    for v in arr {
        let n = v.as_f64()?;
        if !n.is_finite() { return None; }
        out.push(n);
        sum += n * n;
    }
    let norm = sum.sqrt();
    if !(norm > 1e-6) { return None; }
    for v in out.iter_mut() { *v /= norm; }
    Some(out)
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

fn read_people() -> Vec<Person> {
    let Some(file) = face_file() else { return Vec::new(); };
    let raw = util::json_read(&file, Value::Null);
    let mut people = Vec::new();
    if let Some(list) = raw.get("people").and_then(|v| v.as_array()) {
        for item in list {
            let templates: Vec<Vec<f64>> = item.get("templates").and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(normalize).take(MAX_TEMPLATES).collect()).unwrap_or_default();
            if templates.is_empty() { continue; }
            let id: String = item.get("id").and_then(|v| v.as_str()).unwrap_or("")
                .chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
            if id.is_empty() { continue; }
            let memory = item.get("memory").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let memory = if memory.starts_with("photo-memory/") && memory.ends_with(".md") && !memory.contains("..") { memory } else { String::new() };
            people.push(Person {
                name: one_line(item.get("name").and_then(|v| v.as_str()).unwrap_or(""), 60),
                relation: {
                    let r = one_line(item.get("relation").and_then(|v| v.as_str()).unwrap_or(""), 60);
                    if r.is_empty() { if id == "self" { "self".into() } else { "other".into() } } else { r }
                },
                photo: item.get("photo").and_then(|v| v.as_bool()).unwrap_or(false),
                memory,
                created: item.get("createdAt").and_then(|v| v.as_i64()).unwrap_or(0),
                updated: item.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0),
                id, templates,
            });
            if people.len() >= MAX_PEOPLE { break; }
        }
    }
    people
}

fn write_people(people: &[Person]) -> bool {
    let Some(file) = face_file() else { return false; };
    if people.is_empty() {
        let _ = std::fs::remove_file(&file);
        return true;
    }
    let list: Vec<Value> = people.iter().map(|p| json!({
        "id": p.id, "name": p.name, "relation": p.relation,
        "templates": p.templates, "photo": p.photo, "memory": p.memory,
        "createdAt": p.created, "updatedAt": p.updated,
    })).collect();
    util::json_write(&file, &json!({
        "version": 1,
        "about": "Fonix face recognition on this PC: numbers from your face photo. Never uploaded. \"Forget my face\" in Memory → Photos deletes it.",
        "people": list,
    }))
}

fn face_status() -> Value {
    if owner().is_empty() { return json!({ "ok": false, "reason": "signed_out", "people": [], "self": null }); }
    let people: Vec<Value> = read_people().iter().map(|p| json!({
        "id": p.id, "name": p.name, "relation": p.relation, "templates": p.templates.len(),
        "photo": p.photo && face_photo_path(&p.id).map(|f| f.exists()).unwrap_or(false),
        "createdAt": p.created, "updatedAt": p.updated,
    })).collect();
    let me = people.iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some("self")).cloned();
    json!({ "ok": true, "people": people, "self": me })
}

fn prepare_templates(raw: &Value) -> Result<Vec<Vec<f64>>, String> {
    let Some(list) = raw.as_array() else { return Err("bad_input".into()); };
    if list.is_empty() || list.len() > MAX_TEMPLATES { return Err("bad_input".into()); }
    let templates: Vec<Vec<f64>> = list.iter().filter_map(normalize).collect();
    if templates.len() != list.len() { return Err("bad_input".into()); }
    for t in templates.iter().skip(1) {
        if cosine(&templates[0], t) < UNKNOWN_BELOW { return Err("incoherent".into()); }
    }
    Ok(templates.into_iter().map(|t| t.into_iter().map(|v| (v * 1e6).round() / 1e6).collect()).collect())
}

fn identify(frames: &Value) -> Value {
    let people = read_people();
    let empty = json!({ "ok": true, "enrolled": !people.is_empty(), "known": [], "unknown": 0, "unclear": 0, "faces": 0 });
    if people.is_empty() { return empty; }
    let Some(frame_list) = frames.as_array() else { return empty; };
    let mut best: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    let mut per_frame: Vec<(usize, usize, usize)> = Vec::new(); // faces, unknown, unclear
    for frame in frame_list.iter().take(MAX_FRAMES) {
        let faces = frame.as_array().cloned().unwrap_or_default();
        let mut row = (0usize, 0usize, 0usize);
        for face in faces.iter().take(MAX_FACES_PER_FRAME) {
            let Some(vec) = face.get("embedding").and_then(normalize) else { continue };
            row.0 += 1;
            let mut top_id = String::new();
            let mut top = -1.0f64;
            for person in &people {
                let mut score = -1.0f64;
                for t in &person.templates { score = score.max(cosine(&vec, t)); }
                if score > top { top = score; top_id = person.id.clone(); }
            }
            if top >= MATCH_THRESHOLD {
                let entry = best.entry(top_id).or_insert(0.0);
                *entry = entry.max(top);
            } else if top < UNKNOWN_BELOW && face.get("clear").and_then(|v| v.as_bool()) == Some(true) {
                row.1 += 1;
            } else {
                row.2 += 1;
            }
        }
        per_frame.push(row);
    }
    let known_total = best.len();
    let mut unknown = 0usize;
    let mut unclear = 0usize;
    let mut faces = 0usize;
    for (count, u, c) in per_frame {
        faces = faces.max(count);
        let room = count.saturating_sub(known_total);
        unknown = unknown.max(u.min(room));
        unclear = unclear.max(c.min(room - u.min(room)));
    }
    let mut known: Vec<Value> = best.into_iter().map(|(id, score)| {
        let person = people.iter().find(|p| p.id == id);
        json!({
            "id": id,
            "name": person.map(|p| p.name.clone()).unwrap_or_default(),
            "relation": person.map(|p| p.relation.clone()).unwrap_or_default(),
            "score": (score * 1000.0).round() / 1000.0,
        })
    }).collect();
    known.sort_by(|a, b| {
        let ar = a.get("relation").and_then(|v| v.as_str()).unwrap_or("");
        let br = b.get("relation").and_then(|v| v.as_str()).unwrap_or("");
        if ar == "self" { return std::cmp::Ordering::Less; }
        if br == "self" { return std::cmp::Ordering::Greater; }
        let as_ = a.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let bs = b.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0);
        bs.partial_cmp(&as_).unwrap_or(std::cmp::Ordering::Equal)
    });
    json!({ "ok": true, "enrolled": true, "known": known, "unknown": unknown, "unclear": unclear, "faces": faces })
}

fn enroll_face(args: &Map<String, Value>) -> Value {
    if owner().is_empty() { return json!({ "ok": false, "reason": "signed_out" }); }
    let templates = match prepare_templates(args.get("templates").unwrap_or(&Value::Null)) {
        Ok(t) => t,
        Err(reason) => return json!({ "ok": false, "reason": reason }),
    };
    let name = one_line(args.get("name").and_then(|v| v.as_str()).unwrap_or(""), 60);
    let photo_bytes = args.get("photo").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
        .and_then(bytes_from_data_url);
    let jpeg = photo_bytes.as_ref().and_then(|b| encode_jpeg(b, FACE_PHOTO_SIDE, MEMORY_QUALITY));
    let Some(photo_path) = face_photo_path("self") else { return json!({ "ok": false, "reason": "signed_out" }); };
    if let Some(jpeg) = &jpeg {
        if write_atomic(&photo_path, jpeg).is_err() { return json!({ "ok": false, "reason": "save_failed" }); }
    }
    let mut people = read_people();
    let before = people.iter().find(|p| p.id == "self").cloned();
    people.retain(|p| p.id != "self");
    let now = util::now_ms_i64();
    people.push(Person {
        id: "self".into(),
        name: name.clone(),
        relation: "self".into(),
        templates,
        photo: jpeg.is_some(),
        memory: String::new(),
        created: before.as_ref().map(|p| p.created).filter(|v| *v > 0).unwrap_or(now),
        updated: now,
    });
    if !write_people(&people) { return json!({ "ok": false, "reason": "save_failed" }); }
    let mut album = false;
    if let Some(bytes) = &photo_bytes {
        let title = if name.is_empty() { "My face".to_string() } else { format!("{name}'s face") };
        let saved = save_photo(bytes, &title, "", &[], "");
        album = saved.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        if let Some(path) = saved.get("path").and_then(|v| v.as_str()) {
            let rel = path.trim_start_matches("/memories/").to_string();
            let mut people = read_people();
            if let Some(me) = people.iter_mut().find(|p| p.id == "self") { me.memory = rel; }
            let _ = write_people(&people);
        }
    }
    json!({ "ok": true, "album": album, "status": face_status() })
}

fn rename_face(name: &str) -> Value {
    let mut people = read_people();
    let Some(person) = people.iter_mut().find(|p| p.id == "self") else {
        return json!({ "ok": false, "reason": "not_found" });
    };
    person.name = one_line(name, 60);
    person.updated = util::now_ms_i64();
    if !write_people(&people) { return json!({ "ok": false, "reason": "save_failed" }); }
    json!({ "ok": true, "status": face_status() })
}

fn forget_face() -> Value {
    let mut people = read_people();
    people.retain(|p| p.id != "self");
    if !write_people(&people) { return json!({ "ok": false, "reason": "save_failed" }); }
    if let Some(photo) = face_photo_path("self") { let _ = std::fs::remove_file(photo); }
    json!({ "ok": true, "status": face_status() })
}

fn face_photo_value(side: Option<u32>) -> Value {
    let Some(path) = face_photo_path("self") else { return json!({ "ok": false, "text": "No face photo." }); };
    if !path.exists() { return json!({ "ok": false, "text": "No face photo." }); }
    match thumbnail_data_url(&path, side.unwrap_or(THUMB_SIDE)) {
        Some(data) => json!({ "ok": true, "dataUrl": data }),
        None => json!({ "ok": false, "text": "The face photo could not be read." }),
    }
}

// ── dispatch ────────────────────────────────────────────────────────────────

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let obj = util::arg_obj(args);
    let get = |key: &str| obj.and_then(|o| o.get(key)).cloned().unwrap_or(Value::Null);
    let text = |key: &str| obj.and_then(|o| o.get(key)).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let side = || obj.and_then(|o| o.get("side")).and_then(|v| v.as_u64()).filter(|n| *n > 0).map(|n| n.min(800) as u32);

    let result = match channel {
        "visual-memory:status" => {
            let photos = photo_dir().map(|d| scan_photos(&d).len()).unwrap_or(0);
            let signed_in = crate::file_memory::store_dir().is_some();
            let status = face_status();
            let me = status.get("self").cloned().filter(|v| !v.is_null());
            json!({
                "ok": signed_in,
                "reason": if signed_in { Value::Null } else { json!("signed_out") },
                "photos": photos,
                "face": match me {
                    Some(v) => json!({ "known": true, "name": v.get("name").cloned().unwrap_or(json!("")), "photo": v.get("photo").cloned().unwrap_or(json!(false)), "since": v.get("createdAt").cloned().unwrap_or(json!(0)) }),
                    None => json!({ "known": false }),
                },
            })
        }
        "visual-memory:photos" => photos_value(),
        "visual-memory:thumb" => thumb_value(&text("path"), side()),
        "visual-memory:open" => open_value(&text("path")),
        "visual-memory:save" => {
            let image = get("image");
            match picture_input(&image) {
                Err(text) => json!({ "ok": false, "text": text }),
                Ok(bytes) => {
                    let people: Vec<String> = match obj.and_then(|o| o.get("people")) {
                        Some(Value::Array(list)) => list.iter().filter_map(|v| v.as_str()).map(|s| one_line(s, 60)).filter(|s| !s.is_empty()).take(12).collect(),
                        Some(Value::String(s)) => s.split(',').map(|p| one_line(p, 60)).filter(|p| !p.is_empty()).take(12).collect(),
                        _ => Vec::new(),
                    };
                    let mut people: Vec<String> = people;
                    people.dedup();
                    let result = save_photo(
                        &bytes,
                        &text("title"),
                        &multiline(obj.and_then(|o| o.get("story")).and_then(|v| v.as_str()).unwrap_or(""), 4000),
                        &people,
                        &one_line(obj.and_then(|o| o.get("feeling")).and_then(|v| v.as_str()).unwrap_or(""), 80),
                    );
                    if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                        util::emit(app, "file-memory:changed", json!({ "op": "create", "path": result.get("path").cloned().unwrap_or(Value::Null) }));
                    }
                    result
                }
            }
        }
        "visual-memory:update" => {
            let result = update_value(
                &text("path"),
                obj.and_then(|o| o.get("description")).and_then(|v| v.as_str()),
                obj.and_then(|o| o.get("body")).and_then(|v| v.as_str()),
            );
            if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                util::emit(app, "file-memory:changed", json!({ "op": "update", "path": text("path") }));
            }
            result
        }
        "visual-memory:forget" => {
            let path = text("path");
            let result = forget_value(&path);
            if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                util::emit(app, "file-memory:changed", json!({ "op": "delete", "path": path }));
            }
            result
        }
        "visual-memory:face-status" => {
            let status = face_status();
            json!({
                "ok": status.get("ok").cloned().unwrap_or(json!(false)),
                "reason": status.get("reason").cloned().unwrap_or(Value::Null),
                "self": status.get("self").cloned().unwrap_or(Value::Null),
            })
        }
        "visual-memory:face-identify" => identify(&get("frames")),
        "visual-memory:face-photo" => face_photo_value(side()),
        "visual-memory:face-enroll" => {
            let result = enroll_face(obj.unwrap_or(&Map::new()));
            if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                let status = face_status();
                util::emit(app, "visual-memory:face-changed", json!({
                    "self": status.get("self").cloned().unwrap_or(Value::Null),
                }));
            }
            result
        }
        "visual-memory:face-rename" => {
            let result = rename_face(&text("name"));
            if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                util::emit(app, "visual-memory:face-changed", json!({ "self": face_status().get("self").cloned().unwrap_or(Value::Null) }));
            }
            result
        }
        "visual-memory:face-forget" => {
            let result = forget_face();
            if result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
                util::emit(app, "visual-memory:face-changed", json!({ "self": Value::Null }));
            }
            result
        }
        _ => return None,
    };
    Some(Ok(result))
}

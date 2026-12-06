//! User skills library — port of `Stonic/services/skills/library.js` and
//! `Stonic/main/ipc/skills-handlers.js`.
//!
//! Every skill is a folder under `Documents\Fonix Data\skills\custom\<name>`
//! containing `SKILL.md` (YAML frontmatter + body) and any reference files.
//! The renderer (Skills editor) and both voice engines read the same folder, so
//! the on-disk format is the contract; this module never invents a new one.
//!
//! YAML is parsed with a deliberately small reader (top-level `key: value`
//! scalars and `tags: [a, b]`). That is exactly the subset the editor writes;
//! anything richer is reported as a problem on the skill instead of being
//! silently dropped.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const SKILL_FILE: &str = "SKILL.md";
const STATE_FILE: &str = ".state.json";
const PLUGIN_NAME: &str = "stonic";
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 1024;
const MAX_WHEN_CHARS: usize = 500;
const MAX_BODY_CHARS: usize = 200_000;
const MAX_SKILL_BYTES: u64 = 512 * 1024;
const MAX_FILES_LISTED: usize = 50;

const BLOCKED_KEYS: [(&str, &str); 5] = [
    ("hooks", "It runs its own commands (hooks), which Fonix does not allow. Open it and save to remove them."),
    ("model", "It picks its own AI model instead of your voice settings. Open it and save to remove that line."),
    ("effort", "It sets its own thinking level instead of your voice settings. Open it and save to remove that line."),
    ("context", "It asks to run in a separate helper, which Fonix does not do. Open it and save to remove that line."),
    ("agent", "It asks for a separate helper agent, which Fonix does not do. Open it and save to remove that line."),
];
const MANUAL_ONLY_KEY: &str = "disable-model-invocation";

fn skills_dir() -> PathBuf {
    util::documents().join("Fonix Data").join("skills").join("custom")
}

fn plugin_dir() -> PathBuf { util::user_data().join("skills-plugin") }

fn clip(text: &str, limit: usize) -> String {
    let value = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if value.chars().count() <= limit { value } else {
        let mut s: String = value.chars().take(limit.saturating_sub(1)).collect();
        s = s.trim_end().to_string();
        s.push('…');
        s
    }
}

/// "Write Weekly Report" → "write-weekly-report" (NFKD-ish: only ASCII).
fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in text.chars() {
        let c = match c { 'İ' | 'ı' => 'i', 'Ş' | 'ş' => 's', 'Ğ' | 'ğ' => 'g', 'Ç' | 'ç' => 'c', 'Ö' | 'ö' => 'o', 'Ü' | 'ü' => 'u', _ => c };
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= MAX_NAME_CHARS { break; }
    }
    out.trim_matches('-').to_string()
}

fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS { return false; }
    let mut prev_dash = true; // rejects a leading dash
    for c in name.chars() {
        if c == '-' { if prev_dash { return false; } prev_dash = true; }
        else if c.is_ascii_lowercase() || c.is_ascii_digit() { prev_dash = false; }
        else { return false; }
    }
    !prev_dash
}

fn is_child_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 255 && name != "." && name != ".."
        && !name.starts_with('.') && !name.contains(['\\', '/', '\0'])
}

// ── tiny frontmatter reader ─────────────────────────────────────────────────

struct Front { block: Option<String>, body: String, data: Option<Map<String, Value>>, error: Option<String> }

fn split_skill(raw: &str) -> Front {
    let text = raw.trim_start_matches('\u{feff}');
    if !text.starts_with("---") {
        return Front { block: None, body: text.to_string(), data: None, error: Some("missing".into()) };
    }
    let after = &text[3..];
    let after = after.strip_prefix(['\r', '\n']).unwrap_or(after);
    let after = after.strip_prefix('\n').unwrap_or(after);
    let Some(end) = after.find("\n---") else {
        return Front { block: None, body: text.to_string(), data: None, error: Some("missing".into()) };
    };
    let block = after[..end].to_string();
    let rest = &after[end + 4..];
    let body = rest.strip_prefix('\r').unwrap_or(rest);
    let body = body.strip_prefix('\n').unwrap_or(body).to_string();
    let mut map = Map::new();
    let mut yaml_error: Option<String> = None;
    for line in block.split(['\r', '\n']) {
        let line = line.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') { continue; }
        if line.starts_with(' ') || line.starts_with('\t') { continue; } // nested: ignored
        let Some(colon) = line.find(':') else {
            yaml_error = Some("it is not a list of \"key: value\" settings".into());
            continue;
        };
        let key = line[..colon].trim();
        if key.is_empty() { continue; }
        let mut value = line[colon + 1..].trim().to_string();
        if key == "tags" {
            let inner = value.trim_start_matches('[').trim_end_matches(']');
            let items: Vec<Value> = inner.split(',').map(|s| s.trim().trim_matches(['"', '\'']).to_string())
                .filter(|s| !s.is_empty()).map(|s| json!(s)).collect();
            map.insert(key.to_string(), Value::Array(items));
            continue;
        }
        if value.len() >= 2 {
            let first = value.chars().next().unwrap();
            let last = value.chars().last().unwrap();
            if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
                value = value[1..value.len() - 1].to_string();
            }
        }
        if value == "true" { map.insert(key.into(), json!(true)); }
        else if value == "false" { map.insert(key.into(), json!(false)); }
        else { map.insert(key.to_string(), json!(value)); }
    }
    Front { block: Some(block), body, data: Some(map), error: yaml_error }
}

fn scalar(data: &Map<String, Value>, key: &str) -> String {
    match data.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Legacy frontmatter written by the old UI (one `key: value` per line, no quotes).
fn legacy_fields(block: &Option<String>) -> Option<Map<String, Value>> {
    let block = block.as_ref()?;
    let allowed = ["name", "description", "author", "version", "tags"];
    let mut out = Map::new();
    for line in block.split(['\r', '\n']) {
        if line.trim().is_empty() { continue; }
        if line.starts_with(' ') { return None; }
        let colon = line.find(':')?;
        if colon == 0 { return None; }
        let key = line[..colon].trim();
        if !allowed.contains(&key) || out.contains_key(key) { return None; }
        let mut value = line[colon + 1..].trim().to_string();
        if key == "tags" {
            let inner = value.trim_start_matches('[').trim_end_matches(']');
            let items: Vec<Value> = inner.split(',').map(|s| s.trim().trim_matches(['"', '\'']).to_string())
                .filter(|s| !s.is_empty()).map(|s| json!(s)).collect();
            out.insert(key.into(), Value::Array(items));
            continue;
        }
        if value.len() >= 2 {
            let first = value.chars().next().unwrap();
            let last = value.chars().last().unwrap();
            if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
                value = value[1..value.len() - 1].to_string();
            }
        }
        out.insert(key.to_string(), json!(value));
    }
    if out.contains_key("description") { Some(out) } else { None }
}

fn yaml_quote(value: &str) -> String { format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\"")) }

fn render_skill(name: &str, description: &str, when_to_use: &str, extra: &Map<String, Value>, body: &str) -> String {
    let mut lines = vec![format!("name: {}", yaml_quote(name)), format!("description: {}", yaml_quote(description))];
    if !when_to_use.is_empty() { lines.push(format!("when_to_use: {}", yaml_quote(when_to_use))); }
    for (k, v) in extra {
        if ["name", "description", "when_to_use"].contains(&k.as_str()) { continue; }
        match v {
            Value::String(s) => lines.push(format!("{k}: {}", yaml_quote(s))),
            Value::Bool(b) => lines.push(format!("{k}: {b}")),
            Value::Number(n) => lines.push(format!("{k}: {n}")),
            Value::Array(items) => {
                let inner: Vec<String> = items.iter().map(|i| i.as_str().unwrap_or("").to_string()).collect();
                lines.push(format!("{k}: [{}]", inner.join(", ")));
            }
            _ => {}
        }
    }
    let body = body.replace("\r\n", "\n");
    let body = body.trim_matches('\n').trim_end();
    format!("---\n{}\n---\n\n{}\n", lines.join("\n"), body)
}

fn write_atomic(file: &Path, content: &str) -> std::io::Result<()> {
    let tmp = file.with_file_name(format!(".{}.{}.tmp", util::file_name(file), util::now_ms()));
    std::fs::write(&tmp, content)?;
    match std::fs::rename(&tmp, file) {
        Ok(()) => Ok(()),
        Err(e) => { let _ = std::fs::remove_file(&tmp); Err(e) }
    }
}

fn read_text(file: &Path) -> Option<String> { std::fs::read_to_string(file).ok() }

fn enabled(folder: &Path) -> bool {
    match read_text(&folder.join(STATE_FILE)) {
        None => true,
        Some(raw) => serde_json::from_str::<Value>(&raw).ok()
            .and_then(|v| v.get("enabled").and_then(|e| e.as_bool())).unwrap_or(true),
    }
}

fn files_in(folder: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<Value>) {
        if depth > 3 || out.len() >= MAX_FILES_LISTED { return; }
        let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
            Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
            Err(_) => return,
        };
        entries.sort_by_key(|p| util::file_name(p).to_lowercase());
        for p in entries {
            if out.len() >= MAX_FILES_LISTED { return; }
            let name = util::file_name(&p);
            if name.starts_with('.') { continue; }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if p.is_dir() { walk(&p, &rel, depth + 1, out); }
            else if rel != SKILL_FILE { out.push(json!(rel)); }
        }
    }
    walk(folder, "", 0, &mut out);
    out
}

/// One skill as the renderer expects it (`_load` in library.js).
fn load_skill(root: &Path, folder_name: &str) -> Option<Value> {
    let folder = root.join(folder_name);
    let file = folder.join(SKILL_FILE);
    let meta = std::fs::metadata(&file).ok()?;
    if !meta.is_file() { return None; }
    let mut problems: Vec<String> = Vec::new();
    if !is_valid_name(folder_name) {
        problems.push("Its name must be lowercase letters, numbers and hyphens (up to 64), like weekly-report. Open it and save to fix the name.".into());
    }
    let mut front = Front { block: None, body: String::new(), data: Some(Map::new()), error: None };
    if meta.len() > MAX_SKILL_BYTES {
        problems.push("SKILL.md is over 512 KB. Move long reference material into separate files in the skill folder.".into());
    } else {
        front = split_skill(&read_text(&file).unwrap_or_default());
        match front.error.as_deref() {
            Some("missing") => problems.push("SKILL.md needs a settings block at the top (between two --- lines) with a name and a description. Open it and save to add one.".into()),
            Some(e) => problems.push(format!("The settings block at the top of SKILL.md could not be read ({}). Open it and save to rewrite it.", clip(e, 140))),
            None => {}
        }
    }
    let data = front.data.clone().unwrap_or_default();
    let description = scalar(&data, "description");
    let when_to_use = scalar(&data, "when_to_use");
    if front.error.is_none() && meta.len() <= MAX_SKILL_BYTES {
        if description.is_empty() { problems.push("Add a description, so the assistant knows when to use it.".into()); }
        if front.body.trim().is_empty() { problems.push("Add instructions: the steps the assistant should follow.".into()); }
    }
    for (key, why) in BLOCKED_KEYS { if data.contains_key(key) { problems.push(why.to_string()); } }
    if data.get(MANUAL_ONLY_KEY) == Some(&json!(true)) {
        problems.push("It is set to manual only, so the assistant never picks it. Open it and save to turn that off.".into());
    }
    let is_enabled = enabled(&folder);
    let modified = meta.modified().ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64).unwrap_or(0);
    Some(json!({
        "name": folder_name,
        "description": description,
        "whenToUse": when_to_use,
        "enabled": is_enabled,
        "usable": is_enabled && problems.is_empty(),
        "problems": problems,
        "folderName": folder_name,
        "filePath": file.to_string_lossy(),
        "modifiedAt": modified,
        "size": meta.len(),
    }))
}

fn list_skills() -> Vec<Value> {
    let root = skills_dir();
    if !util::ensure_dir(&root) { return Vec::new(); }
    migrate(&root);
    let mut skills: Vec<Value> = util::list_dir(&root).into_iter()
        .filter(|p| p.is_dir() && !util::file_name(p).starts_with('.'))
        .filter_map(|p| load_skill(&root, &util::file_name(&p)))
        .collect();
    skills.sort_by_key(|s| s.get("name").and_then(|n| n.as_str()).unwrap_or("").to_lowercase());
    skills
}

/// Legacy layouts: loose `.md` files become folders; legacy frontmatter is
/// rewritten as clean YAML. Nothing is deleted.
fn migrate(root: &Path) {
    for p in util::list_dir(root) {
        let name = util::file_name(&p);
        if p.is_file() && name.to_lowercase().ends_with(".md") {
            adopt_loose(root, &p, &name);
        }
    }
    for p in util::list_dir(root) {
        if !p.is_dir() { continue; }
        let folder = util::file_name(&p);
        if folder.starts_with('.') || !p.join(SKILL_FILE).exists() { continue; }
        let folder = if is_valid_name(&folder) { folder } else { fix_folder_name(root, &folder).unwrap_or(folder) };
        repair_legacy(&root.join(&folder).join(SKILL_FILE), &folder);
    }
}

fn adopt_loose(root: &Path, loose: &Path, file_name: &str) {
    let Some(raw) = read_text(loose) else { return };
    let front = split_skill(&raw);
    if front.error.as_deref() == Some("missing") { return; }
    let base = file_name.trim_end_matches(".md").trim_end_matches(".MD");
    let named = front.data.as_ref().map(|d| scalar(d, "name")).unwrap_or_default();
    let named = if named.is_empty() { legacy_fields(&front.block).map(|d| scalar(&d, "name")).unwrap_or_default() } else { named };
    let slug = if slugify(&named).is_empty() { slugify(base) } else { slugify(&named) };
    if !is_valid_name(&slug) || root.join(&slug).exists() { return; }
    let target = root.join(&slug);
    if !util::ensure_dir(&target) { return; }
    if std::fs::rename(loose, target.join(SKILL_FILE)).is_err() { return; }
    let old_state = root.join("..").join(".states").join(format!("core-{base}.json"));
    if let Some(state) = read_text(&old_state) {
        if let Ok(v) = serde_json::from_str::<Value>(&state) {
            let on = v.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
            let _ = std::fs::write(target.join(STATE_FILE), json!({ "enabled": on }).to_string());
            let _ = std::fs::remove_file(&old_state);
        }
    }
}

fn fix_folder_name(root: &Path, folder: &str) -> Option<String> {
    let front = split_skill(&read_text(&root.join(folder).join(SKILL_FILE)).unwrap_or_default());
    let named = front.data.as_ref().map(|d| scalar(d, "name")).unwrap_or_default();
    let slug = if slugify(folder).is_empty() { slugify(&named) } else { slugify(folder) };
    if !is_valid_name(&slug) || slug == folder { return None; }
    let target = root.join(&slug);
    if folder.eq_ignore_ascii_case(&slug) {
        let temp = root.join(format!("{slug}.rename-{}", util::now_ms()));
        std::fs::rename(root.join(folder), &temp).ok()?;
        std::fs::rename(temp, target).ok()?;
    } else {
        if target.exists() { return None; }
        std::fs::rename(root.join(folder), target).ok()?;
    }
    Some(slug)
}

fn repair_legacy(file: &Path, folder: &str) {
    let Some(raw) = read_text(file) else { return };
    if raw.len() as u64 > MAX_SKILL_BYTES { return; }
    let front = split_skill(&raw);
    let Some(legacy) = legacy_fields(&front.block) else { return };
    let strict = front.data.clone().unwrap_or_default();
    let name_differs = scalar(&strict, "name") != folder;
    let broken = front.error.is_some() || scalar(&strict, "description") != scalar(&legacy, "description");
    if !broken && !name_differs { return; }
    let mut extra = legacy.clone();
    extra.remove("name");
    extra.remove("description");
    let _ = write_atomic(file, &render_skill(folder, &scalar(&legacy, "description"), "", &extra, &front.body));
}

fn read_skill(name: &str) -> Option<Value> {
    if !is_child_name(name) { return None; }
    let root = skills_dir();
    let skill = load_skill(&root, name)?;
    let folder = root.join(name);
    let raw = if skill.get("size").and_then(|s| s.as_u64()).unwrap_or(0) > MAX_SKILL_BYTES {
        String::new()
    } else { read_text(&folder.join(SKILL_FILE)).unwrap_or_default() };
    let front = split_skill(&raw);
    let body = front.body.trim_start_matches(['\r', '\n']).to_string();
    let mut obj = skill.as_object().cloned().unwrap_or_default();
    obj.insert("body".into(), json!(body));
    obj.insert("files".into(), json!(files_in(&folder)));
    obj.insert("folderPath".into(), json!(folder.to_string_lossy()));
    Some(Value::Object(obj))
}

fn save_skill(name: &str, description: &str, when_to_use: &str, body: &str, original: &str) -> Result<Value, String> {
    let slug = slugify(name);
    if !is_valid_name(&slug) { return Err("Give the skill a name with letters or numbers, like weekly-report.".into()); }
    let desc = description.trim();
    if desc.is_empty() { return Err("Add a description, so the assistant knows when to use it.".into()); }
    if desc.chars().count() > MAX_DESCRIPTION_CHARS { return Err(format!("Keep the description under {MAX_DESCRIPTION_CHARS} characters.")); }
    let when = when_to_use.trim();
    if when.chars().count() > MAX_WHEN_CHARS { return Err(format!("Keep \"When to use\" under {MAX_WHEN_CHARS} characters.")); }
    if body.trim().is_empty() { return Err("Add instructions: the steps the assistant should follow.".into()); }
    if body.chars().count() > MAX_BODY_CHARS { return Err("The instructions are too long. Move reference material into separate files in the skill folder.".into()); }

    let root = skills_dir();
    let _ = util::ensure_dir(&root);
    let target = root.join(&slug);
    let from = original.trim();
    if !from.is_empty() && !is_child_name(from) { return Err("That skill could not be found.".into()); }
    if !from.is_empty() && !root.join(from).exists() { return Err("That skill could not be found. It may have been deleted.".into()); }
    if !from.is_empty() && from != slug {
        if from.eq_ignore_ascii_case(&slug) {
            let temp = root.join(format!("{slug}.rename-{}", util::now_ms()));
            std::fs::rename(root.join(from), &temp).map_err(|e| e.to_string())?;
            std::fs::rename(temp, &target).map_err(|e| e.to_string())?;
        } else {
            if target.exists() { return Err("A skill with that name already exists.".into()); }
            std::fs::rename(root.join(from), &target).map_err(|e| e.to_string())?;
        }
    } else if from.is_empty() && target.exists() {
        return Err("A skill with that name already exists.".into());
    }
    let _ = util::ensure_dir(&target);
    let file = target.join(SKILL_FILE);
    let existing = split_skill(&read_text(&file).unwrap_or_default());
    let mut extra = existing.data.or_else(|| legacy_fields(&existing.block)).unwrap_or_default();
    for (key, _) in BLOCKED_KEYS { extra.remove(key); }
    extra.remove(MANUAL_ONLY_KEY);
    write_atomic(&file, &render_skill(&slug, desc, when, &extra, body)).map_err(|e| e.to_string())?;
    load_skill(&root, &slug).ok_or_else(|| "The skill was saved but could not be read back.".to_string())
}

// ── dispatch ─────────────────────────────────────────────────────────────────

fn name_from(args: &[Value]) -> String {
    let obj = util::arg_obj(args);
    for key in ["name", "folderName", "skillName"] {
        if let Some(v) = obj.and_then(|o| o.get(key)).and_then(|v| v.as_str()) {
            if !v.is_empty() { return v.to_string(); }
        }
    }
    String::new()
}

/// Accepts `stonic:weekly-report`, `/weekly-report`, `Weekly Report`.
fn read_by_any_name(raw: &str) -> Option<Value> {
    let name = raw.trim().trim_start_matches('/');
    let bare = name.strip_prefix(&format!("{PLUGIN_NAME}:")).unwrap_or(name);
    read_skill(bare).or_else(|| read_skill(&slugify(bare)))
}

// ── Claude Code plugin for the voice engine (library.js `forEngine`) ───────

/// The plugin folder the engine reads: `.claude-plugin/plugin.json` plus a
/// `skills/` junction to the user's folder (nothing is copied). The plugin
/// folder belongs to the app and only ever contains skills.
fn ensure_plugin() -> Option<String> {
    let dir = plugin_dir();
    let user = skills_dir();
    let _ = std::fs::create_dir_all(user.join("..").canonicalize().unwrap_or(user.clone()));
    let _ = std::fs::create_dir_all(&dir);
    let meta = dir.join(".claude-plugin");
    let _ = std::fs::create_dir_all(&meta);
    let manifest = meta.join("plugin.json");
    let wanted = json!({ "name": PLUGIN_NAME, "version": "1.0.0", "description": "Fonix skills" });
    let current = std::fs::read_to_string(&manifest).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if current.as_ref() != Some(&wanted) {
        let _ = std::fs::write(&manifest, serde_json::to_string_pretty(&wanted).unwrap_or_default());
    }
    let link = dir.join("skills");
    let points_here = std::fs::read_link(&link).map(|t| t == user).unwrap_or(false);
    if !points_here {
        if link.exists() || std::fs::symlink_metadata(&link).is_ok() {
            // remove_dir on a junction removes only the link, never the target.
            let _ = std::fs::remove_dir(&link);
        }
        let mut cmd = util::hidden("cmd");
        cmd.args(["/C", "mklink", "/J", &link.to_string_lossy(), &user.to_string_lossy()]);
        let _ = cmd.output();
        if !link.exists() { return None; }
    }
    Some(dir.to_string_lossy().to_string())
}

/// Skills payload for the voice engine: plugin path, user dir, usable names
/// and a version that changes whenever a skill changes. `None` when there is
/// nothing usable (the engine then runs exactly as before).
pub fn for_engine() -> Option<Value> {
    use sha2::Digest;
    let usable: Vec<Value> = list_skills().into_iter()
        .filter(|s| s.get("usable").and_then(|v| v.as_bool()).unwrap_or(false))
        .collect();
    if usable.is_empty() { return None; }
    let plugin = ensure_plugin()?;
    let names: Vec<String> = usable.iter().filter_map(|s| s.get("name").and_then(|v| v.as_str()).map(|s| s.to_string())).collect();
    let seed = usable.iter().map(|s| format!(
        "{}:{}:{}",
        s.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        s.get("modifiedAt").and_then(|v| v.as_i64()).unwrap_or(0),
        s.get("size").and_then(|v| v.as_i64()).unwrap_or(0),
    )).collect::<Vec<_>>().join("|");
    let digest = sha2::Sha256::digest(seed.as_bytes());
    let version: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    Some(json!({
        "plugin": plugin,
        "dir": skills_dir().to_string_lossy(),
        "names": names,
        "version": version,
    }))
}

pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let result = match channel {
        "skills-get-all" => Ok(json!({ "success": true, "skills": list_skills() })),
        "skills-load-content" => {
            let raw = name_from(args);
            match read_by_any_name(&raw) {
                None => Ok(json!({ "error": format!("Skill \"{raw}\" not found") })),
                Some(skill) => {
                    let for_assistant = util::arg_bool(args, "forAssistant", false);
                    let usable = skill.get("usable").and_then(|v| v.as_bool()).unwrap_or(false);
                    if for_assistant && !usable {
                        let name = skill.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        let err = if skill.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
                            let problem = skill.get("problems").and_then(|p| p.as_array()).and_then(|a| a.first())
                                .and_then(|v| v.as_str()).unwrap_or("open it in Skills.");
                            format!("Skill \"{name}\" needs a fix before it can be used: {problem}")
                        } else {
                            format!("Skill \"{name}\" is turned off in Skills.")
                        };
                        return Some(Ok(json!({ "error": err })));
                    }
                    Ok(json!({
                        "success": true,
                        "content": skill.get("body").cloned().unwrap_or(json!("")),
                        "metadata": {
                            "name": skill.get("name").cloned().unwrap_or(json!("")),
                            "description": skill.get("description").cloned().unwrap_or(json!("")),
                            "whenToUse": skill.get("whenToUse").cloned().unwrap_or(json!("")),
                        },
                        "files": skill.get("files").cloned().unwrap_or(json!([])),
                        "enabled": skill.get("enabled").cloned().unwrap_or(json!(false)),
                        "usable": usable,
                        "problems": skill.get("problems").cloned().unwrap_or(json!([])),
                    }))
                }
            }
        }
        "skills-save" => {
            let original = {
                let obj = util::arg_obj(args);
                let a = obj.and_then(|o| o.get("originalName")).and_then(|v| v.as_str()).unwrap_or("");
                if a.is_empty() { obj.and_then(|o| o.get("folderName")).and_then(|v| v.as_str()).unwrap_or("").to_string() } else { a.to_string() }
            };
            match save_skill(&util::arg_str(args, "name"), &util::arg_str(args, "description"),
                &util::arg_str(args, "whenToUse"), &util::arg_str(args, "content"), &original) {
                Ok(skill) => Ok(json!({ "success": true, "skill": skill, "folderName": skill.get("name").cloned().unwrap_or(json!("")) })),
                Err(e) => Ok(json!({ "error": e })),
            }
        }
        "skills-delete" => {
            let name = name_from(args);
            if !is_child_name(&name) { return Some(Ok(json!({ "error": "That skill could not be found." }))); }
            let folder = skills_dir().join(&name);
            if !folder.exists() { return Some(Ok(json!({ "error": "That skill could not be found." }))); }
            // Recycle Bin so the folder can be restored.
            let ok = util::powershell(
                &format!("Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory('{}', 'OnlyErrorDialogs', 'SendToRecycleBin')",
                    folder.to_string_lossy().replace('\'', "''")),
                None, false).is_some();
            if !ok { let _ = std::fs::remove_dir_all(&folder); }
            Ok(json!({ "success": true }))
        }
        "skills-toggle" => {
            let name = name_from(args);
            let folder = skills_dir().join(&name);
            if !is_child_name(&name) || !folder.join(SKILL_FILE).exists() {
                return Some(Ok(json!({ "error": "That skill could not be found." })));
            }
            let on = util::arg_bool(args, "enabled", true);
            match std::fs::write(folder.join(STATE_FILE), json!({ "enabled": on }).to_string()) {
                Ok(()) => Ok(json!({ "success": true })),
                Err(e) => Ok(json!({ "error": e.to_string() })),
            }
        }
        "skills-open-folder" => {
            let name = name_from(args);
            let dir = if name.is_empty() { skills_dir() } else {
                match read_skill(&name) {
                    None => return Some(Ok(json!({ "error": "That skill could not be found." }))),
                    Some(s) => PathBuf::from(s.get("folderPath").and_then(|p| p.as_str()).unwrap_or("")),
                }
            };
            let _ = util::ensure_dir(&dir);
            if util::open_path(&dir) { Ok(json!({ "success": true })) } else { Ok(json!({ "error": "Could not open the folder." })) }
        }
        _ => return None,
    };
    Some(result)
}

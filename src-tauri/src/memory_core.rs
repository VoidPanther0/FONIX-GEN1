//! Memory Core (the older SQLite memory) — port of
//! `Stonic/services/memory/*` and `Stonic/main/ipc/memory-handlers.js`.
//!
//! The Electron build kept this in `better-sqlite3`. The Rust port must not add
//! crates, so the same rows live in one JSON document per account
//! (`%APPDATA%\Fonix_Gen1\memory-core\<account>.json`) with the same field
//! names and the same IPC answers. Full-text ranking, the digest/consolidation
//! pipeline and the Recall Agent prompt are reduced to their local parts:
//! token scoring, index cards and intention due lists. Nothing leaves the PC.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const MEMORY_TYPES: [&str; 8] = ["user", "preference", "fact", "person", "project", "instruction", "event", "other"];
const SPEAKERS: [&str; 3] = ["user", "assistant", "system"];
const CHANNELS: [&str; 8] = ["classic", "beta", "work", "visual", "world", "soul", "awareness", "chat"];
const MEMORY_MAX_CHARS: usize = 4000;
const PINNED_MAX: usize = 40;
const PINNED_MAX_CHARS: usize = 12000;

// ── stored document ────────────────────────────────────────────────────────

#[derive(Clone)]
struct Doc {
    next_id: i64,
    memories: Vec<Value>,
    intentions: Vec<Value>,
    sessions: Vec<Value>,
    turns: Vec<Value>,
    events: Vec<Value>,
    meta: Map<String, Value>,
    packs: BTreeMap<String, Value>,
}

impl Doc {
    fn new() -> Doc {
        Doc { next_id: 1, memories: Vec::new(), intentions: Vec::new(), sessions: Vec::new(),
            turns: Vec::new(), events: Vec::new(), meta: Map::new(), packs: BTreeMap::new() }
    }
    fn to_value(&self) -> Value {
        json!({
            "nextId": self.next_id,
            "memories": self.memories,
            "intentions": self.intentions,
            "sessions": self.sessions,
            "turns": self.turns,
            "events": self.events,
            "meta": Value::Object(self.meta.clone()),
        })
    }
    fn from_value(v: Value) -> Doc {
        let mut d = Doc::new();
        d.next_id = v.get("nextId").and_then(|x| x.as_i64()).unwrap_or(1);
        let arr = |key: &str| v.get(key).and_then(|x| x.as_array()).cloned().unwrap_or_default();
        d.memories = arr("memories");
        d.intentions = arr("intentions");
        d.sessions = arr("sessions");
        d.turns = arr("turns");
        d.events = arr("events");
        d.meta = v.get("meta").and_then(|x| x.as_object()).cloned().unwrap_or_default();
        d
    }
    fn id(&mut self) -> i64 { let id = self.next_id; self.next_id += 1; id }
    fn memory(&self, id: i64) -> Option<&Value> { self.memories.iter().find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id) && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)) }
    fn paused(&self) -> bool { self.meta.get("paused").and_then(|v| v.as_bool()).unwrap_or(false) }
}

fn owner() -> String { crate::file_memory::owner() }

fn store_path() -> Option<PathBuf> {
    let owner = owner();
    if owner.is_empty() { return None; }
    let dir = util::user_data().join("memory-core");
    util::ensure_dir(&dir);
    Some(dir.join(format!("{owner}.json")))
}

fn state() -> &'static Mutex<Doc> {
    static S: OnceLock<Mutex<Doc>> = OnceLock::new();
    S.get_or_init(|| {
        let doc = store_path().and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(Doc::from_value).unwrap_or_else(Doc::new);
        Mutex::new(doc)
    })
}

fn lock() -> std::sync::MutexGuard<'static, Doc> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn save(doc: &Doc) {
    if let Some(path) = store_path() { util::json_write(&path, &doc.to_value()); }
}

fn off() -> Value { json!({ "ok": false, "enabled": false, "reason": "signed_out" }) }

fn session_key(channel: &str, session_id: &str) -> String { format!("{channel}:{session_id}") }

// ── text helpers ───────────────────────────────────────────────────────────

fn clean(text: &str) -> String { text.split_whitespace().collect::<Vec<_>>().join(" ") }

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect::<String>()
        .split_whitespace().filter(|t| t.len() > 1).map(|t| t.to_string()).collect()
}

/// Same intent as `redactSecrets`: obvious keys/passwords never reach the file.
fn redact_secrets(text: &str) -> (String, usize) {
    let mut redacted = 0;
    let mut out = String::new();
    for word in text.split(' ') {
        let trimmed = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
        let lower = trimmed.to_lowercase();
        let looks_key = (trimmed.len() >= 20 && trimmed.chars().all(|c| c.is_alphanumeric() || "-_".contains(c)))
            || lower.starts_with("sk-") || lower.starts_with("aiza") || lower.starts_with("ghp_") || lower.starts_with("xoxb-");
        if looks_key {
            redacted += 1;
            out.push_str(&word.replace(trimmed, "[redacted secret]"));
        } else {
            out.push(' ');
            out.push_str(word);
        }
    }
    (out.trim().to_string(), redacted)
}

fn content_hash(text: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(text.to_lowercase().as_bytes());
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

// ── status ────────────────────────────────────────────────────────────────

fn status() -> Value {
    if store_path().is_none() { return json!({ "ok": true, "enabled": false, "ready": false, "reason": "signed_out" }); }
    let doc = lock();
    let active: Vec<&Value> = doc.memories.iter().filter(|m| m.get("deleted").and_then(|v| v.as_bool()) != Some(true) && m.get("status").and_then(|v| v.as_str()) == Some("active")).collect();
    let pinned: Vec<&&Value> = active.iter().filter(|m| m.get("pinned").and_then(|v| v.as_bool()) == Some(true)).collect();
    let pinned_chars: usize = pinned.iter().map(|m| m.get("text_original").and_then(|v| v.as_str()).unwrap_or("").chars().count()).sum();
    json!({
        "ok": true,
        "enabled": true,
        "ready": true,
        "paused": doc.paused(),
        "stats": {
            "memories": active.len(),
            "candidates": doc.memories.iter().filter(|m| m.get("status").and_then(|v| v.as_str()) == Some("candidate")).count(),
            "turns": doc.turns.len(),
            "sessions": doc.sessions.len(),
            "intentions": doc.intentions.iter().filter(|i| i.get("status").and_then(|v| v.as_str()) == Some("open")).count(),
            "events": doc.events.len(),
        },
        "pinned": { "count": pinned.len(), "chars": pinned_chars, "max": PINNED_MAX, "maxChars": PINNED_MAX_CHARS },
        "digest": {
            "enabled": doc.meta.get("digest_enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            "hasModel": false,
            "spentThisMonthUsd": 0,
            "monthlyCapUsd": 3,
            "queue": { "pending": 0, "running": 0, "done": 0, "failed": 0 },
            "lastError": "",
        },
        "backup": { "count": 0, "lastAt": Value::Null, "lastCheckOk": "", "mirrorDir": "" },
        "folder": store_path().map(|p| p.to_string_lossy().to_string()).unwrap_or_default(),
    })
}

// ── writing turns / memories ───────────────────────────────────────────────

fn append_turns(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let channel = input.get("channel").and_then(|v| v.as_str()).unwrap_or("");
    let session_id = clean(input.get("sessionId").and_then(|v| v.as_str()).unwrap_or(""));
    let mut out = json!({ "ok": false, "sessionKey": "", "added": 0, "updated": 0, "skipped": 0, "redacted": 0, "turnIds": [] });
    if !CHANNELS.contains(&channel) || session_id.is_empty() { return out; }
    let key = session_key(channel, &session_id);
    out["sessionKey"] = json!(key);
    let mut doc = lock();
    if doc.paused() { out["ok"] = json!(true); out["paused"] = json!(true); return out; }
    let turns = input.get("turns").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let now = util::now_ms_i64();
    let mut added = 0;
    let mut skipped = 0;
    let mut redacted = 0;
    let mut ids = Vec::new();
    for turn in turns {
        let speaker = turn.get("speaker").and_then(|v| v.as_str()).unwrap_or("");
        let raw = turn.get("text").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if !SPEAKERS.contains(&speaker) || raw.is_empty() { skipped += 1; continue; }
        let (text, secrets) = redact_secrets(&raw);
        redacted += secrets;
        let id = doc.id();
        doc.turns.push(json!({
            "id": id, "session_id": key, "speaker": speaker, "text": text, "at": now,
            "flags": 0, "character_id": input.get("characterId").cloned().unwrap_or(Value::Null),
        }));
        ids.push(json!(id));
        added += 1;
    }
    if let Some(session) = doc.sessions.iter_mut().find(|s| s.get("key").and_then(|v| v.as_str()) == Some(key.as_str())) {
        session["last_turn_at"] = json!(now);
        session["turn_count"] = json!(session.get("turn_count").and_then(|v| v.as_i64()).unwrap_or(0) + added);
    } else {
        doc.sessions.push(json!({
            "key": key, "channel": channel, "session_id": session_id, "started_at": now,
            "last_turn_at": now, "ended_at": Value::Null, "turn_count": added, "digested_upto": 0,
        }));
    }
    save(&doc);
    out["ok"] = json!(true);
    out["added"] = json!(added);
    out["skipped"] = json!(skipped);
    out["redacted"] = json!(redacted);
    out["turnIds"] = json!(ids);
    out
}

fn remember(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "message": "Memory is off." }); }
    let mut doc = lock();
    if doc.paused() { return json!({ "ok": false, "reason": "paused", "message": "Memory is paused, so this was not saved." }); }
    let raw = input.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let (text, _) = redact_secrets(&clean(raw));
    if text.is_empty() { return json!({ "ok": false, "reason": "empty", "message": "Nothing to remember." }); }
    if text.chars().count() > MEMORY_MAX_CHARS {
        return json!({ "ok": false, "reason": "too_long", "message": format!("Not saved: that is {} characters and one memory holds at most {}. Save it as two or more memories, one topic each.", text.chars().count(), MEMORY_MAX_CHARS) });
    }
    if text.split(' ').all(|w| w.starts_with("[redacted")) {
        return json!({ "ok": false, "reason": "secret_only", "message": "That looks like a password or code, which is never stored." });
    }
    let hash = content_hash(&text);
    if let Some(existing) = doc.memories.iter_mut().find(|m| m.get("hash").and_then(|v| v.as_str()) == Some(hash.as_str()) && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)) {
        existing["mentioned_at"] = json!(util::now_ms_i64());
        existing["use_count"] = json!(existing.get("use_count").and_then(|v| v.as_i64()).unwrap_or(0) + 1);
        let id = existing.get("id").cloned().unwrap_or(Value::Null);
        let pinned = existing.get("pinned").cloned().unwrap_or(json!(false));
        save(&doc);
        return json!({ "ok": true, "id": id, "duplicate": true, "pinned": pinned, "message": "Already remembered; noted again." });
    }
    let want_pin = input.get("pin").and_then(|v| v.as_bool()).unwrap_or(false);
    let pinned_active: Vec<&Value> = doc.memories.iter().filter(|m| m.get("pinned").and_then(|v| v.as_bool()) == Some(true) && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)).collect();
    let pinned_chars: usize = pinned_active.iter().map(|m| m.get("text_original").and_then(|v| v.as_str()).unwrap_or("").chars().count()).sum();
    let pin_full = want_pin && (pinned_active.len() >= PINNED_MAX || pinned_chars + text.chars().count() > PINNED_MAX_CHARS);
    let now = util::now_ms_i64();
    let id = doc.id();
    let source = input.get("source").and_then(|v| v.as_str()).unwrap_or("voice");
    let origin = if source == "user" { "manual" } else { "assistant_tool" };
    let kind = input.get("type").and_then(|v| v.as_str()).filter(|t| MEMORY_TYPES.contains(t)).unwrap_or("other");
    let uid = format!("m-{id}-{}", &hash[..6.min(hash.len())]);
    doc.memories.push(json!({
        "id": id, "uid": uid, "text_original": text, "text_en": text, "hash": hash,
        "type": kind, "origin": origin, "scope": input.get("scope").and_then(|v| v.as_str()).unwrap_or("user"),
        "status": "active", "sensitivity": input.get("sensitivity").cloned().unwrap_or(Value::Null),
        "pinned": want_pin && !pin_full, "triggers": input.get("triggers").cloned().unwrap_or(json!([])),
        "entities": input.get("about").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(|name| json!([{ "name": name, "type": "person" }])).unwrap_or(json!([])),
        "source_session": input.get("channel").and_then(|v| v.as_str()).zip(input.get("sessionId").and_then(|v| v.as_str())).map(|(c, s)| session_key(c, s)),
        "created_by": source, "actor": source, "user_requested": true, "cause": "remember",
        "created_at": now, "updated_at": now, "mentioned_at": now, "valid_from": now, "valid_to": Value::Null,
        "superseded_by": Value::Null, "use_count": 0, "last_used_at": Value::Null, "confidence": 1.0, "importance": 0.5,
        "deleted": false,
    }));
    save(&doc);
    json!({
        "ok": true, "id": id, "uid": format!("m-{id}"), "pinned": want_pin && !pin_full,
        "message": if pin_full {
            "Saved, but the always-remember list is full, so it is saved as a normal memory. They can free a slot on the Memory page."
        } else { "Saved to memory." },
    })
}

// ── search / recall ───────────────────────────────────────────────────────

fn score(query_tokens: &[String], text: &str, pinned: bool) -> f64 {
    let hay = tokens(text);
    if query_tokens.is_empty() { return 0.0; }
    let hits = query_tokens.iter().filter(|q| hay.contains(q)).count();
    let mut score = hits as f64 / query_tokens.len() as f64;
    if pinned { score += 0.2; }
    if hits == query_tokens.len() && !query_tokens.is_empty() { score += 0.3; }
    score
}

fn recall(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "status": "NONE", "items": [], "text": "" }); }
    let query = input.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let q = tokens(query);
    let k = input.get("k").and_then(|v| v.as_i64()).unwrap_or(8).clamp(1, 50) as usize;
    let kinds: Vec<String> = input.get("kinds").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).map(|s| s.to_string()).collect()).unwrap_or_else(|| vec!["memory".into(), "turn".into()]);
    let doc = lock();
    let mut items: Vec<(f64, Value)> = Vec::new();
    if kinds.iter().any(|k| k == "memory") {
        for m in &doc.memories {
            if m.get("deleted").and_then(|v| v.as_bool()) == Some(true) { continue; }
            if m.get("status").and_then(|v| v.as_str()) == Some("superseded") { continue; }
            let text = m.get("text_original").and_then(|v| v.as_str()).unwrap_or("");
            let s = score(&q, text, m.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false));
            if s <= 0.0 { continue; }
            items.push((s, json!({
                "kind": "memory", "id": m.get("id"), "uid": m.get("uid"), "text": text,
                "type": m.get("type"), "pinned": m.get("pinned"), "score": (s * 1000.0).round() / 1000.0,
                "at": m.get("mentioned_at"),
            })));
        }
    }
    if kinds.iter().any(|k| k == "turn") {
        for t in &doc.turns {
            let text = t.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let s = score(&q, text, false) * 0.8;
            if s <= 0.0 { continue; }
            items.push((s, json!({
                "kind": "turn", "id": t.get("id"), "sessionKey": t.get("session_id"),
                "speaker": t.get("speaker"), "text": text, "score": (s * 1000.0).round() / 1000.0,
                "at": t.get("at"),
            })));
        }
    }
    items.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    items.truncate(k);
    let ids: Vec<i64> = items.iter().filter(|(_, v)| v.get("kind").and_then(|k| k.as_str()) == Some("memory"))
        .filter_map(|(_, v)| v.get("id").and_then(|id| id.as_i64())).collect();
    drop(doc);
    if !ids.is_empty() {
        let mut doc = lock();
        for m in doc.memories.iter_mut() {
            if ids.contains(&m.get("id").and_then(|v| v.as_i64()).unwrap_or(-1)) {
                m["use_count"] = json!(m.get("use_count").and_then(|v| v.as_i64()).unwrap_or(0) + 1);
                m["last_used_at"] = json!(util::now_ms_i64());
            }
        }
        save(&doc);
    }
    let list: Vec<Value> = items.iter().map(|(_, v)| v.clone()).collect();
    let status = if list.is_empty() { "NONE" } else if items.first().map(|(s, _)| *s >= 0.8).unwrap_or(false) { "FOUND" } else { "PARTIAL" };
    let mut text = String::new();
    if !list.is_empty() {
        text.push_str("What you remember about this:\n");
        for item in &list {
            let mark = if item.get("kind").and_then(|k| k.as_str()) == Some("memory") { "•" } else { "·" };
            text.push_str(&format!("{mark} {}\n", item.get("text").and_then(|t| t.as_str()).unwrap_or("")));
        }
    }
    json!({ "ok": true, "status": status, "items": list, "text": text.trim_end(), "tookMs": 0 })
}

fn recall_pack(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let question = input.get("question").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if question.is_empty() { return json!({ "ok": false, "reason": "empty" }); }
    let doc = lock();
    if doc.paused() { return json!({ "ok": true, "agent": false, "reason": "paused" }); }
    let active: Vec<&Value> = doc.memories.iter().filter(|m| m.get("status").and_then(|v| v.as_str()) == Some("active") && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)).collect();
    if active.is_empty() { return json!({ "ok": true, "agent": false, "reason": "empty_memory", "stats": { "memories": 0 } }); }
    let mut list = String::new();
    for m in active.iter().take(200) {
        list.push_str(&format!("- [{}] {}\n", m.get("id").and_then(|v| v.as_i64()).unwrap_or(0), m.get("text_original").and_then(|v| v.as_str()).unwrap_or("")));
    }
    let id = format!("pack-{}", util::now_ms());
    let system = "You are Fonix's memory helper. You get a numbered list of the user's memories and a question. Answer only from the list. Quote the numbers you used as [n]. If nothing fits, say UNSURE.".to_string();
    let user = format!("Memories:\n{list}\nQuestion: {question}");
    json!({ "ok": true, "agent": true, "id": id, "system": system, "user": user, "maxOutputTokens": 400, "timeoutMs": 20000, "stats": { "memories": active.len() } })
}

fn recall_finish(input: &Map<String, Value>) -> Value {
    if input.get("failed").and_then(|v| v.as_bool()) == Some(true) { return json!({ "ok": true }); }
    let text = input.get("text").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if text.is_empty() { return json!({ "ok": false, "reason": "empty" }); }
    let doc = lock();
    let mut sources = Vec::new();
    for part in text.split('[').skip(1) {
        if let Some(num) = part.split(']').next().and_then(|n| n.trim().parse::<i64>().ok()) {
            if doc.memory(num).is_some() && !sources.contains(&num.to_string()) { sources.push(num.to_string()); }
        }
    }
    let status = if text.to_uppercase().contains("UNSURE") { "UNSURE" } else if sources.is_empty() { "PARTIAL" } else { "FOUND" };
    json!({ "ok": true, "status": status, "text": text, "sources": sources })
}

fn context_block(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "text": "" }); }
    let doc = lock();
    let mut pinned = Vec::new();
    let mut recent = Vec::new();
    for m in &doc.memories {
        if m.get("deleted").and_then(|v| v.as_bool()) == Some(true) || m.get("status").and_then(|v| v.as_str()) != Some("active") { continue; }
        if m.get("pinned").and_then(|v| v.as_bool()) == Some(true) { pinned.push(m); } else { recent.push(m); }
    }
    recent.sort_by_key(|m| std::cmp::Reverse(m.get("mentioned_at").and_then(|v| v.as_i64()).unwrap_or(0)));
    let pinned_count = pinned.len();
    let recent_count = recent.len();
    let mut text = String::new();
    if !pinned.is_empty() {
        text.push_str("Always remember:\n");
        for m in pinned { text.push_str(&format!("- {}\n", m.get("text_original").and_then(|v| v.as_str()).unwrap_or(""))); }
    }
    if !recent.is_empty() {
        text.push_str("Recently relevant:\n");
        for m in recent.iter().take(12) { text.push_str(&format!("- {}\n", m.get("text_original").and_then(|v| v.as_str()).unwrap_or(""))); }
    }
    let open: Vec<&Value> = doc.intentions.iter().filter(|i| i.get("status").and_then(|v| v.as_str()) == Some("open")).collect();
    if !open.is_empty() {
        text.push_str("Open promises:\n");
        for i in open.iter().take(10) { text.push_str(&format!("- {}\n", i.get("text").and_then(|v| v.as_str()).unwrap_or(""))); }
    }
    let _ = input;
    json!({ "ok": true, "text": text.trim_end(), "pinned": pinned_count, "recent": recent_count })
}

fn due(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "text": "", "items": [] }); }
    let now = util::now_ms_i64();
    let ahead = input.get("aheadMs").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut doc = lock();
    let ids: Vec<i64> = doc.intentions.iter()
        .filter(|i| i.get("status").and_then(|v| v.as_str()) == Some("open"))
        .filter(|i| i.get("due_ts").and_then(|v| v.as_i64()).map(|d| d > 0 && d <= now + ahead).unwrap_or(false))
        .filter_map(|i| i.get("id").and_then(|v| v.as_i64())).collect();
    let mut items = Vec::new();
    let mut text = String::new();
    for id in &ids {
        if let Some(i) = doc.intentions.iter().find(|i| i.get("id").and_then(|v| v.as_i64()) == Some(*id)) {
            text.push_str(&format!("- {}\n", i.get("text").and_then(|v| v.as_str()).unwrap_or("")));
            items.push(i.clone());
        }
    }
    if input.get("surface").and_then(|v| v.as_bool()) == Some(true) {
        for i in doc.intentions.iter_mut() {
            if ids.contains(&i.get("id").and_then(|v| v.as_i64()).unwrap_or(-1)) { i["surfaced_at"] = json!(now); }
        }
        save(&doc);
    }
    json!({ "ok": true, "text": text.trim_end(), "items": items })
}

// ── page CRUD ─────────────────────────────────────────────────────────────

fn list_memories(filter: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "items": [] }); }
    let doc = lock();
    let statuses: Vec<String> = filter.get("status").map(|s| match s {
        Value::Array(a) => a.iter().filter_map(|v| v.as_str()).map(|s| s.to_string()).collect(),
        Value::String(s) => vec![s.clone()],
        _ => vec!["active".into(), "candidate".into()],
    }).unwrap_or_else(|| vec!["active".into(), "candidate".into()]);
    let mut rows: Vec<&Value> = doc.memories.iter()
        .filter(|m| m.get("deleted").and_then(|v| v.as_bool()) != Some(true))
        .filter(|m| m.get("status").and_then(|v| v.as_str()).map(|s| statuses.iter().any(|x| x == s)).unwrap_or(false))
        .filter(|m| filter.get("type").and_then(|v| v.as_str()).map(|t| m.get("type").and_then(|v| v.as_str()) == Some(t)).unwrap_or(true))
        .filter(|m| filter.get("pinned").and_then(|v| v.as_bool()).map(|p| m.get("pinned").and_then(|v| v.as_bool()) == Some(p)).unwrap_or(true))
        .collect();
    if filter.get("order").and_then(|v| v.as_str()) == Some("type") {
        rows.sort_by(|a, b| a.get("type").and_then(|v| v.as_str()).cmp(&b.get("type").and_then(|v| v.as_str())));
    } else {
        rows.sort_by_key(|m| (std::cmp::Reverse(m.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false)),
            std::cmp::Reverse(m.get("mentioned_at").and_then(|v| v.as_i64()).unwrap_or(0))));
    }
    let limit = filter.get("limit").and_then(|v| v.as_i64()).unwrap_or(200).clamp(1, 1000) as usize;
    let offset = filter.get("offset").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as usize;
    let items: Vec<Value> = rows.into_iter().skip(offset).take(limit).cloned().collect();
    json!({ "ok": true, "items": items })
}

fn memory_detail(id: i64) -> Value {
    if store_path().is_none() { return off(); }
    let doc = lock();
    match doc.memory(id) {
        None => json!({ "ok": false, "reason": "not_found" }),
        Some(m) => json!({ "ok": true, "memory": m, "evidence": [], "history": [] }),
    }
}

fn update_memory(id: i64, patch: Value) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    let Some(m) = doc.memories.iter_mut().find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id) && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)) else {
        return json!({ "ok": false, "reason": "not_found" });
    };
    if let Some(text) = patch.get("text").and_then(|v| v.as_str()) {
        let (clean_text, _) = redact_secrets(&clean(text));
        if clean_text.is_empty() { return json!({ "ok": false, "reason": "empty" }); }
        if clean_text.chars().count() > MEMORY_MAX_CHARS { return json!({ "ok": false, "reason": "too_long" }); }
        m["text_original"] = json!(clean_text);
        m["text_en"] = json!(clean_text);
        m["hash"] = json!(content_hash(&clean_text));
    }
    if let Some(t) = patch.get("type").and_then(|v| v.as_str()) { if MEMORY_TYPES.contains(&t) { m["type"] = json!(t); } }
    if let Some(s) = patch.get("status").and_then(|v| v.as_str()) { if ["active", "candidate", "dismissed", "superseded"].contains(&s) { m["status"] = json!(s); } }
    if let Some(p) = patch.get("pinned").and_then(|v| v.as_bool()) { m["pinned"] = json!(p); }
    m["updated_at"] = json!(util::now_ms_i64());
    let updated = m.clone();
    save(&doc);
    json!({ "ok": true, "memory": updated })
}

fn set_pinned(id: i64, pinned: bool) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    if pinned {
        let count = doc.memories.iter().filter(|m| m.get("pinned").and_then(|v| v.as_bool()) == Some(true) && m.get("deleted").and_then(|v| v.as_bool()) != Some(true)).count();
        if count >= PINNED_MAX { return json!({ "ok": false, "reason": format!("pin_limit_count:{PINNED_MAX}") }); }
    }
    let Some(m) = doc.memories.iter_mut().find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id)) else { return json!({ "ok": false, "reason": "not_found" }); };
    m["pinned"] = json!(pinned);
    m["updated_at"] = json!(util::now_ms_i64());
    save(&doc);
    json!({ "ok": true })
}

fn forget_memory(id: i64, hard: bool) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    let Some(m) = doc.memories.iter_mut().find(|m| m.get("id").and_then(|v| v.as_i64()) == Some(id)) else { return json!({ "ok": false, "reason": "not_found" }); };
    m["deleted"] = json!(true);
    m["pinned"] = json!(false);
    m["status"] = json!(if hard { "forgotten" } else { "dismissed" });
    m["updated_at"] = json!(util::now_ms_i64());
    save(&doc);
    json!({ "ok": true })
}

fn forget_query(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let query = input.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let q = tokens(query);
    if q.is_empty() { return json!({ "ok": false, "reason": "empty" }); }
    let mut doc = lock();
    let mut forgotten = 0;
    for m in doc.memories.iter_mut() {
        if m.get("deleted").and_then(|v| v.as_bool()) == Some(true) { continue; }
        let text = m.get("text_original").and_then(|v| v.as_str()).unwrap_or("");
        if score(&q, text, false) >= 0.99 {
            m["deleted"] = json!(true);
            m["status"] = json!("dismissed");
            forgotten += 1;
        }
    }
    save(&doc);
    json!({ "ok": true, "forgotten": forgotten })
}

fn list_intentions(filter: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "items": [] }); }
    let doc = lock();
    let wanted = filter.get("status").and_then(|v| v.as_str()).unwrap_or("open");
    let items: Vec<Value> = doc.intentions.iter().filter(|i| i.get("status").and_then(|v| v.as_str()) == Some(wanted)).cloned().collect();
    json!({ "ok": true, "items": items })
}

fn add_intention(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let text = clean(input.get("text").and_then(|v| v.as_str()).unwrap_or(""));
    if text.is_empty() { return json!({ "ok": false, "reason": "empty" }); }
    let mut doc = lock();
    let id = doc.id();
    doc.intentions.push(json!({
        "id": id, "text": text.chars().take(1000).collect::<String>(),
        "status": "open", "due_ts": input.get("dueAt").and_then(|v| v.as_i64()).filter(|v| *v > 0),
        "created_at": util::now_ms_i64(), "created_by": input.get("createdBy").and_then(|v| v.as_str()).unwrap_or("user"),
        "surfaced_at": Value::Null,
    }));
    save(&doc);
    json!({ "ok": true, "id": id })
}

fn resolve_intention(id: i64, status: &str) -> Value {
    if store_path().is_none() { return off(); }
    if !["done", "cancelled", "dismissed"].contains(&status) { return json!({ "ok": false, "reason": "bad_status" }); }
    let mut doc = lock();
    let Some(i) = doc.intentions.iter_mut().find(|i| i.get("id").and_then(|v| v.as_i64()) == Some(id)) else { return json!({ "ok": false, "reason": "not_found" }); };
    i["status"] = json!(status);
    i["resolved_at"] = json!(util::now_ms_i64());
    save(&doc);
    json!({ "ok": true })
}

fn list_sessions(filter: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "items": [] }); }
    let doc = lock();
    let channel = filter.get("channel").and_then(|v| v.as_str());
    let mut rows: Vec<&Value> = doc.sessions.iter().filter(|s| channel.map(|c| s.get("channel").and_then(|v| v.as_str()) == Some(c)).unwrap_or(true)).collect();
    rows.sort_by_key(|s| std::cmp::Reverse(s.get("last_turn_at").and_then(|v| v.as_i64()).unwrap_or(0)));
    let limit = filter.get("limit").and_then(|v| v.as_i64()).unwrap_or(50).clamp(1, 500) as usize;
    let items: Vec<Value> = rows.into_iter().take(limit).cloned().collect();
    json!({ "ok": true, "items": items })
}

fn session_turns(key: &str, opts: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "items": [] }); }
    let doc = lock();
    let after = opts.get("afterId").and_then(|v| v.as_i64()).unwrap_or(0);
    let limit = opts.get("limit").and_then(|v| v.as_i64()).unwrap_or(2000).clamp(1, 5000) as usize;
    let items: Vec<Value> = doc.turns.iter()
        .filter(|t| t.get("session_id").and_then(|v| v.as_str()) == Some(key) && t.get("id").and_then(|v| v.as_i64()).unwrap_or(0) > after)
        .take(limit).cloned().collect();
    json!({ "ok": true, "items": items })
}

fn set_paused(paused: bool) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    doc.meta.insert("paused".into(), json!(paused));
    save(&doc);
    json!({ "ok": true, "paused": paused })
}

fn set_digest(enabled: bool) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    doc.meta.insert("digest_enabled".into(), json!(enabled));
    save(&doc);
    json!({ "ok": true, "enabled": enabled })
}

fn backup() -> Value {
    if store_path().is_none() { return off(); }
    let doc = lock();
    let stamp = util::now_iso().replace(':', "-").split('.').next().unwrap_or("").to_string();
    let path = util::user_data().join("memory-core").join("backups").join(format!("memory-{stamp}.json"));
    let ok = util::json_write(&path, &doc.to_value());
    json!({ "ok": ok, "path": if ok { json!(path.to_string_lossy()) } else { Value::Null } })
}

fn export_to(file: &str) -> Value {
    if store_path().is_none() { return off(); }
    let doc = lock();
    let path = std::path::PathBuf::from(file);
    let ok = util::json_write(&path, &doc.to_value());
    json!({ "ok": ok })
}

fn character_event(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let mut doc = lock();
    let id = doc.id();
    doc.events.push(json!({
        "id": id,
        "kind": clean(input.get("kind").and_then(|v| v.as_str()).unwrap_or("event")).chars().take(60).collect::<String>(),
        "text": clean(input.get("text").and_then(|v| v.as_str()).unwrap_or("")).chars().take(2000).collect::<String>(),
        "character_id": input.get("characterId").cloned().unwrap_or(Value::Null),
        "at": util::now_ms_i64(),
    }));
    save(&doc);
    json!({ "ok": true, "id": id })
}

fn character_events(filter: &Map<String, Value>) -> Value {
    if store_path().is_none() { return json!({ "ok": false, "enabled": false, "reason": "signed_out", "items": [] }); }
    let doc = lock();
    let limit = filter.get("limit").and_then(|v| v.as_i64()).unwrap_or(50).clamp(1, 500) as usize;
    let items: Vec<Value> = doc.events.iter().rev().take(limit).cloned().collect();
    json!({ "ok": true, "items": items })
}

fn session_ended(input: &Map<String, Value>) -> Value {
    if store_path().is_none() { return off(); }
    let channel = input.get("channel").and_then(|v| v.as_str()).unwrap_or("");
    let session_id = input.get("sessionId").and_then(|v| v.as_str()).unwrap_or("");
    let key = session_key(channel, session_id);
    let mut doc = lock();
    if let Some(s) = doc.sessions.iter_mut().find(|s| s.get("key").and_then(|v| v.as_str()) == Some(key.as_str())) {
        s["ended_at"] = json!(util::now_ms_i64());
    }
    save(&doc);
    json!({ "ok": true, "sessionKey": key })
}

// ── LLM relay (renderer runs the model) ────────────────────────────────────

fn relay_state() -> &'static Mutex<(bool, BTreeMap<String, Value>)> {
    static R: OnceLock<Mutex<(bool, BTreeMap<String, Value>)>> = OnceLock::new();
    R.get_or_init(|| Mutex::new((false, BTreeMap::new())))
}

fn llm_ready(app: &AppHandle, ready: bool) -> Value {
    let mut r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
    r.0 = ready;
    if !ready { r.1.clear(); }
    let _ = app;
    json!({ "ok": true })
}

fn llm_reply(input: &Map<String, Value>) -> Value {
    let id = input.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
    json!({ "ok": r.1.remove(&id).is_some() })
}

fn request_llm(app: &AppHandle, prompt: &str) -> Option<String> {
    {
        let r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
        if !r.0 { return None; }
    }
    let id = format!("llm-{}", util::now_ms());
    {
        let mut r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
        r.1.insert(id.clone(), json!({ "prompt": prompt, "at": util::now_ms_i64() }));
    }
    util::emit(app, "memory:llm-request", json!({ "id": id, "prompt": prompt }));
    let started = std::time::Instant::now();
    loop {
        {
            let mut r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = r.1.get(&id) {
                if let Some(text) = entry.get("reply").and_then(|v| v.as_str()) { return Some(text.to_string()); }
            } else {
                return None;
            }
        }
        if started.elapsed().as_secs() > 20 { return None; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let obj = util::arg_obj(args).cloned().unwrap_or_default();
    let id = || obj.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let value = match channel {
        "memory:status" => status(),
        "memory:append-turns" => append_turns(&obj),
        "memory:session-ended" => session_ended(&obj),
        "memory:set-busy" => json!({ "ok": true }),
        "memory:remember" => remember(&obj),
        "memory:forget-query" => forget_query(&obj),
        "memory:follow-up" => json!({ "ok": true, "handled": false }),
        "memory:recall" => recall(&obj),
        "memory:recall-pack" => recall_pack(&obj),
        "memory:recall-finish" => recall_finish(&obj),
        "memory:recall-usage" => json!({ "ok": true, "paused": lock().paused(), "packs": 0, "asksPerSession": 5 }),
        "memory:context" => context_block(&obj),
        "memory:due" => due(&obj),
        "memory:list" => list_memories(&obj),
        "memory:detail" => memory_detail(id()),
        "memory:update" => update_memory(id(), obj.get("patch").cloned().unwrap_or(Value::Null)),
        "memory:pin" => set_pinned(id(), obj.get("pinned").and_then(|v| v.as_bool()).unwrap_or(false)),
        "memory:forget" => forget_memory(id(), obj.get("hard").and_then(|v| v.as_bool()).unwrap_or(false)),
        "memory:intentions" => list_intentions(&obj),
        "memory:intention-add" => add_intention(&obj),
        "memory:intention-resolve" => resolve_intention(id(), obj.get("status").and_then(|v| v.as_str()).unwrap_or("")),
        "memory:sessions" => list_sessions(&obj),
        "memory:session-turns" => session_turns(obj.get("sessionKey").and_then(|v| v.as_str()).unwrap_or(""), &obj),
        "memory:set-paused" => set_paused(obj.get("paused").and_then(|v| v.as_bool()).unwrap_or(false)),
        "memory:set-digest" => set_digest(obj.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false)),
        "memory:backup" => backup(),
        "memory:export" => {
            let stamp = util::now_iso().split('T').next().unwrap_or("").to_string();
            let default = util::downloads().join(format!("stonic-memory-{stamp}.json"));
            export_to(obj.get("path").and_then(|v| v.as_str()).map(|s| s.to_string()).unwrap_or(default.to_string_lossy().to_string()).as_str())
        }
        "memory:character-event" => character_event(&obj),
        "memory:character-events" => character_events(&obj),
        "memory:llm-ready" => llm_ready(app, obj.get("ready").and_then(|v| v.as_bool()).unwrap_or(false)),
        "memory:llm-reply" => {
            {
                let mut r = relay_state().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(id) = obj.get("id").and_then(|v| v.as_str()) {
                    if let Some(entry) = r.1.get_mut(id) {
                        entry["reply"] = obj.get("text").cloned().unwrap_or(json!(""));
                    }
                }
            }
            llm_reply(&obj)
        }
        _ => return None,
    };
    Some(Ok(value))
}

/// Used by the digest pipeline when a model becomes available.
pub fn has_llm() -> bool { relay_state().lock().map(|r| r.0).unwrap_or(false) }

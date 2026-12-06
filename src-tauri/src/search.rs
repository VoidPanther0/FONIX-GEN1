//! Web search (`web-search` IPC).
//!
//! Port of `Stonic/services/web-search.js` (provider chain, request bodies,
//! parsing, length limits, timeouts and the per-key Gemini memory) plus the
//! `web-search` handler from `Stonic/main/ipc/system-handlers.js`, which is the
//! channel the renderer actually calls.
//!
//! Provider order (the first one that answers wins):
//!
//!   1. Gemini with the user's key (`secret_key.json`). Same three models, in
//!      the same order, each with its own `thinkingConfig`:
//!        gemini-3.5-flash-lite { thinkingLevel: "minimal" }
//!        gemini-2.5-flash      { thinkingBudget: 0 }
//!        gemini-3.8-flash      { thinkingLevel: "low" }
//!      The model that worked is remembered for that key, and a key that cannot
//!      search at all is skipped for 10 minutes (same `memory` map as the JS,
//!      keyed by a SHA-256 fingerprint — the key itself is never stored).
//!   2. Claude through OpenRouter (`openrouter_key.json`) with the `web` plugin.
//!   3. Grok (`grok_key.json`) with xAI live search.
//!   4. Groq (`groq_key.json`) with the compound model's built-in web search.
//!
//! Keys 3 and 4 are not used by the Electron search service (it only had
//! Gemini/Anthropic/OpenRouter), but they are stored by the desktop app under
//! those two files, so they are the last two rungs of the same ladder.
//!
//! Reply shape: `{ success: true, answer, sources }`, sources being
//! `{ title, url, uri }` (the IPC handler used `url`, web-search.js used `uri`;
//! both are present so either reader works). Failures answer
//! `{ success: false, error, code }`; a build with no key at all answers the
//! exact Electron message. Nothing here panics on bad input.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

// ── tunables (same numbers as web-search.js) ─────────────────────────────────

const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";
// Claude is reached through OpenRouter: the desktop app stores no Anthropic
// key of its own, only openrouter_key.json.
const OPENROUTER_URL: &str = "https://openrouter.ai/api/v1/chat/completions";
const OPENROUTER_SEARCH_MODEL: &str = "anthropic/claude-haiku-5.5";
const GROK_URL: &str = "https://api.x.ai/v1/chat/completions";
const GROK_SEARCH_MODEL: &str = "grok-4-fast";
const GROQ_URL: &str = "https://api.groq.com/openai/v1/chat/completions";
const GROQ_SEARCH_MODEL: &str = "groq/compound-mini";

const GEMINI_TIMEOUT_MS: u64 = 15 * 1000;
const CLAUDE_TIMEOUT_MS: u64 = 35 * 1000;

const MAX_QUERY_CHARS: usize = 500;
const MAX_RESULT_CHARS: usize = 3000;
const MAX_SOURCES: usize = 5;
/// The IPC handler returned at most ten sources to the UI.
const MAX_RETURNED_SOURCES: usize = 10;

/// A key that cannot search is left alone for ten minutes (web-search.js).
const GEMINI_SKIP_MS: u128 = 10 * 60 * 1000;
const MAX_MEMORY: usize = 20;

// ── types ────────────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct Source {
    title: String,
    uri: String,
}

struct Hit {
    text: String,
    sources: Vec<Source>,
}

/// A provider that could not answer. `network` is web-search.js's "status 0":
/// the request never got an answer, so every other provider would fail too.
struct Fail {
    network: bool,
    reason: String,
}

/// The whole chain could not answer.
struct Failure {
    code: &'static str,
    reason: String,
}

#[derive(Clone, Default)]
struct KeyMemo {
    model: Option<String>,
    skip_until: u128,
    reason: String,
    bad_key: bool,
}

struct Keys {
    gemini: String,
    openrouter: String,
    grok: String,
    groq: String,
}

impl Keys {
    fn load() -> Self {
        let mut gemini = util::read_key(
            &util::secret_key_path(),
            &["geminiKey", "apiKey", "geminiApiKey", "key"],
        );
        // system-handlers.js allowed GEMINI_API_KEY only outside a packaged app.
        if gemini.is_empty() && cfg!(debug_assertions) {
            gemini = std::env::var("GEMINI_API_KEY").unwrap_or_default().trim().to_string();
        }
        Keys {
            gemini,
            openrouter: util::read_key(&util::openrouter_key_path(), &["apiKey", "openrouterKey"]),
            grok: util::read_key(&util::grok_key_path(), &["apiKey", "grokKey"]),
            groq: util::read_key(&util::groq_key_path(), &["apiKey", "groqKey"]),
        }
    }

    fn any(&self) -> bool {
        !(self.gemini.is_empty()
            && self.openrouter.is_empty()
            && self.grok.is_empty()
            && self.groq.is_empty())
    }
}

// ── entry point ──────────────────────────────────────────────────────────────

pub async fn dispatch(
    _app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    if channel != "web-search" {
        return None;
    }
    Some(Ok(run(args).await))
}

/// One plain web-search answer for another module (voice beta's tool).
pub async fn plain(query: &str) -> Value {
    run(&[json!({ "query": query })]).await
}

async fn run(args: &[Value]) -> Value {
    let raw = match args.first() {
        Some(Value::String(s)) => s.clone(),
        _ => util::arg_str(args, "query"),
    };
    let query = clean_query(&raw);
    if query.is_empty() {
        return json!({ "success": false, "error": "Web search failed: empty query." });
    }

    let keys = Keys::load();
    if !keys.any() {
        // Same string the Electron handler returned; a JS reader checks .error.
        return json!({
            "success": false,
            "error": "Gemini API Key not configured. Please add it in Settings.",
            "code": "search_no_key",
        });
    }

    match search_with_keys(&keys, &query).await {
        Ok(hit) => {
            let answer = format_result(&hit.text, &hit.sources);
            let sources: Vec<Value> = hit
                .sources
                .iter()
                .take(MAX_RETURNED_SOURCES)
                .map(source_json)
                .collect();
            json!({ "success": true, "answer": answer, "sources": sources })
        }
        Err(failure) => json!({
            "success": false,
            "error": format!("Web search failed: {}", short_message(&failure.reason, 400)),
            "code": failure.code,
        }),
    }
}

// ── chain ────────────────────────────────────────────────────────────────────

async fn search_with_keys(keys: &Keys, query: &str) -> Result<Hit, Failure> {
    let mut reasons: Vec<String> = Vec::new();
    let mut network = false;

    if !keys.gemini.is_empty() {
        match search_gemini(&keys.gemini, query).await {
            Ok(hit) => return Ok(hit),
            Err(fail) => {
                network = fail.network;
                reasons.push(format!("Gemini key — {}", fail.reason));
            }
        }
    }

    // Claude is billed to the user's Claude account, so it is only used with
    // the key the brain itself runs on — here the OpenRouter key.
    if !network && !keys.openrouter.is_empty() {
        match search_openrouter(&keys.openrouter, query).await {
            Ok(hit) => return Ok(hit),
            Err(fail) => {
                network = fail.network;
                reasons.push(fail.reason);
            }
        }
    }

    if !network && !keys.grok.is_empty() {
        match search_grok(&keys.grok, query).await {
            Ok(hit) => return Ok(hit),
            Err(fail) => {
                network = fail.network;
                reasons.push(fail.reason);
            }
        }
    }

    if !network && !keys.groq.is_empty() {
        match search_groq(&keys.groq, query).await {
            Ok(hit) => return Ok(hit),
            Err(fail) => {
                network = fail.network;
                reasons.push(fail.reason);
            }
        }
    }

    if network {
        return Err(Failure {
            code: "search_network",
            reason: if reasons.is_empty() { "network".into() } else { reasons.join(" | ") },
        });
    }
    if !keys.any() {
        return Err(Failure { code: "search_no_key", reason: "no Gemini or Claude key".into() });
    }
    Err(Failure {
        code: "search_unavailable",
        reason: if reasons.is_empty() { "no provider answered".into() } else { reasons.join(" | ") },
    })
}

// ── Gemini ───────────────────────────────────────────────────────────────────

fn gemini_models() -> Vec<(&'static str, Value)> {
    vec![
        ("gemini-3.5-flash-lite", json!({ "thinkingLevel": "minimal" })),
        ("gemini-2.5-flash", json!({ "thinkingBudget": 0 })),
        ("gemini-3.8-flash", json!({ "thinkingLevel": "low" })),
    ]
}

fn ordered_models(preferred: Option<&str>) -> Vec<(&'static str, Value)> {
    let mut models = gemini_models();
    if let Some(name) = preferred {
        if let Some(pos) = models.iter().position(|(m, _)| *m == name) {
            let entry = models.remove(pos);
            models.insert(0, entry);
        }
    }
    models
}

async fn search_gemini(key: &str, query: &str) -> Result<Hit, Fail> {
    let id = fingerprint(key);
    let now = util::now_ms();
    let memo = memo_get(&id);
    if let Some(m) = &memo {
        if m.skip_until > now {
            let reason = if m.reason.is_empty() { "skipped".to_string() } else { m.reason.clone() };
            return Err(Fail {
                network: false,
                reason: if m.bad_key { format!("key rejected ({reason})") } else { reason },
            });
        }
    }

    let preferred = memo.as_ref().and_then(|m| m.model.clone());
    let mut failures: Vec<String> = Vec::new();
    let mut bad_key = false;

    for (model, thinking) in ordered_models(preferred.as_deref()) {
        let body = json!({
            "contents": [{ "role": "user", "parts": [{ "text": query }] }],
            "tools": [{ "googleSearch": {} }],
            "generationConfig": { "thinkingConfig": thinking },
        });
        let url = format!("{GEMINI_BASE}/models/{model}:generateContent");
        let res = post_json(&url, &[("x-goog-api-key", key)], &body, GEMINI_TIMEOUT_MS).await;

        if res.status == 0 {
            // Google was never reached (internet / timeout); another model would
            // wait at the same door. Nothing is memoised: it is not the key.
            return Err(Fail {
                network: true,
                reason: format!("Google did not answer ({})", short_message(&res.error, 220)),
            });
        }
        if res.status == 200 {
            if let Some(data) = res.data.as_ref() {
                let (text, sources) = parse_gemini(data);
                if !text.is_empty() {
                    memo_set(
                        &id,
                        KeyMemo { model: Some(model.to_string()), ..Default::default() },
                    );
                    return Ok(Hit { text, sources });
                }
            }
            failures.push(format!("{model}: empty answer"));
            continue;
        }

        let message = res
            .data
            .as_ref()
            .and_then(|d| d.pointer("/error/message"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        failures.push(format!("{model}: {} {}", res.status, short_message(message, 220)));
        if is_bad_key(res.data.as_ref()) {
            bad_key = true;
            break;
        }
    }

    let reason = failures.join(" | ");
    memo_set(
        &id,
        KeyMemo {
            model: preferred,
            skip_until: now + GEMINI_SKIP_MS,
            reason: reason.clone(),
            bad_key,
        },
    );
    Err(Fail { network: false, reason })
}

/// Google says the key itself is wrong/blocked — every model would say the same.
fn is_bad_key(data: Option<&Value>) -> bool {
    let Some(data) = data else { return false };
    let error = data.get("error").unwrap_or(&Value::Null);
    let details = error.get("details").map(|d| d.to_string()).unwrap_or_default();
    let message = format!(
        "{} {} {}",
        error.get("status").and_then(|s| s.as_str()).unwrap_or(""),
        error.get("message").and_then(|s| s.as_str()).unwrap_or(""),
        details
    )
    .to_ascii_lowercase();
    [
        "api_key_invalid",
        "api key not valid",
        "api key expired",
        "api_key_service_blocked",
        "leaked",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

fn parse_gemini(data: &Value) -> (String, Vec<Source>) {
    let candidate = data.pointer("/candidates/0");
    let mut text = String::new();
    if let Some(parts) = candidate
        .and_then(|c| c.pointer("/content/parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            // Thinking parts are not the answer.
            if part.get("thought").and_then(|t| t.as_bool()).unwrap_or(false) {
                continue;
            }
            if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                text.push_str(t);
            }
        }
    }

    let mut sources = Vec::new();
    if let Some(chunks) = candidate
        .and_then(|c| c.pointer("/groundingMetadata/groundingChunks"))
        .and_then(|c| c.as_array())
    {
        for chunk in chunks {
            let Some(web) = chunk.get("web") else { continue };
            push_citation(&mut sources, web.get("uri"), web.get("title"));
        }
    }
    (text.trim().to_string(), sources)
}

// ── Claude on OpenRouter ─────────────────────────────────────────────────────

async fn search_openrouter(key: &str, query: &str) -> Result<Hit, Fail> {
    let auth = format!("Bearer {key}");
    let body = json!({
        "model": OPENROUTER_SEARCH_MODEL,
        "max_tokens": 2048,
        "plugins": [{ "id": "web", "max_results": MAX_SOURCES }],
        "messages": [
            { "role": "system", "content": search_instruction() },
            { "role": "user", "content": query },
        ],
    });
    let res = post_json(
        OPENROUTER_URL,
        &[
            ("authorization", &auth),
            ("HTTP-Referer", "http://localhost:45678"),
            ("X-Title", "Fonix"),
        ],
        &body,
        CLAUDE_TIMEOUT_MS,
    )
    .await;

    if res.status != 200 {
        return Err(Fail {
            network: res.status == 0,
            reason: format!(
                "OpenRouter: {} {}",
                if res.status == 0 { String::new() } else { res.status.to_string() },
                short_message(&error_text(&res), 220)
            )
            .trim()
            .to_string(),
        });
    }

    let message = res.data.as_ref().and_then(|d| d.pointer("/choices/0/message"));
    let text = content_text(message.and_then(|m| m.get("content")));
    let mut sources = Vec::new();
    if let Some(notes) = message.and_then(|m| m.get("annotations")).and_then(|a| a.as_array()) {
        for note in notes {
            if note.get("type").and_then(|t| t.as_str()) != Some("url_citation") {
                continue;
            }
            if let Some(cite) = note.get("url_citation") {
                push_citation(&mut sources, cite.get("url"), cite.get("title"));
            }
        }
    }
    if text.is_empty() {
        return Err(Fail { network: false, reason: "OpenRouter web search: empty answer".into() });
    }
    Ok(Hit { text, sources })
}

// ── Grok (xAI live search) ───────────────────────────────────────────────────

async fn search_grok(key: &str, query: &str) -> Result<Hit, Fail> {
    let auth = format!("Bearer {key}");
    let body = json!({
        "model": GROK_SEARCH_MODEL,
        "max_tokens": 2048,
        "search_parameters": {
            "mode": "on",
            "return_citations": true,
            "sources": [{ "type": "web" }],
        },
        "messages": [
            { "role": "system", "content": search_instruction() },
            { "role": "user", "content": query },
        ],
    });
    let res = post_json(GROK_URL, &[("authorization", &auth)], &body, CLAUDE_TIMEOUT_MS).await;
    if res.status != 200 {
        return Err(Fail {
            network: res.status == 0,
            reason: format!(
                "Grok: {} {}",
                if res.status == 0 { String::new() } else { res.status.to_string() },
                short_message(&error_text(&res), 220)
            )
            .trim()
            .to_string(),
        });
    }
    let (text, sources) = parse_chat(res.data.as_ref());
    if text.is_empty() {
        return Err(Fail { network: false, reason: "Grok web search: empty answer".into() });
    }
    Ok(Hit { text, sources })
}

// ── Groq (compound model, built-in web search) ───────────────────────────────

async fn search_groq(key: &str, query: &str) -> Result<Hit, Fail> {
    let auth = format!("Bearer {key}");
    let body = json!({
        "model": GROQ_SEARCH_MODEL,
        "max_tokens": 2048,
        "messages": [
            { "role": "system", "content": search_instruction() },
            { "role": "user", "content": query },
        ],
    });
    let res = post_json(GROQ_URL, &[("authorization", &auth)], &body, CLAUDE_TIMEOUT_MS).await;
    if res.status != 200 {
        return Err(Fail {
            network: res.status == 0,
            reason: format!(
                "Groq: {} {}",
                if res.status == 0 { String::new() } else { res.status.to_string() },
                short_message(&error_text(&res), 220)
            )
            .trim()
            .to_string(),
        });
    }
    let (text, sources) = parse_chat(res.data.as_ref());
    if text.is_empty() {
        return Err(Fail { network: false, reason: "Groq web search: empty answer".into() });
    }
    Ok(Hit { text, sources })
}

// ── shared parsing ───────────────────────────────────────────────────────────

/// OpenAI-compatible chat completion (Grok, Groq): content plus any citation
/// list / annotations / executed search results the provider returned.
fn parse_chat(data: Option<&Value>) -> (String, Vec<Source>) {
    let Some(data) = data else { return (String::new(), Vec::new()) };
    let message = data.pointer("/choices/0/message");
    let text = content_text(message.and_then(|m| m.get("content")));

    let mut sources = Vec::new();
    if let Some(notes) = message.and_then(|m| m.get("annotations")).and_then(|a| a.as_array()) {
        for note in notes {
            if note.get("type").and_then(|t| t.as_str()) == Some("url_citation") {
                if let Some(cite) = note.get("url_citation") {
                    push_citation(&mut sources, cite.get("url"), cite.get("title"));
                }
            }
        }
    }
    if let Some(citations) = data
        .get("citations")
        .or_else(|| message.and_then(|m| m.get("citations")))
        .and_then(|c| c.as_array())
    {
        for citation in citations {
            match citation {
                Value::String(url) => push_citation(&mut sources, Some(&Value::String(url.clone())), None),
                _ => push_citation(&mut sources, citation.get("url").or_else(|| citation.get("link")), citation.get("title")),
            }
        }
    }
    if let Some(tools) = message.and_then(|m| m.get("executed_tools")).and_then(|t| t.as_array()) {
        for tool in tools {
            let Some(results) = tool.get("search_results").and_then(|r| r.as_array()) else { continue };
            for result in results {
                push_citation(&mut sources, result.get("url"), result.get("title"));
            }
        }
    }
    (text, sources)
}

fn content_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for part in parts {
                if let Some(t) = part.get("text").and_then(|t| t.as_str()) {
                    out.push_str(t);
                }
            }
            out.trim().to_string()
        }
        _ => String::new(),
    }
}

fn push_citation(out: &mut Vec<Source>, url: Option<&Value>, title: Option<&Value>) {
    let Some(url) = url.and_then(|u| u.as_str()).map(|u| u.trim()).filter(|u| !u.is_empty()) else {
        return;
    };
    if out.iter().any(|s| s.uri == url) {
        return;
    }
    let title = title.and_then(|t| t.as_str()).unwrap_or(url);
    out.push(Source { title: short_message(title, 80), uri: url.to_string() });
}

fn source_json(source: &Source) -> Value {
    // `url` is what the IPC handler sent, `uri` what web-search.js used.
    json!({ "title": source.title, "url": source.uri, "uri": source.uri })
}

fn error_text(res: &Post) -> String {
    res.data
        .as_ref()
        .and_then(|d| d.pointer("/error/message"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| res.error.clone())
}

// ── HTTP ─────────────────────────────────────────────────────────────────────

struct Post {
    /// 0 = no answer (network / timeout), exactly like web-search.js.
    status: u16,
    data: Option<Value>,
    error: String,
}

async fn post_json(url: &str, headers: &[(&str, &str)], body: &Value, timeout_ms: u64) -> Post {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
    {
        Ok(client) => client,
        Err(e) => return Post { status: 0, data: None, error: e.to_string() },
    };
    let mut request = client.post(url).json(body);
    for (key, value) in headers {
        request = request.header(*key, *value);
    }
    match request.send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let raw = response.text().await.unwrap_or_default();
            let data = if raw.trim().is_empty() {
                None
            } else {
                serde_json::from_str::<Value>(&raw).ok()
            };
            Post { status, data, error: String::new() }
        }
        Err(e) => Post {
            status: 0,
            data: None,
            error: if e.is_timeout() { "timed out".to_string() } else { e.to_string() },
        },
    }
}

// ── text helpers ─────────────────────────────────────────────────────────────

fn clean_query(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(MAX_QUERY_CHARS).collect()
}

fn short_message(raw: &str, limit: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(limit).collect()
}

fn format_result(text: &str, sources: &[Source]) -> String {
    let list = sources
        .iter()
        .filter(|s| !s.uri.is_empty())
        .take(MAX_SOURCES)
        .map(|s| {
            let title = if s.title.is_empty() { &s.uri } else { &s.title };
            format!("• {title}: {}", s.uri)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    let full = if list.is_empty() { text.to_string() } else { format!("{text}\n\nSources:\n{list}") };
    if full.chars().count() > MAX_RESULT_CHARS {
        let cut: String = full.chars().take(MAX_RESULT_CHARS).collect();
        format!("{cut}\n[...truncated]")
    } else {
        full
    }
}

fn search_instruction() -> String {
    format!(
        "You look things up on the web for a voice assistant. Today is {}. \
         Search the web, then answer the question in a few short sentences with the key facts \
         (names, numbers, dates, places). Base the answer on what the search found, and say \
         plainly when the search did not find it.",
        today_long()
    )
}

fn today_long() -> String {
    let secs = (util::now_ms() / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let weekday = ["Thursday", "Friday", "Saturday", "Sunday", "Monday", "Tuesday", "Wednesday"]
        [days.rem_euclid(7) as usize];
    let (year, month, day) = civil_from_days(days);
    let months = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let name = months.get((month.saturating_sub(1)) as usize).copied().unwrap_or("January");
    format!("{weekday}, {name} {day}, {year}")
}

fn civil_from_days(z0: i64) -> (i64, u32, u32) {
    let z = z0 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (y, m, d)
}

// ── per-key memory (web-search.js `memory` map) ──────────────────────────────

fn memory() -> &'static Mutex<Vec<(String, KeyMemo)>> {
    static MEMORY: OnceLock<Mutex<Vec<(String, KeyMemo)>>> = OnceLock::new();
    MEMORY.get_or_init(|| Mutex::new(Vec::new()))
}

fn fingerprint(key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

fn memo_get(id: &str) -> Option<KeyMemo> {
    let guard = memory().lock().unwrap_or_else(|e| e.into_inner());
    guard.iter().find(|(k, _)| k == id).map(|(_, v)| v.clone())
}

fn memo_set(id: &str, value: KeyMemo) {
    let mut guard = memory().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|(k, _)| k != id);
    guard.push((id.to_string(), value));
    while guard.len() > MAX_MEMORY {
        guard.remove(0);
    }
}

/// Only used by tests in the JS build; kept so a future diagnostics channel can
/// forget a key without a restart.
#[allow(dead_code)]
fn forget_all() {
    if let Ok(mut guard) = memory().lock() {
        guard.clear();
    }
}

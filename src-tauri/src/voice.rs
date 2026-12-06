//! Fonix Voice (Beta) — port of `Stonic/services/voice-beta-manager.js` and
//! `Stonic/main/ipc/voice-beta-handlers.js`.
//!
//! This module owns the Python voice engine (`resources/stonic-voice/server.py`
//! on the bundled `voice-runtime` venv): its process, its one-time token, the
//! HTTP calls to `127.0.0.1:<port>` and the JSON lines it prints on stdout
//! (`ready`, `screen`, `work`, `visual`, `world`, `soul`, `run`). The renderer
//! keeps the microphone, WebRTC and the UI, exactly as in Electron.
//!
//! Settings live in `voice_beta.json` through the same DPAPI object store as
//! before. The cloud gateway is not configured in this build (Electron's
//! `getCloudAccess` answered `cloud_unavailable`), so the engine runs on the
//! user's own keys.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Map, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const PROVIDERS: [&str; 5] = ["anthropic", "gemini", "groq", "openrouter", "grok"];
const THINKING: [&str; 3] = ["low", "medium", "high"];
const MODES: [&str; 2] = ["cloud", "custom"];
const VOICES: [&str; 2] = ["live", "tts"];
const KEY_NAMES: [&str; 6] = ["gemini", "geminiBackup", "anthropic", "groq", "openrouter", "grok"];
const MAX_KEY_CHARS: usize = 400;
const MAX_PROMPT_CHARS: usize = 6000;
const MAX_AGENT_TOOLS: usize = 40;
const MAX_AGENT_MEMORY_CHARS: usize = 40000;
const MAX_AWARENESS_CHARS: usize = 8000;
const MAX_HISTORY_TURNS: usize = 40;
const MAX_HISTORY_TURN_CHARS: usize = 1500;
const MAX_WORK_TEXT_CHARS: usize = 8000;
const START_TIMEOUT_MS: u64 = 5 * 60 * 1000;
const REQUEST_TIMEOUT_MS: u64 = 20_000;
const MAX_ATTACHMENTS: usize = 5;
const MAX_ATTACHMENT_BYTES: usize = 50 * 1024 * 1024;
const ATTACHMENT_KEEP_MS: i64 = 14 * 24 * 60 * 60 * 1000;

fn defaults() -> Map<String, Value> {
    json!({
        "anthropic": "claude-haiku-5-5",
        "gemini": "gemini-3.5-flash-lite",
        "groq": "openai/gpt-oss-120b",
        "grok": "grok-4",
        "openrouter": "anthropic/claude-haiku-5.5",
    }).as_object().cloned().unwrap_or_default()
}

fn json_str(v: &Value, key: &str) -> String { v.get(key).and_then(|x| x.as_str()).unwrap_or("").to_string() }

fn clean(value: &str, limit: usize) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(limit).collect()
}

fn clean_key(value: &str) -> String {
    value.chars().filter(|c| !c.is_whitespace()).take(MAX_KEY_CHARS).collect()
}

fn hint(key: &str) -> String {
    if key.is_empty() { String::new() } else {
        format!("…{}", key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<String>())
    }
}

fn config_path() -> PathBuf { util::user_data().join("voice_beta.json") }

fn read_config() -> Value {
    let stored = crate::localdata::read_key_object(&config_path()).unwrap_or_default();
    let stored = Value::Object(stored);
    let mut keys = Map::new();
    for name in KEY_NAMES {
        keys.insert(name.to_string(), json!(clean_key(stored.pointer(&format!("/keys/{name}")).and_then(|v| v.as_str()).unwrap_or(""))));
    }
    let mut models = defaults();
    for provider in PROVIDERS {
        let model = clean(json_str(stored.pointer("/models").unwrap_or(&Value::Null), provider).as_str(), 120);
        let chosen = if model_ok(provider, &model) { json!(model) } else { defaults().get(provider).cloned().unwrap_or(json!("")) };
        models.insert(provider.to_string(), chosen);
    }
    let pick = |path: &str, allowed: &[&str], dflt: Value| -> Value {
        let raw = stored.pointer(path).cloned().unwrap_or(Value::Null);
        match raw.as_str() {
            Some(s) if allowed.contains(&s) => json!(s),
            _ => dflt,
        }
    };
    let provider = stored.get("provider").and_then(|v| v.as_str()).filter(|p| PROVIDERS.contains(p)).map(|p| json!(p)).unwrap_or(Value::Null);
    json!({
        "keys": keys,
        "provider": provider,
        "models": models,
        "thinking": pick("/thinking", &THINKING, json!("low")),
        "mode": pick("/mode", &MODES, Value::Null),
        "voice": pick("/voice", &VOICES, json!("live")),
        "screen": Value::Null,
        "captions": stored.get("captions").and_then(|v| v.as_bool()).unwrap_or(true),
        "stayQuiet": stored.get("stayQuiet").and_then(|v| v.as_bool()).unwrap_or(false),
        "characterId": stored.get("characterId").and_then(|v| v.as_str()).filter(|s| character_id_ok(s)).map(|s| json!(s)).unwrap_or(Value::Null),
    })
}

fn model_ok(provider: &str, model: &str) -> bool {
    let id_ok = !model.is_empty() && model.len() <= 120
        && model.chars().all(|c| c.is_ascii_alphanumeric() || "._:/@-".contains(c));
    if !id_ok { return false; }
    let lower = model.to_ascii_lowercase();
    if provider == "openrouter" && !(lower.starts_with("anthropic/")
        || ["moonshotai/kimi-k3.1-pro", "nvidia/nemotron-3-ultra-550b-a55b", "nvidia/nemotron-3-ultra-550b-a55b:free"].contains(&lower.as_str())) { return false; }
    if provider == "gemini" && !lower.starts_with("gemini-") { return false; }
    true
}

fn character_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn app_gemini_key() -> String { util::read_key(&util::secret_key_path(), &["apiKey", "geminiApiKey", "key"]) }
fn app_openrouter_key() -> String { util::read_key(&util::openrouter_key_path(), &["apiKey"]) }
fn app_groq_key() -> String { util::read_key(&util::groq_key_path(), &["apiKey"]) }
fn app_grok_key() -> String { util::read_key(&util::grok_key_path(), &["apiKey"]) }

fn key_of(config: &Value, name: &str) -> String { json_str(config.pointer("/keys").unwrap_or(&Value::Null), name) }

fn gemini_key(config: &Value) -> (String, Option<&'static str>) {
    let app = clean_key(&app_gemini_key());
    if !app.is_empty() { return (app, Some("stonic")); }
    let own = key_of(config, "gemini");
    if own.is_empty() { (String::new(), None) } else { (own, Some("beta")) }
}

fn openrouter_key(config: &Value) -> (String, Option<&'static str>) {
    let app = clean_key(&app_openrouter_key());
    if !app.is_empty() { return (app, Some("stonic")); }
    let own = key_of(config, "openrouter");
    if own.is_empty() { (String::new(), None) } else { (own, Some("beta")) }
}

fn brain_key(config: &Value, provider: &str) -> String {
    match provider {
        "gemini" => gemini_key(config).0,
        "openrouter" => openrouter_key(config).0,
        "grok" => { let app = clean_key(&app_grok_key()); if app.is_empty() { key_of(config, "grok") } else { app } }
        "groq" => { let app = clean_key(&app_groq_key()); if app.is_empty() { key_of(config, "groq") } else { app } }
        other => key_of(config, other),
    }
}

fn provider(config: &Value) -> String {
    if let Some(p) = config.get("provider").and_then(|v| v.as_str()) {
        if PROVIDERS.contains(&p) { return p.to_string(); }
    }
    if !key_of(config, "anthropic").is_empty() { return "anthropic".into(); }
    "gemini".into()
}

fn acts(config: &Value, provider: &str) -> bool {
    if provider == "anthropic" || provider == "gemini" { return true; }
    provider == "openrouter" && {
        let model = json_str(config.pointer("/models").unwrap_or(&Value::Null), "openrouter");
        model.to_ascii_lowercase().starts_with("anthropic/")
    }
}

fn cloud_state() -> Value {
    json!({ "signedIn": crate::account::load_session().is_some(), "active": false })
}

fn mode_of(config: &Value) -> String {
    if let Some(m) = config.get("mode").and_then(|v| v.as_str()) {
        if MODES.contains(&m) { return m.to_string(); }
    }
    if cloud_state().get("active").and_then(|v| v.as_bool()).unwrap_or(false) { "cloud".into() } else { "custom".into() }
}

fn missing_keys(config: &Value) -> Vec<String> {
    if mode_of(config) == "cloud" { return Vec::new(); }
    let provider = provider(config);
    let mut missing = Vec::new();
    if gemini_key(config).0.is_empty() { missing.push("gemini".to_string()); }
    if brain_key(config, &provider).is_empty() && !missing.contains(&provider) { missing.push(provider); }
    missing
}

fn get_config() -> Value {
    let config = read_config();
    let gemini = gemini_key(&config);
    let missing = missing_keys(&config);
    let mode = mode_of(&config);
    let cloud = cloud_state();
    let openrouter = openrouter_key(&config);
    let provider = provider(&config);
    let groq = { let app = clean_key(&app_groq_key()); if app.is_empty() { key_of(&config, "groq") } else { app } };
    let grok = { let app = clean_key(&app_grok_key()); if app.is_empty() { key_of(&config, "grok") } else { app } };
    let ready = if mode == "cloud" { cloud.get("signedIn").and_then(|v| v.as_bool()).unwrap_or(false) } else { missing.is_empty() };
    json!({
        "ok": true,
        "mode": mode,
        "modeChosen": config.get("mode").map(|v| !v.is_null()).unwrap_or(false),
        "voice": config.get("voice").cloned().unwrap_or(json!("live")),
        "screen": { "aim": "claude", "chosen": false },
        "cloud": cloud,
        "keys": {
            "gemini": { "set": !gemini.0.is_empty(), "hint": hint(&gemini.0), "source": gemini.1 },
            "geminiBackup": { "set": !key_of(&config, "geminiBackup").is_empty(), "hint": hint(&key_of(&config, "geminiBackup")) },
            "anthropic": { "set": !key_of(&config, "anthropic").is_empty(), "hint": hint(&key_of(&config, "anthropic")) },
            "groq": { "set": !groq.is_empty(), "hint": hint(&groq) },
            "grok": { "set": !grok.is_empty(), "hint": hint(&grok) },
            "openrouter": { "set": !openrouter.0.is_empty(), "hint": hint(&openrouter.0), "source": openrouter.1 },
        },
        "provider": provider,
        "availableProviders": PROVIDERS,
        "models": config.get("models").cloned().unwrap_or(json!({})),
        "thinking": config.get("thinking").cloned().unwrap_or(json!("low")),
        "captions": config.get("captions").cloned().unwrap_or(json!(true)),
        "stayQuiet": config.get("stayQuiet").cloned().unwrap_or(json!(false)),
        "characterId": config.get("characterId").cloned().unwrap_or(Value::Null),
        "missing": missing,
        "ready": ready,
    })
}

fn save_config(patch: &Value) -> Value {
    let config = read_config();
    let mut stored = config.clone();
    if let Some(obj) = stored.as_object_mut() {
        if let Some(keys) = patch.get("keys").and_then(|v| v.as_object()) {
            let mut next = keys.clone();
            for name in KEY_NAMES {
                if let Some(value) = keys.get(name).and_then(|v| v.as_str()) {
                    next.insert(name.to_string(), json!(clean_key(value)));
                }
            }
            obj.insert("keys".into(), Value::Object(next));
        }
        if let Some(p) = patch.get("provider") {
            if !p.as_str().map(|s| PROVIDERS.contains(&s)).unwrap_or(false) { return json!({ "ok": false, "code": "bad_provider" }); }
            obj.insert("provider".into(), p.clone());
        }
        if let Some(models) = patch.get("models").and_then(|v| v.as_object()) {
            let mut next = config.get("models").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            for provider in PROVIDERS {
                let Some(model) = models.get(provider) else { continue };
                let text = clean(model.as_str().unwrap_or(""), 120);
                if !model_ok(provider, &text) { return json!({ "ok": false, "code": "bad_model" }); }
                next.insert(provider.to_string(), json!(text));
            }
            obj.insert("models".into(), Value::Object(next));
        }
        for (key, allowed) in [("thinking", &THINKING[..]), ("mode", &MODES[..]), ("voice", &VOICES[..])] {
            if let Some(value) = patch.get(key) {
                let text = value.as_str().unwrap_or("");
                if !allowed.contains(&text) { return json!({ "ok": false, "code": format!("bad_{key}") }); }
                obj.insert(key.into(), json!(text));
            }
        }
        if let Some(value) = patch.get("captions") { obj.insert("captions".into(), json!(value.as_bool().unwrap_or(false))); }
        if let Some(value) = patch.get("stayQuiet") {
            if !value.is_boolean() { return json!({ "ok": false, "code": "bad_stay_quiet" }); }
            obj.insert("stayQuiet".into(), value.clone());
        }
        if let Some(value) = patch.get("characterId") {
            let id = value.as_str().unwrap_or("");
            obj.insert("characterId".into(), if character_id_ok(id) { json!(id) } else { Value::Null });
        }
    }
    let mut written = Map::new();
    written.insert("version".into(), json!(1));
    written.insert("updatedAt".into(), json!(util::now_ms_i64()));
    if let Some(obj) = stored.as_object() {
        for (k, v) in obj {
            if k != "screen" { written.insert(k.clone(), v.clone()); }
        }
    }
    if !crate::localdata::write_key_object(&config_path(), &Value::Object(written)) {
        return json!({ "ok": false, "code": "save_failed" });
    }
    get_config()
}

// ── engine process ─────────────────────────────────────────────────────────

struct Engine {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    port: Option<u16>,
    token: Option<String>,
    state: &'static str,
    error: Option<Value>,
    generation: u64,
    session: Option<(String, Option<String>)>,
}

fn engine() -> &'static Mutex<Engine> {
    static E: OnceLock<Mutex<Engine>> = OnceLock::new();
    E.get_or_init(|| Mutex::new(Engine {
        child: None, stdin: None, port: None, token: None, state: "stopped", error: None, generation: 0, session: None,
    }))
}

fn elock() -> std::sync::MutexGuard<'static, Engine> { engine().lock().unwrap_or_else(|e| e.into_inner()) }

fn runtime_root() -> Option<PathBuf> {
    for base in [std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())), std::env::current_dir().ok()] {
        let Some(base) = base else { continue };
        for candidate in [base.join("voice-runtime"), base.join("resources").join("voice-runtime")] {
            if candidate.exists() { return Some(candidate); }
        }
    }
    None
}

fn python_path() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("STONIC_VOICE_PYTHON") {
        let p = PathBuf::from(custom);
        if p.exists() { return Some(p); }
    }
    let root = runtime_root()?;
    let p = root.join("venv").join("Scripts").join("python.exe");
    if p.exists() { Some(p) } else { None }
}

fn server_script() -> Option<PathBuf> {
    for base in [std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())), std::env::current_dir().ok()] {
        let Some(base) = base else { continue };
        for candidate in [base.join("stonic-voice").join("server.py"), base.join("resources").join("stonic-voice").join("server.py")] {
            if candidate.exists() { return Some(candidate); }
        }
    }
    None
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn set_state(app: &AppHandle, state: &'static str, error: Option<Value>) {
    {
        let mut e = elock();
        e.state = state;
        e.error = error.clone();
    }
    util::emit(app, "voice-beta:state", json!({ "state": state, "error": error }));
}

fn spawn_engine(app: &AppHandle) -> Result<(), Value> {
    let Some(python) = python_path() else {
        return Err(json!({ "code": "engine_failed", "message": "The voice runtime is not installed (resources/voice-runtime)." }));
    };
    let Some(server) = server_script() else {
        return Err(json!({ "code": "engine_failed", "message": "stonic-voice/server.py was not found." }));
    };
    let token = random_token();
    let user_data = util::user_data();
    let log_dir = user_data.join("logs");
    let _ = std::fs::create_dir_all(&log_dir);
    let mut cmd = Command::new(&python);
    cmd.arg(&server)
        .current_dir(&user_data)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .env("PYTHONUNBUFFERED", "1")
        .env("STONIC_VOICE_TOKEN", &token)
        .env("STONIC_VOICE_PARENT_PID", std::process::id().to_string())
        .env("STONIC_VOICE_LOG", log_dir.join("voice-beta.log"))
        .env("STONIC_VOICE_SPAWNED_AT", util::now_ms_i64().to_string())
        .env("STONIC_VOICE_AGENT_HOME", user_data.join("voice-beta-agent"))
        .env("PYTHONPYCACHEPREFIX", user_data.join("voice-beta-pycache"))
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONOPTIMIZE");
    for (name, _) in std::env::vars() {
        let upper = name.to_ascii_uppercase();
        if upper.starts_with("ANTHROPIC_") || upper.starts_with("CLAUDE_") || upper.starts_with("CLAUDECODE") {
            cmd.env_remove(&name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| json!({ "code": "engine_failed", "message": format!("Engine could not start: {e}") }))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let generation = {
        let mut e = elock();
        e.child = Some(child);
        e.stdin = None;
        e.port = None;
        e.token = Some(token);
        e.generation += 1;
        e.generation
    };
    set_state(app, "starting", None);
    if let Some(out) = stdout {
        let handle = app.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) { on_engine_line(&handle, generation, &line); }
        });
    }
    if let Some(err) = stderr {
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if !line.trim().is_empty() { eprintln!("[VoiceBeta/py] {line}"); }
            }
        });
    }
    let handle = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let exited = {
            let mut e = elock();
            if e.generation != generation { return; }
            match e.child.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => Some(status.code()),
                Some(Err(_)) => Some(None),
                _ => None,
            }
        };
        if let Some(code) = exited {
            on_engine_exit(&handle, generation, code);
            return;
        }
    });
    Ok(())
}

fn on_engine_line(app: &AppHandle, generation: u64, line: &str) {
    let Ok(msg) = serde_json::from_str::<Value>(line) else { return };
    let kind = msg.get("event").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "ready" => {
            let port = msg.get("port").and_then(|v| v.as_u64()).map(|p| p as u16);
            let mut e = elock();
            if e.generation != generation { return; }
            e.port = port;
            drop(e);
            set_state(app, "ready", None);
        }
        "fatal" => {
            {
                let mut e = elock();
                if e.generation != generation { return; }
                e.error = Some(msg.clone());
            }
            set_state(app, "error", Some(msg.clone()));
        }
        "screen" => util::emit(app, "voice-beta:screen", msg.clone()),
        "work" => util::emit(app, "voice-beta:work", msg.clone()),
        "visual" => util::emit(app, "voice-beta:visual", msg.clone()),
        "world" => util::emit(app, "voice-beta:world", msg.clone()),
        "soul" => util::emit(app, "voice-beta:soul", msg.clone()),
        "run" => util::emit(app, "voice-beta:run", msg.clone()),
        _ => {}
    }
}

fn on_engine_exit(app: &AppHandle, generation: u64, code: Option<i32>) {
    let mut e = elock();
    if e.generation != generation { return; }
    e.child = None;
    e.stdin = None;
    e.port = None;
    e.token = None;
    e.session = None;
    let was = e.state;
    e.state = "stopped";
    drop(e);
    let _ = was;
    util::emit(app, "voice-beta:state", json!({ "state": "stopped", "error": if code.unwrap_or(0) == 0 { Value::Null } else { json!({ "code": "engine_exited", "message": format!("Engine stopped (code {}).", code.unwrap_or(-1)) }) } }));
    for event in ["work", "visual", "world", "soul"] {
        util::emit(app, &format!("voice-beta:{event}"), json!({ "kind": "done", "status": "failed", "error": "engine_stopped" }));
    }
}

fn ensure_engine(app: &AppHandle) -> Result<(), Value> {
    {
        let e = elock();
        if e.state == "ready" && e.child.is_some() && e.port.is_some() { return Ok(()); }
        if e.state == "error" {
            // A failed engine is replaced on the next start.
        }
    }
    {
        let needs_spawn = { let e = elock(); e.child.is_none() };
        if needs_spawn { spawn_engine(app)?; }
    }
    let started = std::time::Instant::now();
    loop {
        {
            let e = elock();
            if e.state == "ready" && e.port.is_some() { return Ok(()); }
            if e.child.is_none() || started.elapsed().as_millis() as u64 > START_TIMEOUT_MS {
                let error = e.error.clone().unwrap_or(json!({ "code": "engine_timeout", "message": "The voice engine did not become ready." }));
                return Err(error);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

/// Waiting for the engine can take minutes (cold disk + antivirus): keep it off
/// the async runtime, like Electron's promise kept the main process free.
async fn ensure_engine_async(app: &AppHandle) -> Result<(), Value> {
    let handle = app.clone();
    match tauri::async_runtime::spawn_blocking(move || ensure_engine(&handle)).await {
        Ok(result) => result,
        Err(e) => Err(json!({ "code": "engine_failed", "message": e.to_string() })),
    }
}

async fn request(method: &str, route: &str, body: Value) -> (u16, Value) {
    let (port, token) = {
        let e = elock();
        (e.port, e.token.clone())
    };
    let (Some(port), Some(token)) = (port, token) else {
        return (0, json!({ "code": "engine_stopped", "message": "The engine is not running." }));
    };
    let client = match reqwest::Client::builder().timeout(std::time::Duration::from_millis(REQUEST_TIMEOUT_MS)).build() {
        Ok(c) => c,
        Err(e) => return (0, json!({ "code": "engine_failed", "message": e.to_string() })),
    };
    let url = format!("http://127.0.0.1:{port}{route}");
    let req = if method == "GET" { client.get(&url) } else { client.post(&url) };
    let req = if body.is_null() { req } else { req.json(&body) };
    match req.header("x-stonic-voice-token", token).send().await {
        Ok(res) => {
            let status = res.status().as_u16();
            let data = res.json::<Value>().await.unwrap_or(Value::Null);
            (status, data)
        }
        Err(e) => (0, json!({ "code": "engine_failed", "message": e.to_string() })),
    }
}

// ── payloads ──────────────────────────────────────────────────────────────

fn listen_mode() -> &'static str { if crate::ptt::mode() == "ptt" { "ptt" } else { "conversation" } }

fn clip_ears(config: &Value) -> bool {
    if listen_mode() != "ptt" { return false; }
    if std::env::var("STONIC_VOICE_PTT_CLIP").map(|v| v.trim() == "0").unwrap_or(false) { return false; }
    !gemini_key(config).0.is_empty()
}

fn character_payload(character: &Value) -> Value {
    let id = character.get("id").and_then(|v| v.as_str()).unwrap_or("");
    json!({
        "id": if character_id_ok(id) { id.to_ascii_lowercase() } else { "custom".into() },
        "name": clean(character.get("name").and_then(|v| v.as_str()).unwrap_or(""), 60),
        "gender": if character.get("gender").and_then(|v| v.as_str()) == Some("female") { "female" } else { "male" },
        "prompt": clean(character.get("prompt").and_then(|v| v.as_str()).unwrap_or(""), MAX_PROMPT_CHARS),
    })
}

fn tool_name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && (2..=49).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn session_id_ok(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5 && [8, 4, 4, 4, 12].iter().zip(parts.iter()).all(|(len, p)| p.len() == *len && p.chars().all(|c| c.is_ascii_hexdigit()))
}

fn memory_dir(requested: &str) -> String {
    let asked = requested.trim();
    if asked.is_empty() { return String::new(); }
    let Some(dir) = crate::file_memory::store_dir() else { return String::new(); };
    let actual = dir.to_string_lossy().to_string();
    let norm = |p: &str| p.trim_end_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase();
    if norm(asked) == norm(&actual) { format!("{}\\", actual.trim_end_matches(['\\', '/'])) } else { String::new() }
}

fn agent_payload(agent: &Value) -> Option<Value> {
    if !agent.is_object() { return None; }
    let tools: Vec<Value> = agent.get("tools").and_then(|v| v.as_array()).map(|list| list.iter()
        .filter(|t| t.get("name").and_then(|v| v.as_str()).map(tool_name_ok).unwrap_or(false))
        .filter(|t| !clean(t.get("description").and_then(|v| v.as_str()).unwrap_or(""), 2000).is_empty())
        .take(MAX_AGENT_TOOLS)
        .map(|t| json!({
            "name": t.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            "description": clean(t.get("description").and_then(|v| v.as_str()).unwrap_or(""), 2000),
            "parameters": t.get("parameters").filter(|p| p.is_object()).cloned().unwrap_or(json!({})),
        })).collect()).unwrap_or_default();
    let history_all: Vec<Value> = agent.get("history").and_then(|v| v.as_array()).map(|list| list.iter()
        .filter(|t| ["user", "assistant"].contains(&t.get("role").and_then(|v| v.as_str()).unwrap_or("")))
        .filter(|t| !clean(t.get("text").and_then(|v| v.as_str()).unwrap_or(""), MAX_HISTORY_TURN_CHARS).is_empty())
        .map(|t| json!({
            "role": t.get("role").and_then(|v| v.as_str()).unwrap_or("user"),
            "text": clean(t.get("text").and_then(|v| v.as_str()).unwrap_or(""), MAX_HISTORY_TURN_CHARS),
        })).collect()).unwrap_or_default();
    let history: Vec<Value> = history_all[history_all.len().saturating_sub(MAX_HISTORY_TURNS)..].to_vec();
    let awareness = clean(agent.get("awareness").and_then(|v| v.as_str()).unwrap_or(""), MAX_AWARENESS_CHARS);
    let memory_dir = memory_dir(agent.get("memory_dir").and_then(|v| v.as_str()).unwrap_or(""));
    let session = agent.get("session").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
    let mut out = Map::new();
    out.insert("tools".into(), json!(tools));
    out.insert("memory".into(), json!(clean(agent.get("memory").and_then(|v| v.as_str()).unwrap_or(""), MAX_AGENT_MEMORY_CHARS)));
    if !memory_dir.is_empty() { out.insert("memory_dir".into(), json!(memory_dir)); }
    out.insert("user_name".into(), json!(clean(agent.get("user_name").and_then(|v| v.as_str()).unwrap_or(""), 60)));
    if !awareness.is_empty() { out.insert("awareness".into(), json!(awareness)); }
    if agent.get("greet").and_then(|v| v.as_bool()) == Some(false) { out.insert("greet".into(), json!(false)); }
    if !history.is_empty() { out.insert("history".into(), json!(history)); }
    if session_id_ok(&session) { out.insert("session".into(), json!(session)); }
    Some(Value::Object(out))
}

fn engine_payload(config: &Value, character: &Value, agent: &Value) -> Value {
    let extra = agent_payload(agent);
    let skills = crate::skills::for_engine();
    let provider = provider(config);
    let gemini = gemini_key(config).0;
    let aim = if acts(config, &provider) { "claude" } else { "off" };
    let mut payload = json!({
        "mode": "custom",
        "voice": config.get("voice").cloned().unwrap_or(json!("live")),
        "keys": {
            "gemini": gemini,
            "gemini_backup": "",
            "anthropic": if provider == "anthropic" { key_of(config, "anthropic") } else { String::new() },
            "groq": if provider == "groq" { let app = clean_key(&app_groq_key()); if app.is_empty() { key_of(config, "groq") } else { app } } else { String::new() },
            "grok": if provider == "grok" { let app = clean_key(&app_grok_key()); if app.is_empty() { key_of(config, "grok") } else { app } } else { String::new() },
            "openrouter": if provider == "openrouter" { openrouter_key(config).0 } else { String::new() },
        },
        "brain": {
            "provider": provider,
            "model": config.pointer("/models").and_then(|m| m.get(provider.as_str())).cloned().unwrap_or(json!("")),
            "thinking": config.get("thinking").cloned().unwrap_or(json!("low")),
        },
        "character": character_payload(character),
        "screen": { "aim": aim },
        "stay_quiet": config.get("stayQuiet").and_then(|v| v.as_bool()).unwrap_or(false),
        "listen": listen_mode(),
        "clip": clip_ears(config),
    });
    if let Some(extra) = extra { payload["agent"] = extra; }
    if let Some(skills) = skills { payload["skills"] = skills; }
    payload
}

// ── handers ───────────────────────────────────────────────────────────────

async fn start(app: &AppHandle, args: &Map<String, Value>) -> Value {
    let config = read_config();
    let missing = missing_keys(&config);
    let character = args.get("character").cloned().unwrap_or(Value::Null);
    let agent = args.get("agent").cloned().unwrap_or(Value::Null);
    if let Err(e) = ensure_engine_async(app).await {
        return json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")), "message": e.get("message").cloned().unwrap_or(json!("")), "missing": missing });
    }
    let starting = !clean(character.get("prompt").and_then(|v| v.as_str()).unwrap_or(""), MAX_PROMPT_CHARS).is_empty();
    let payload = engine_payload(&config, &character, &agent);
    if mode_of(&config) == "cloud" && starting {
        return json!({ "ok": false, "code": "cloud_unavailable", "message": "Fonix Cloud is not available in this build.", "missing": missing });
    }
    let mut agent_on = false;
    if starting {
        let (status, data) = request("POST", "/beta/config", payload.clone()).await;
        if status != 200 {
            return json!({ "ok": false, "code": data.get("code").cloned().unwrap_or(json!("config_rejected")), "message": data.get("message").cloned().unwrap_or(json!("")) });
        }
        agent_on = data.pointer("/config/agent/on").and_then(|v| v.as_bool()).unwrap_or(false);
        {
            let mut e = elock();
            e.session = Some(("custom".into(), Some(provider(&config))));
        }
    }
    let (port, token) = { let e = elock(); (e.port.unwrap_or(0), e.token.clone().unwrap_or_default()) };
    json!({
        "ok": true,
        "url": format!("http://127.0.0.1:{port}"),
        "token": token,
        "missing": missing,
        "agent": agent_on,
        "clip": starting && payload.get("clip").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

fn valid_id(value: &str) -> bool { !value.is_empty() && value.len() <= 64 && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') }

async fn work_task(app: &AppHandle, args: &Map<String, Value>) -> Value {
    let desk = args.get("desk").and_then(|v| v.as_str()).unwrap_or("");
    let text = clean(args.get("text").and_then(|v| v.as_str()).unwrap_or(""), MAX_WORK_TEXT_CHARS);
    if !valid_id(desk) || text.is_empty() { return json!({ "ok": false, "code": "bad_request" }); }
    let task = args.get("task").and_then(|v| v.as_str()).filter(|t| valid_id(t)).map(|t| t.to_string())
        .unwrap_or_else(|| format!("task-{:010x}", util::now_ms() as u32));
    let config = read_config();
    let provider = provider(&config);
    if !acts(&config, &provider) { return json!({ "ok": false, "code": "brain_not_claude" }); }
    if brain_key(&config, &provider).is_empty() { return json!({ "ok": false, "code": format!("{provider}_key_missing") }); }
    if let Err(e) = ensure_engine_async(app).await {
        return json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) });
    }
    let mut payload = engine_payload(&config, &Value::Null, &Value::Null);
    if payload.get("keys").is_some() {
        let brain_gemini = payload.pointer("/brain/provider").and_then(|v| v.as_str()) == Some("gemini");
        let gemini = if brain_gemini { payload.pointer("/keys/gemini").cloned().unwrap_or(json!("")) } else { json!("") };
        payload["keys"] = json!({
            "gemini": gemini, "gemini_backup": "",
            "anthropic": payload.pointer("/keys/anthropic").cloned().unwrap_or(json!("")),
            "groq": payload.pointer("/keys/groq").cloned().unwrap_or(json!("")),
            "grok": payload.pointer("/keys/grok").cloned().unwrap_or(json!("")),
            "openrouter": payload.pointer("/keys/openrouter").cloned().unwrap_or(json!("")),
        });
    }
    payload["agent"] = json!({ "user_name": clean(args.get("userName").and_then(|v| v.as_str()).unwrap_or(""), 60) });
    let intent = args.get("intent").and_then(|v| v.as_str()).filter(|i| ["task", "update", "resume"].contains(i)).unwrap_or("task");
    let (status, data) = request("POST", "/work/task", json!({
        "desk": desk, "task": task, "text": text, "config": payload, "intent": intent,
    })).await;
    if status != 200 || data.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        return json!({ "ok": false, "code": data.get("code").cloned().unwrap_or(json!("work_rejected")), "message": data.get("message").cloned().unwrap_or(json!("")) });
    }
    let started = data.get("task").and_then(|v| v.as_str()).unwrap_or(&task).to_string();
    json!({ "ok": true, "task": started, "joined": data.get("joined").and_then(|v| v.as_bool()).unwrap_or(false),
        "duplicate": if data.get("duplicate").and_then(|v| v.as_bool()).unwrap_or(false) { json!(true) } else { Value::Null } })
}

fn stage_files(args: &Map<String, Value>) -> Value {
    use base64::Engine;
    let Some(files) = args.get("files").and_then(|v| v.as_array()) else { return json!({ "ok": false, "code": "bad_files" }); };
    if files.is_empty() || files.len() > MAX_ATTACHMENTS { return json!({ "ok": false, "code": "bad_files" }); }
    let mut decoded: Vec<(String, Vec<u8>)> = Vec::new();
    for file in files {
        let raw = file.get("data").and_then(|v| v.as_str()).unwrap_or("");
        let b64 = if let Some((_, rest)) = raw.split_once(',') { rest } else { raw };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.chars().filter(|c| !c.is_whitespace()).collect::<String>()) else {
            return json!({ "ok": false, "code": "bad_files" });
        };
        if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT_BYTES { return json!({ "ok": false, "code": "bad_files" }); }
        let mime = file.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
        decoded.push((safe_file_name(file.get("name").and_then(|v| v.as_str()).unwrap_or(""), mime), bytes));
    }
    let root = util::user_data().join("voice-beta-attachments");
    sweep_attachments(&root);
    let dir = root.join(format!("{}-{:08x}", util::now_ms(), (util::now_ms() as u32) & 0xffffffff));
    if std::fs::create_dir_all(&dir).is_err() { return json!({ "ok": false, "code": "stage_failed" }); }
    let mut used: Vec<String> = Vec::new();
    let mut paths = Vec::new();
    for (name, bytes) in decoded {
        let ext = PathBuf::from(&name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        let stem = name.strip_suffix(&ext).unwrap_or(&name).to_string();
        let mut unique = name.clone();
        let mut n = 2;
        while used.contains(&unique.to_ascii_lowercase()) {
            unique = format!("{stem} ({n}){ext}");
            n += 1;
        }
        used.push(unique.to_ascii_lowercase());
        let target = dir.join(&unique);
        if std::fs::write(&target, bytes).is_err() { return json!({ "ok": false, "code": "stage_failed" }); }
        paths.push(target.to_string_lossy().to_string());
    }
    json!({ "ok": true, "paths": paths })
}

fn safe_file_name(name: &str, mime: &str) -> String {
    let base = name.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or(&base);
    let mut cleaned: String = base.chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20 { '_' } else { c })
        .collect();
    cleaned = cleaned.trim_end_matches(['.', ' ']).trim().to_string();
    if cleaned.is_empty() || cleaned.chars().all(|c| c == '.') { cleaned = "attachment".into(); }
    let first = cleaned.split('.').next().unwrap_or("").to_ascii_lowercase();
    if ["con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9"].contains(&first.as_str()) {
        cleaned = format!("_{cleaned}");
    }
    if PathBuf::from(&cleaned).extension().is_none() {
        let ext = match mime { "image/png" => ".png", "image/jpeg" => ".jpg", "image/webp" => ".webp", "image/gif" => ".gif", "image/bmp" => ".bmp", _ => "" };
        cleaned.push_str(ext);
    }
    if cleaned.chars().count() > 120 {
        let ext = PathBuf::from(&cleaned).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        cleaned = cleaned.chars().take(120 - ext.chars().count()).collect::<String>() + &ext;
    }
    cleaned
}

fn sweep_attachments(root: &std::path::Path) {
    let cutoff = util::now_ms_i64() - ATTACHMENT_KEEP_MS;
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_dir() { continue; }
        let mtime = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        if mtime < cutoff { let _ = std::fs::remove_dir_all(&path); }
    }
}

fn forget_session(args: &Map<String, Value>) -> Value {
    let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
    if !session_id_ok(&id) { return json!({ "ok": false, "code": "bad_session" }); }
    let projects = util::user_data().join("voice-beta-agent").join("projects");
    let mut removed = 0;
    if let Ok(rd) = std::fs::read_dir(&projects) {
        for entry in rd.flatten() {
            if !entry.path().is_dir() { continue; }
            for name in [format!("{id}.jsonl"), id.clone()] {
                let target = entry.path().join(name);
                if !target.exists() { continue; }
                let ok = if target.is_dir() { std::fs::remove_dir_all(&target).is_ok() } else { std::fs::remove_file(&target).is_ok() };
                if ok { removed += 1; }
            }
        }
    }
    json!({ "ok": true, "removed": removed })
}

fn reminders() -> Value {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_default();
    let file = home.join(".claude").join("scheduled_tasks.json");
    let Ok(meta) = std::fs::metadata(&file) else { return json!({ "ok": true, "items": [] }); };
    if !meta.is_file() || meta.len() > 1024 * 1024 { return json!({ "ok": true, "items": [] }); }
    let Ok(raw) = std::fs::read_to_string(&file) else { return json!({ "ok": true, "items": [] }); };
    let Ok(data) = serde_json::from_str::<Value>(&raw) else { return json!({ "ok": true, "items": [] }); };
    let mut items = Vec::new();
    if let Some(tasks) = data.get("tasks").and_then(|v| v.as_array()) {
        for task in tasks {
            let (Some(id), Some(cron), Some(prompt)) = (
                task.get("id").and_then(|v| v.as_str()),
                task.get("cron").and_then(|v| v.as_str()),
                task.get("prompt").and_then(|v| v.as_str()),
            ) else { continue };
            if id.is_empty() || id.len() > 64 || cron.trim().is_empty() || cron.len() > 80 { continue; }
            let flat = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
            let clipped = if flat.chars().count() <= 600 { flat } else { format!("{}…", flat.chars().take(599).collect::<String>().trim_end()) };
            items.push(json!({
                "id": id,
                "cron": cron.split_whitespace().collect::<Vec<_>>().join(" "),
                "prompt": clipped,
                "recurring": task.get("recurring").and_then(|v| v.as_bool()).unwrap_or(false),
                "createdAt": task.get("createdAt").and_then(|v| v.as_i64()).filter(|v| *v > 0).unwrap_or(0),
            }));
            if items.len() >= 100 { break; }
        }
    }
    json!({ "ok": true, "items": items })
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let obj = util::arg_obj(args).cloned().unwrap_or_default();
    let has_access = || crate::account::load_session().is_some();
    let result = match channel {
        "voice-beta:get-config" => get_config(),
        "voice-beta:status" => {
            let e = elock();
            json!({ "ok": true, "state": e.state, "error": e.error, "running": e.child.is_some() })
        }
        "voice-beta:save-config" => {
            if !has_access() { json!({ "ok": false, "code": "no_access" }) } else { save_config(&Value::Object(obj)) }
        }
        "voice-beta:start" => {
            if !has_access() { json!({ "ok": false, "code": "no_access" }) } else { start(app, &obj).await }
        }
        "voice-beta:check-provider" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let provider = obj.get("provider").and_then(|v| v.as_str()).unwrap_or("");
            if !PROVIDERS.contains(&provider) { return Some(Ok(json!({ "ok": false, "code": "bad_provider" }))); }
            let draft = clean_key(obj.get("key").and_then(|v| v.as_str()).unwrap_or(""));
            let config = read_config();
            let key = if draft.is_empty() { brain_key(&config, provider) } else { draft };
            if key.is_empty() { return Some(Ok(json!({ "ok": false, "code": format!("{provider}_key_missing") }))); }
            if let Err(e) = ensure_engine_async(app).await {
                return Some(Ok(json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) })));
            }
            let (_, data) = request("POST", "/beta/models", json!({ "provider": provider, "key": key })).await;
            data
        }
        "voice-beta:web-search" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let query = obj.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let result = crate::search::plain(query).await;
            if result.get("success").and_then(|v| v.as_bool()) == Some(true) {
                json!({ "ok": true, "text": result.get("answer").cloned().unwrap_or(json!("")), "via": "stonic" })
            } else {
                json!({ "ok": false, "text": result.get("error").cloned().unwrap_or(json!("Web search failed.")) })
            }
        }
        "voice-beta:stage-files" => {
            if !has_access() { json!({ "ok": false, "code": "no_access" }) } else { stage_files(&obj) }
        }
        "voice-beta:hangup" => {
            let _ = request("POST", "/beta/hangup", Value::Null).await;
            json!({ "ok": true })
        }
        "voice-beta:leave" => {
            let _ = request("POST", "/beta/forget", Value::Null).await;
            elock().session = None;
            json!({ "ok": true })
        }
        "voice-beta:forget-session" => forget_session(&obj),
        "voice-beta:work-task" => {
            if !has_access() { json!({ "ok": false, "code": "no_access" }) } else { work_task(app, &obj).await }
        }
        "voice-beta:work-warm" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let config = read_config();
            let provider = provider(&config);
            if !acts(&config, &provider) { json!({ "ok": true, "warmed": false, "code": "brain_not_claude" }) }
            else if brain_key(&config, &provider).is_empty() { json!({ "ok": true, "warmed": false, "code": format!("{provider}_key_missing") }) }
            else { match ensure_engine_async(app).await { Ok(()) => json!({ "ok": true, "warmed": true }), Err(e) => json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) }) } }
        }
        "voice-beta:work-idle" => json!({ "ok": true }),
        "voice-beta:work-stop" => {
            let desk = obj.get("desk").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(desk) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let ready = { let e = elock(); e.child.is_some() && e.state == "ready" };
            if !ready { return Some(Ok(json!({ "ok": true, "stopped": false }))); }
            let (_, data) = request("POST", "/work/stop", json!({ "desk": desk })).await;
            json!({ "ok": true, "stopped": data.get("stopped").cloned().unwrap_or(json!(true)) })
        }
        "voice-beta:work-close" => {
            let desk = obj.get("desk").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(desk) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let (_, data) = request("POST", "/work/close", json!({ "desk": desk })).await;
            json!({ "ok": true, "closed": data.get("closed").cloned().unwrap_or(json!(true)) })
        }
        "voice-beta:work-status" => {
            let desk = obj.get("desk").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(desk) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let (_, data) = request("POST", "/work/status", json!({ "desk": desk })).await;
            data
        }
        "voice-beta:visual-run" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            if let Err(e) = ensure_engine_async(app).await {
                return Some(Ok(json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) })));
            }
            let config = read_config();
            let payload = engine_payload(&config, &Value::Null, &Value::Null);
            let (status, data) = request("POST", "/visual/run", json!({
                "run": run,
                "kind": "page",
                "system": clean(obj.get("system").and_then(|v| v.as_str()).unwrap_or(""), 20000),
                "prompt": clean(obj.get("prompt").and_then(|v| v.as_str()).unwrap_or(""), 160000),
                "config": payload,
            })).await;
            if status != 200 { json!({ "ok": false, "code": data.get("code").cloned().unwrap_or(json!("visual_rejected")) }) } else { json!({ "ok": true }) }
        }
        "voice-beta:visual-stop" => {
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let _ = request("POST", "/visual/stop", json!({ "run": run })).await;
            json!({ "ok": true })
        }
        "voice-beta:visual-warm" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            if let Err(e) = ensure_engine_async(app).await {
                return Some(Ok(json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) })));
            }
            let config = read_config();
            let payload = engine_payload(&config, &Value::Null, &Value::Null);
            let (_, data) = request("POST", "/visual/warm", json!({
                "kind": "page",
                "system": clean(obj.get("system").and_then(|v| v.as_str()).unwrap_or(""), 20000),
                "config": payload,
            })).await;
            data
        }
        "voice-beta:world-run" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            if let Err(e) = ensure_engine_async(app).await {
                return Some(Ok(json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) })));
            }
            let config = read_config();
            let payload = engine_payload(&config, &Value::Null, &Value::Null);
            let (_, data) = request("POST", "/world/run", json!({
                "run": run,
                "system": clean(obj.get("system").and_then(|v| v.as_str()).unwrap_or(""), 20000),
                "prompt": clean(obj.get("prompt").and_then(|v| v.as_str()).unwrap_or(""), 60000),
                "config": payload,
            })).await;
            data
        }
        "voice-beta:world-stop" => {
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let _ = request("POST", "/world/stop", json!({ "run": run })).await;
            json!({ "ok": true })
        }
        "voice-beta:soul-think" => {
            if !has_access() { return Some(Ok(json!({ "ok": false, "code": "no_access" }))); }
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            if let Err(e) = ensure_engine_async(app).await {
                return Some(Ok(json!({ "ok": false, "code": e.get("code").cloned().unwrap_or(json!("engine_failed")) })));
            }
            let config = read_config();
            let payload = engine_payload(&config, &Value::Null, &Value::Null);
            let images: Vec<Value> = obj.get("images").and_then(|v| v.as_array()).map(|list| list.iter()
                .filter(|img| img.as_str().map(|s| s.starts_with("data:image/") && s.len() <= 4_000_000).unwrap_or(false))
                .take(4).cloned().collect()).unwrap_or_default();
            let (_, data) = request("POST", "/soul/think", json!({
                "run": run,
                "mode": if obj.get("mode").and_then(|v| v.as_str()) == Some("sleep") { "sleep" } else { "moment" },
                "system": clean(obj.get("system").and_then(|v| v.as_str()).unwrap_or(""), 18000),
                "prompt": clean(obj.get("prompt").and_then(|v| v.as_str()).unwrap_or(""), 60000),
                "images": images,
                "config": payload,
            })).await;
            data
        }
        "voice-beta:soul-stop" => {
            let run = obj.get("run").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_id(run) { return Some(Ok(json!({ "ok": false, "code": "bad_request" }))); }
            let _ = request("POST", "/soul/stop", json!({ "run": run })).await;
            json!({ "ok": true })
        }
        "voice-beta:reminders" => reminders(),
        _ => return None,
    };
    Some(Ok(result))
}

pub fn shutdown() {
    let mut e = elock();
    e.generation += 1;
    if let Some(child) = e.child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    e.child = None;
    e.stdin = None;
    e.port = None;
    e.token = None;
    e.state = "stopped";
}

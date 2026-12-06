//! Wake word — port of `Stonic/services/wake-word.js`.
//!
//! Runs `resources/wake_word_bg.py` on the bundled voice-runtime Python and
//! forwards its JSON stdout to the renderer (`wake-word-detected`,
//! `wake-word-status`). The Python side owns the microphone; this module owns
//! the process lifetime, restart backoff and the saved preference.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const RESTART_DELAY_MS: u64 = 2500;
const MAX_RESTART_DELAY_MS: u64 = 30_000;

struct State {
    running: bool,
    pid: u32,
    stopping: bool,
    generation: u64,
    error: String,
    restart_delay: u64,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State {
        running: false, pid: 0, stopping: false, generation: 0,
        error: String::new(), restart_delay: RESTART_DELAY_MS,
    }))
}

fn lock() -> std::sync::MutexGuard<'static, State> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn prefs_path() -> PathBuf { util::user_data().join("wake_word.json") }

fn clean_name(value: &str) -> String {
    value.split_whitespace().next().unwrap_or("").chars().take(40).collect()
}

fn prefs() -> (bool, String) {
    let raw = util::json_read(&prefs_path(), Value::Null);
    let enabled = raw.get("enabled").map(|v| match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => ["1", "true", "yes", "on"].contains(&s.trim().to_ascii_lowercase().as_str()),
        _ => false,
    }).unwrap_or(false);
    let name = clean_name(raw.get("name").and_then(|v| v.as_str()).unwrap_or(""));
    (enabled, name)
}

fn save_prefs(patch: Value) {
    let mut current = util::json_read(&prefs_path(), json!({}));
    if !current.is_object() { current = json!({}); }
    if let (Some(dst), Some(src)) = (current.as_object_mut(), patch.as_object()) {
        for (k, v) in src { dst.insert(k.clone(), v.clone()); }
        dst.insert("updatedAt".into(), json!(util::now_iso()));
    }
    util::json_write(&prefs_path(), &current);
}

fn script_path() -> Option<PathBuf> {
    let candidates = [
        std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("wake_word_bg.py"))),
        Some(PathBuf::from("resources").join("wake_word_bg.py")),
        std::env::current_dir().ok().map(|d| d.join("resources").join("wake_word_bg.py")),
    ];
    candidates.into_iter().flatten().find(|p| p.exists())
}

fn python_path() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("STONIC_VOICE_PYTHON") {
        let p = PathBuf::from(custom);
        if p.exists() { return Some(p); }
    }
    let candidates = [
        PathBuf::from("resources").join("voice-runtime").join("venv").join("Scripts").join("python.exe"),
        std::env::current_dir().ok().unwrap_or_default().join("resources").join("voice-runtime").join("venv").join("Scripts").join("python.exe"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

fn emit_status(app: &AppHandle) {
    let (enabled, name) = prefs();
    let s = lock();
    util::emit(app, "wake-word-status", json!({
        "enabled": enabled,
        "name": name,
        "running": s.running,
        "error": s.error,
    }));
}

fn handle_line(app: &AppHandle, line: &str) {
    let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { return };
    let kind = msg.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "WAKE_WORD" => {
            {
                let mut s = lock();
                s.restart_delay = RESTART_DELAY_MS;
                s.error.clear();
            }
            util::emit(app, "wake-word-detected", json!({
                "type": "WAKE_WORD",
                "text": msg.get("text").and_then(|v| v.as_str()).unwrap_or(""),
                "command": msg.get("command").and_then(|v| v.as_str()).unwrap_or(""),
                "at": util::now_ms() as u64,
            }));
        }
        "ERROR" => {
            let message = msg.get("msg").and_then(|v| v.as_str()).unwrap_or("Unknown wake word error").to_string();
            lock().error = message;
            emit_status(app);
        }
        "INFO" => {
            if let Some(info) = msg.get("msg").and_then(|v| v.as_str()) {
                eprintln!("[WakeWord] {info}");
            }
        }
        _ => {}
    }
}

fn monitor(app: AppHandle, mut child: Child, generation: u64) {
    let stdout = child.stdout.take();
    if let Some(out) = stdout {
        let app2 = app.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                handle_line(&app2, &line);
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if !line.trim().is_empty() { eprintln!("[WakeWord:stderr] {line}"); }
            }
        });
    }
    let started = std::time::Instant::now();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        match child.try_wait() {
            Ok(Some(status)) => {
                let stopping = {
                    let mut s = lock();
                    if s.generation != generation { return; }
                    s.running = false;
                    s.pid = 0;
                    let was_stopping = s.stopping;
                    s.stopping = false;
                    if !was_stopping { s.error = format!("Wake word listener stopped (code {}).", status.code().unwrap_or(-1)); }
                    let _ = &mut s.restart_delay;
                    was_stopping
                };
                emit_status(&app);
                if stopping { return; }
                let (enabled, _) = prefs();
                if !enabled { return; }
                let delay = {
                    let mut s = lock();
                    if started.elapsed().as_millis() > 30_000 { s.restart_delay = RESTART_DELAY_MS; }
                    let d = s.restart_delay;
                    s.restart_delay = ((s.restart_delay as f64 * 1.7) as u64).min(MAX_RESTART_DELAY_MS);
                    d
                };
                let generation_now = {
                    let s = lock();
                    s.generation
                };
                std::thread::sleep(std::time::Duration::from_millis(delay));
                {
                    let s = lock();
                    if s.generation != generation_now || !s.stopping && s.running { return; }
                    if s.stopping { return; }
                }
                let _ = start_now(&app);
                return;
            }
            Ok(None) => {}
            Err(_) => {
                lock().running = false;
                emit_status(&app);
                return;
            }
        }
    }
}

fn start_now(app: &AppHandle) -> bool {
    {
        let s = lock();
        if s.running { return true; }
    }
    let (enabled, name) = prefs();
    if !enabled { return false; }
    let Some(script) = script_path() else {
        lock().error = "wake_word_bg.py not found".into();
        emit_status(app);
        return false;
    };
    let Some(python) = python_path() else {
        lock().error = "Python runtime not found for wake word".into();
        emit_status(app);
        return false;
    };
    let generation = {
        let mut s = lock();
        s.generation += 1;
        s.stopping = false;
        s.error.clear();
        s.generation
    };
    let mut cmd = Command::new(&python);
    cmd.arg(&script);
    if !name.is_empty() { cmd.args(["--name", &name]); }
    cmd.current_dir(script.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    match cmd.spawn() {
        Ok(child) => {
            {
                let mut s = lock();
                s.running = true;
                s.pid = child.id();
            }
            emit_status(app);
            let handle = app.clone();
            std::thread::spawn(move || monitor(handle, child, generation));
            true
        }
        Err(err) => {
            let mut s = lock();
            s.error = err.to_string();
            s.running = false;
            drop(s);
            emit_status(app);
            false
        }
    }
}

fn stop_now(app: &AppHandle) {
    let pid = {
        let mut s = lock();
        s.stopping = true;
        s.generation += 1;
        s.running = false;
        let pid = s.pid;
        s.pid = 0;
        pid
    };
    if pid != 0 {
        let mut cmd = util::hidden("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        let _ = cmd.output();
    }
    emit_status(app);
}

/// Called at app start and when settings change.
pub fn sync(app: &AppHandle) {
    let (enabled, _) = prefs();
    if enabled { let _ = start_now(app); } else { stop_now(app); }
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    match channel {
        "get-wake-word-enabled" => {
            let (enabled, _) = prefs();
            // The UI asks this on boot; use it as the sync trigger too.
            let running = lock().running;
            if enabled && !running {
                let handle = app.clone();
                std::thread::spawn(move || { let _ = start_now(&handle); });
            }
            Some(Ok(json!(enabled)))
        }
        "set-wake-word-enabled" => {
            let enabled = match args.first() {
                Some(Value::Bool(b)) => *b,
                Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
                Some(Value::String(s)) => ["1", "true", "yes", "on"].contains(&s.trim().to_ascii_lowercase().as_str()),
                _ => false,
            };
            save_prefs(json!({ "enabled": enabled }));
            if enabled {
                let app2 = app.clone();
                std::thread::spawn(move || { let _ = start_now(&app2); });
            } else {
                stop_now(app);
            }
            Some(Ok(json!(true)))
        }
        "set-wake-word-name" => {
            let raw = args.first().cloned().unwrap_or(Value::Null);
            let value = raw.as_str().map(|s| s.to_string())
                .or_else(|| raw.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            let name = clean_name(&value);
            let (before, _) = prefs();
            let _ = before;
            let old = util::json_read(&prefs_path(), Value::Null).get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            save_prefs(json!({ "name": name }));
            if old != name {
                let (enabled, _) = prefs();
                if enabled {
                    let app2 = app.clone();
                    std::thread::spawn(move || {
                        stop_now(&app2);
                        std::thread::sleep(std::time::Duration::from_millis(350));
                        let _ = start_now(&app2);
                    });
                }
            }
            Some(Ok(json!(true)))
        }
        _ => None,
    }
}

/// App shutdown: stop the listener.
pub fn shutdown() {
    let mut s = lock();
    s.stopping = true;
    s.generation += 1;
    let pid = s.pid;
    s.pid = 0;
    s.running = false;
    drop(s);
    if pid != 0 {
        let mut cmd = util::hidden("taskkill");
        cmd.args(["/PID", &pid.to_string(), "/T", "/F"]);
        let _ = cmd.output();
    }
}

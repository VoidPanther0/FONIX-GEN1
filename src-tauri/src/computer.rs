//! Computer use (Agent S3 sidecar) — port of `Stonic/services/computer-manager.js`
//! and `Stonic/main/ipc/computer-handlers.js`.
//!
//! The sidecar is `resources/stonic-computer/runner.py` on the bundled
//! computer-runtime Python. It speaks JSON lines over stdin/stdout; this module
//! owns the process, the task queue, the result history and the
//! `computer:event` stream the renderer HUD reads. The Python HUD window
//! (`overlay_hud.py`) is not spawned, so the on-screen glow is missing while
//! the agent itself runs unchanged.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};
use tauri::{AppHandle, WebviewWindow};

use crate::util;

const DEFAULT_MAX_STEPS: i64 = 40;
const HARD_MAX_STEPS: i64 = 120;
const RESULT_HISTORY: usize = 30;
const STOP_GRACE_MS: u64 = 5_000;

struct Config {
    base_url: String,
    api_key: String,
    mode: String,
    planner: String,
    grounding: String,
    route: String,
}

struct Task {
    id: String,
    task: String,
    source: String,
    max_steps: i64,
    step: i64,
    status: &'static str,
    dispatched: bool,
    started_at: i64,
    thought: String,
}

struct State {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    generation: u64,
    state: &'static str,
    error: String,
    loading_since: Option<i64>,
    current: Option<Task>,
    results: BTreeMap<String, Value>,
    config: Config,
    screen: Value,
    fingerprint: String,
    restart_after_task: bool,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State {
        child: None,
        stdin: None,
        generation: 0,
        state: "idle",
        error: String::new(),
        loading_since: None,
        current: None,
        results: BTreeMap::new(),
        config: Config {
            base_url: String::new(), api_key: String::new(), mode: String::new(),
            planner: String::new(), grounding: String::new(), route: "cloud".into(),
        },
        screen: Value::Null,
        fingerprint: String::new(),
        restart_after_task: false,
    }))
}

fn lock() -> std::sync::MutexGuard<'static, State> { state().lock().unwrap_or_else(|e| e.into_inner()) }

fn runtime_root() -> Option<PathBuf> {
    for base in [std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())), std::env::current_dir().ok()] {
        let Some(base) = base else { continue };
        for candidate in [base.join("computer-runtime"), base.join("resources").join("computer-runtime")] {
            if candidate.exists() { return Some(candidate); }
        }
    }
    None
}

fn python_path() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("STONIC_COMPUTER_PYTHON") {
        let p = PathBuf::from(custom);
        if p.exists() { return Some(p); }
    }
    let root = runtime_root()?;
    let p = root.join("venv").join("Scripts").join("python.exe");
    if p.exists() { Some(p) } else { None }
}

fn runner_script() -> Option<PathBuf> {
    for base in [std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())), std::env::current_dir().ok()] {
        let Some(base) = base else { continue };
        for candidate in [base.join("stonic-computer").join("runner.py"), base.join("resources").join("stonic-computer").join("runner.py")] {
            if candidate.exists() { return Some(candidate); }
        }
    }
    None
}

fn tesseract() -> Option<PathBuf> {
    let p = runtime_root()?.join("tesseract").join("tesseract.exe");
    if p.exists() { Some(p) } else { None }
}

fn agent_state(s: &State) -> &'static str {
    if s.state == "ready" && s.child.is_some() { return "ready"; }
    if s.state == "starting" && s.child.is_some() { return "loading"; }
    if s.state == "error" { return "error"; }
    "idle"
}

fn status() -> Value {
    let s = lock();
    let python = python_path().map(|p| p.to_string_lossy().to_string());
    let available = python.is_some() && runner_script().is_some();
    let agent = agent_state(&s);
    let configured = !s.config.base_url.is_empty() && !s.config.api_key.is_empty();
    json!({
        "ok": true,
        "available": available,
        "configured": configured,
        "state": s.state,
        "agentState": agent,
        "agentReady": agent == "ready",
        "loadingFor": if s.state == "starting" { s.loading_since.map(|t| (util::now_ms_i64() - t) / 1000).unwrap_or(0) } else { 0 },
        "error": if s.error.is_empty() { Value::Null } else { json!(s.error) },
        "busy": s.current.is_some(),
        "task": s.current.as_ref().map(|t| json!({
            "id": t.id, "task": t.task, "source": t.source, "step": t.step,
            "maxSteps": t.max_steps, "status": t.status, "startedAt": t.started_at,
        })).unwrap_or(Value::Null),
        "screen": s.screen,
        "python": python,
        "tesseract": tesseract().map(|p| p.to_string_lossy().to_string()),
    })
}

fn broadcast(app: &AppHandle, ev: &Value) {
    util::emit(app, "computer:event", ev.clone());
}

fn send(s: &mut State, msg: &Value) -> bool {
    let Some(stdin) = s.stdin.as_mut() else { return false };
    match writeln!(stdin, "{msg}") {
        Ok(()) => { let _ = stdin.flush(); true }
        Err(_) => false,
    }
}

fn fingerprint(c: &Config) -> String {
    format!("{}|{}|{}|{}|{}|{}", c.base_url, c.api_key, c.mode, c.planner, c.grounding, c.route)
}

fn kill_child(s: &mut State, reason: &str) {
    let mut child = s.child.take();
    s.stdin = None;
    s.generation += 1;
    if let Some(child) = child.as_mut() {
        let _ = child.kill();
        let _ = child.wait();
    }
    s.state = "idle";
    s.error = if reason.is_empty() { String::new() } else { reason.to_string() };
}

fn finish(app: &AppHandle, result: Value) {
    let id = result.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut restart = false;
    let announcement;
    {
        let mut s = lock();
        let mut result = result;
        if let Some(t) = s.current.as_ref().filter(|t| t.id == id) {
            result["task"] = json!(t.task);
            result["source"] = json!(t.source);
            result["startedAt"] = json!(t.started_at);
            s.current = None;
        }
        result["finishedAt"] = json!(util::now_ms_i64());
        announcement = json!({ "event": "task_done", "id": id, "status": result.get("status"), "summary": result.get("summary"), "steps": result.get("steps") });
        if !id.is_empty() {
            s.results.insert(id.clone(), result);
            while s.results.len() > RESULT_HISTORY {
                if let Some(first) = s.results.keys().next().cloned() { s.results.remove(&first); }
            }
        }
        if s.restart_after_task && s.child.is_some() {
            s.restart_after_task = false;
            restart = true;
        }
    }
    if restart {
        let mut s = lock();
        kill_child(&mut s, "config changed");
    }
    broadcast(app, &announcement);
}

fn dispatch_task(app: &AppHandle) {
    let (id, task, max_steps) = {
        let mut s = lock();
        let ready = s.state == "ready";
        let Some(t) = s.current.as_mut() else { return };
        if t.dispatched || !ready { return; }
        t.dispatched = true;
        t.status = "running";
        (t.id.clone(), t.task.clone(), t.max_steps)
    };
    let mut s = lock();
    let sent = send(&mut s, &json!({ "cmd": "task", "id": id, "task": task, "max_steps": max_steps }));
    drop(s);
    if sent {
        broadcast(app, &json!({ "event": "task_started", "id": id, "max_steps": max_steps }));
    } else {
        finish(app, json!({ "id": id, "status": "error", "steps": 0, "summary": "The computer agent is not running.", "error": "sidecar_unavailable" }));
    }
}

fn spawn(app: &AppHandle) -> bool {
    let Some(python) = python_path() else { return false };
    let Some(runner) = runner_script() else { return false };
    let cfg = {
        let s = lock();
        (
            s.config.base_url.clone(), s.config.api_key.clone(), s.config.mode.clone(),
            s.config.planner.clone(), s.config.grounding.clone(), s.config.route.clone(),
            fingerprint(&s.config),
        )
    };
    let mut cmd = Command::new(&python);
    cmd.arg(&runner)
        .current_dir(runner.parent().unwrap_or(std::path::Path::new(".")))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .env("STONIC_COMPUTER_API_URL", &cfg.0)
        .env("STONIC_COMPUTER_API_KEY", &cfg.1)
        .env("STONIC_COMPUTER_ROUTE", if cfg.5.is_empty() { "cloud" } else { &cfg.5 })
        .env("STONIC_COMPUTER_PLANNER_MODEL", &cfg.3)
        .env("STONIC_COMPUTER_GROUNDING_MODEL", &cfg.4)
        .env("STONIC_COMPUTER_GROUNDING_WIDTH", "0")
        .env("STONIC_COMPUTER_GROUNDING_HEIGHT", "0");
    if let Some(t) = tesseract() { cmd.env("STONIC_COMPUTER_TESSERACT", t); }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let mut s = lock();
            s.state = "error";
            s.error = e.to_string();
            return false;
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdin = child.stdin.take();
    let generation = {
        let mut s = lock();
        s.child = Some(child);
        s.stdin = stdin;
        s.state = "starting";
        s.error.clear();
        s.loading_since = Some(util::now_ms_i64());
        s.fingerprint = cfg.6.clone();
        s.generation += 1;
        s.generation
    };
    if let Some(out) = stdout {
        let handle = app.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) { on_line(&handle, generation, &line); }
        });
    }
    if let Some(err) = stderr {
        std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if !line.trim().is_empty() { eprintln!("[Computer/py] {line}"); }
            }
        });
    }
    // Exit watcher: can't wait on the Child stored in state while others may take it,
    // so poll the process table via try_wait through the lock (cheap, every 300 ms).
    let handle = app.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let exited = {
            let mut s = lock();
            if s.generation != generation { return; }
            match s.child.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => Some(status.code()),
                Some(Err(_)) => Some(None),
                _ => None,
            }
        };
        if let Some(code) = exited {
            on_exit(&handle, generation, code);
            return;
        }
    });
    broadcast(app, &json!({ "event": "agent_state", "state": "loading" }));
    true
}

fn on_exit(app: &AppHandle, generation: u64, code: Option<i32>) {
    let mut s = lock();
    if s.generation != generation { return; }
    s.child = None;
    s.stdin = None;
    s.state = if s.error.is_empty() { "idle" } else { "error" };
    let failed = s.current.take();
    drop(s);
    if let Some(t) = failed {
        finish(app, json!({
            "id": t.id,
            "status": "error",
            "steps": t.step,
            "notes": [],
            "summary": format!("Computer agent process died (exit {}) after {} steps.", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()), t.step),
            "error": "process_exit",
        }));
    }
    broadcast(app, &json!({ "event": "process_exit", "reason": format!("exit {}", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())) }));
}

fn on_line(app: &AppHandle, generation: u64, line: &str) {
    let Ok(ev) = serde_json::from_str::<Value>(line) else {
        if !line.trim().is_empty() { eprintln!("[Computer/py] {line}"); }
        return;
    };
    let kind = ev.get("event").and_then(|v| v.as_str()).unwrap_or("");
    let mut forward = ev.clone();
    match kind {
        "booting" | "ready" => {
            let mut s = lock();
            if s.generation != generation { return; }
            s.state = "ready";
            s.error.clear();
            s.loading_since = None;
            if let Some(screen) = ev.get("screen") { s.screen = screen.clone(); }
            drop(s);
            if kind == "ready" { dispatch_task(app); }
            if kind == "ready" { forward = json!({ "event": "agent_state", "state": "ready" }); }
        }
        "loading" => {
            let mut s = lock();
            if s.generation != generation { return; }
            s.loading_since = Some(util::now_ms_i64());
            let task = s.current.as_ref().filter(|t| !t.dispatched).map(|t| t.id.clone());
            drop(s);
            if let Some(id) = task {
                broadcast(app, &json!({ "event": "task_starting", "id": id, "elapsed": ev.get("elapsed").cloned().unwrap_or(json!(0)), "stage": ev.get("stage").cloned().unwrap_or(json!("loading agent")) }));
            }
            forward = json!({ "event": "agent_state", "state": "loading" });
        }
        "load_error" => {
            let mut s = lock();
            s.error = ev.get("message").and_then(|v| v.as_str()).unwrap_or("agent load failed").to_string();
        }
        "task_started" => {
            let mut s = lock();
            if let Some(t) = s.current.as_mut() { if t.id == ev.get("id").and_then(|v| v.as_str()).unwrap_or("") { t.status = "running"; } }
        }
        "step" => {
            let mut s = lock();
            let id = ev.get("id").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(t) = s.current.as_mut().filter(|t| t.id == id) {
                t.step = ev.get("step").and_then(|v| v.as_i64()).unwrap_or(t.step);
                t.status = "running";
                t.thought = ev.get("thought").and_then(|v| v.as_str()).unwrap_or("").to_string();
            }
        }
        "task_done" => {
            finish(app, ev.clone());
            return;
        }
        "error" => {
            let id = ev.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let message = ev.get("message").and_then(|v| v.as_str()).unwrap_or("");
            let mine = { lock().current.as_ref().map(|t| t.id == id).unwrap_or(false) };
            if !id.is_empty() && mine && message != "busy" {
                finish(app, json!({ "id": id, "status": "error", "steps": 0, "notes": [], "summary": format!("Computer agent error: {message}"), "error": message }));
            }
        }
        _ => {}
    }
    broadcast(app, &forward);
}

fn run_task(app: &AppHandle, args: &serde_json::Map<String, Value>) -> Value {
    let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if task.is_empty() { return json!({ "ok": false, "error": "task is empty" }); }
    if python_path().is_none() || runner_script().is_none() {
        return json!({ "ok": false, "error": "computer runtime not installed" });
    }
    let configured = { let s = lock(); !s.config.base_url.is_empty() && !s.config.api_key.is_empty() };
    if !configured {
        return json!({ "ok": false, "error": "computer control not configured (no cloud credentials yet)" });
    }
    let max_steps = args.get("maxSteps").and_then(|v| v.as_i64()).unwrap_or(DEFAULT_MAX_STEPS).clamp(1, HARD_MAX_STEPS);
    let id = format!("cu-{}-{:06x}", util::now_ms(), (util::now_ms() as u32) & 0xffffff);
    {
        let mut s = lock();
        if let Some(current) = s.current.as_ref() {
            return json!({ "ok": false, "error": "busy", "busyWith": { "id": current.id, "task": current.task } });
        }
        s.current = Some(Task {
            id: id.clone(), task: task.clone(), source: args.get("source").and_then(|v| v.as_str()).unwrap_or("voice").to_string(),
            max_steps, step: 0, status: "starting", dispatched: false, started_at: util::now_ms_i64(), thought: String::new(),
        });
    }
    broadcast(app, &json!({ "event": "task_queued", "id": id, "task": task, "source": "voice", "max_steps": max_steps }));
    let ready = { let s = lock(); s.state == "ready" && s.child.is_some() };
    if ready {
        dispatch_task(app);
    } else if lock().child.is_none() {
        if !spawn(app) {
            finish(app, json!({ "id": id, "status": "error", "steps": 0, "notes": [], "summary": "The computer agent could not start.", "error": "spawn_failed" }));
        }
    }
    json!({ "ok": true, "taskId": id, "maxSteps": max_steps, "agentReady": ready })
}

fn stop_task(app: &AppHandle, task_id: &str) -> Value {
    let (id, dispatched) = {
        let mut s = lock();
        let Some(t) = s.current.as_ref() else { return json!({ "ok": false, "error": "no such task running" }); };
        if !task_id.is_empty() && t.id != task_id { return json!({ "ok": false, "error": "no such task running" }); }
        (t.id.clone(), t.dispatched)
    };
    if !dispatched {
        finish(app, json!({ "id": id, "status": "stopped", "summary": "Task stopped before it started.", "error": Value::Null, "steps": 0, "notes": [] }));
        return json!({ "ok": true, "taskId": id });
    }
    {
        let mut s = lock();
        send(&mut s, &json!({ "cmd": "stop", "id": id }));
        if let Some(t) = s.current.as_mut() { t.status = "stopping"; }
    }
    broadcast(app, &json!({ "event": "stopping", "id": id }));
    let app2 = app.clone();
    let id2 = id.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(STOP_GRACE_MS));
        let still = { lock().current.as_ref().map(|t| t.id == id2).unwrap_or(false) };
        if still {
            let mut s = lock();
            kill_child(&mut s, "stop timeout");
            drop(s);
            finish(&app2, json!({ "id": id2, "status": "stopped", "summary": "Task stopped.", "error": Value::Null, "steps": 0, "notes": [] }));
        }
    });
    json!({ "ok": true, "taskId": id })
}

fn configure(args: &serde_json::Map<String, Value>) -> Value {
    let mut s = lock();
    if let Some(url) = args.get("baseUrl").and_then(|v| v.as_str()) { s.config.base_url = url.to_string(); }
    if let Some(key) = args.get("apiKey").and_then(|v| v.as_str()) { s.config.api_key = key.to_string(); }
    if let Some(mode) = args.get("mode").and_then(|v| v.as_str()) { s.config.mode = mode.to_string(); }
    if let Some(model) = args.get("plannerModel").and_then(|v| v.as_str()) { s.config.planner = model.to_string(); }
    if let Some(model) = args.get("groundingModel").and_then(|v| v.as_str()) { s.config.grounding = model.to_string(); }
    if let Some(route) = args.get("route").and_then(|v| v.as_str()) { s.config.route = route.to_string(); }
    let changed = s.child.is_some() && fingerprint(&s.config) != s.fingerprint;
    if changed {
        if s.current.is_some() { s.restart_after_task = true; }
        else { kill_child(&mut s, "config changed"); }
    }
    json!({ "ok": true, "configured": !s.config.base_url.is_empty() && !s.config.api_key.is_empty() })
}

pub async fn dispatch(
    app: &AppHandle,
    _window: &WebviewWindow,
    channel: &str,
    args: &[Value],
) -> Option<Result<Value, String>> {
    let obj = util::arg_obj(args).cloned().unwrap_or_default();
    let v = match channel {
        "computer:configure" => configure(&obj),
        "computer:status" => status(),
        "computer:run" => run_task(app, &obj),
        "computer:stop" => stop_task(app, obj.get("taskId").and_then(|v| v.as_str()).unwrap_or("")),
        "computer:result" => {
            let id = obj.get("taskId").and_then(|v| v.as_str()).unwrap_or("");
            match lock().results.get(id).cloned() {
                Some(result) => json!({ "ok": true, "done": true, "result": result }),
                None => json!({ "ok": true, "done": false, "task": lock().current.as_ref().map(|t| json!({ "id": t.id, "task": t.task })) }),
            }
        }
        _ => return None,
    };
    Some(Ok(v))
}

pub fn shutdown() {
    let mut s = lock();
    kill_child(&mut s, "app quit");
}

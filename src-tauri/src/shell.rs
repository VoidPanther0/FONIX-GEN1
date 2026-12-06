//! Application shell: single instance, main window, tray, deep links, lifecycle
//! (port of the window/tray/quit parts of Stonic/main.js).

use std::path::PathBuf;
use std::sync::Mutex;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::webview::Color;
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_deep_link::DeepLinkExt;

use crate::{ipc, ui_server};

const QUIET_LAUNCH_ARG: &str = "--stonic-startup";

pub struct AppState {
    pub port: u16,
    pub media_dir: PathBuf,
    quiet: Mutex<bool>,
    quit_approved: Mutex<bool>,
}

impl AppState {
    pub fn quiet_active(&self) -> bool { *self.quiet.lock().unwrap() }
    pub fn end_quiet(&self) { *self.quiet.lock().unwrap() = false; }
}

fn is_quiet(args: &[String]) -> bool {
    args.iter().any(|a| a == QUIET_LAUNCH_ARG) || std::env::var("STONIC_SIMULATE_STARTUP").as_deref() == Ok("1")
}

fn find_link(args: &[String]) -> Option<String> {
    args.iter().find(|a| a.to_ascii_lowercase().starts_with("fonix://")).cloned()
}

fn resolve_dir(app: &AppHandle, packaged: &str, dev_rel: &str) -> PathBuf {
    if let Ok(res) = app.path().resource_dir() {
        let p = res.join(packaged);
        if p.join(if packaged == "ui" { "index.html" } else { "." }).exists() {
            return p;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(dev_rel)
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    } else {
        let _ = create_window(app, false);
    }
}

pub fn hide_to_background(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

fn handle_deep_link(app: &AppHandle, url: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if crate::account::handle_auth_deep_link(&app, &url).await {
            show_main_window(&app);
        }
    });
}

fn create_window(app: &AppHandle, quiet: bool) -> tauri::Result<()> {
    let port = app.state::<AppState>().port;
    let url = format!("http://127.0.0.1:{port}/");
    let init = format!(
        "window.__FONIX_QUIET__={};\n{}",
        if quiet { "true" } else { "false" },
        include_str!("shim.js")
    );
    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse().unwrap()))
        .title("Fonix")
        .inner_size(1280.0, 800.0)
        .min_inner_size(800.0, 600.0)
        .background_color(Color(11, 14, 20, 255))
        .decorations(false)
        .visible(!quiet)
        .initialization_script(&init)
        .build()?;
    Ok(())
}

/// A secondary transparent overlay window (`?mode=presence`, `?mode=gesture`,
/// `?mode=wallpaper`) served by the same loopback UI server, exactly like
/// Electron's `loadServicePage`. Returns an existing window when the label is
/// already open.
pub fn service_window(
    app: &AppHandle,
    label: &str,
    query: &str,
    width: f64,
    height: f64,
    x: Option<f64>,
    y: Option<f64>,
) -> Option<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window(label) {
        return Some(existing);
    }
    let port = app.state::<AppState>().port;
    let url = format!("http://127.0.0.1:{port}/{query}");
    let init = include_str!("shim.js");
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::External(url.parse().ok()?))
        .title("Fonix")
        .inner_size(width, height)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(false)
        .initialization_script(init);
    if let (Some(x), Some(y)) = (x, y) { builder = builder.position(x, y); }
    builder.build().ok()
}

/// The "living wallpaper" window (`?mode=wallpaper`): a normal (not
/// always-on-top) frameless window that presence.rs re-parents behind the
/// desktop icons. Returns an existing window when it is already open.
pub fn wallpaper_window(app: &AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window("wallpaper") {
        return Some(existing);
    }
    let port = app.state::<AppState>().port;
    let url = format!("http://127.0.0.1:{port}/?mode=wallpaper");
    let init = include_str!("shim.js");
    WebviewWindowBuilder::new(app, "wallpaper", WebviewUrl::External(url.parse().ok()?))
        .title("Fonix Wallpaper")
        .inner_size(64.0, 64.0)
        // Parda par dikhe bina render ho: chhupi WebView2 apna pehla frame
        // nahi banati, aur wallpaper pehle frame par hi "tayyar" kehti hai.
        // attach ise phir icons ke peeche poora phaila deta hai.
        .position(-10000.0, -10000.0)
        .decorations(false)
        .background_color(Color(4, 6, 10, 255))
        .always_on_top(false)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .focused(false)
        .visible(true)
        .initialization_script(init)
        .build()
        .ok()
}

/// `stonic-media://local/videos/<name>` → file in the bundled media dir.
/// Range requests are honoured so MP4 seeking works.
fn media_protocol(ctx: tauri::UriSchemeContext<'_, tauri::Wry>, request: tauri::http::Request<Vec<u8>>) -> tauri::http::Response<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};

    let empty = |status: u16| tauri::http::Response::builder().status(status).body(Vec::new()).unwrap();
    let root = ctx.app_handle().state::<AppState>().media_dir.clone();
    let decoded = percent_encoding::percent_decode_str(request.uri().path()).decode_utf8_lossy().to_string();
    let rel = decoded.trim_start_matches('/');
    let rel = rel.strip_prefix("videos/").unwrap_or(rel);
    if rel.is_empty() { return empty(404); }
    let root_c = match root.canonicalize() { Ok(r) => r, Err(_) => return empty(404) };
    let file = match root_c.join(rel).canonicalize() {
        Ok(f) if f.starts_with(&root_c) => f,
        _ => return empty(404),
    };
    let meta = match std::fs::metadata(&file) { Ok(m) if m.is_file() => m, _ => return empty(404) };
    let size = meta.len();
    let ctype = ui_server::mime(&file);

    if let Some(raw) = request.headers().get("range").and_then(|v| v.to_str().ok()).map(String::from) {
        let spec = raw.trim_start_matches("bytes=");
        let mut parts = spec.splitn(2, '-');
        let start = parts.next().and_then(|s| s.parse::<u64>().ok());
        let end = match parts.next() { Some(e) if !e.is_empty() => e.parse::<u64>().ok(), _ => Some(size.saturating_sub(1)) };
        if let (Some(s), Some(e)) = (start, end) {
            if s <= e && s < size && e < size {
                if let Ok(mut f) = std::fs::File::open(&file) {
                    let _ = f.seek(SeekFrom::Start(s));
                    let mut buf = Vec::new();
                    let _ = f.take(e - s + 1).read_to_end(&mut buf);
                    return tauri::http::Response::builder()
                        .status(206)
                        .header("Content-Type", ctype)
                        .header("Accept-Ranges", "bytes")
                        .header("Content-Range", format!("bytes {}-{}/{}", s, e, size))
                        .header("Access-Control-Allow-Origin", "*")
                        .body(buf).unwrap();
                }
            }
        }
        return tauri::http::Response::builder()
            .status(416)
            .header("Content-Range", format!("bytes */{}", size))
            .body(Vec::new()).unwrap();
    }

    match std::fs::read(&file) {
        Ok(buf) => tauri::http::Response::builder()
            .status(200)
            .header("Content-Type", ctype)
            .header("Accept-Ranges", "bytes")
            .header("Access-Control-Allow-Origin", "*")
            .body(buf).unwrap(),
        Err(_) => empty(404),
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {    let open = MenuItem::with_id(app, "open", "Open Fonix", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Fonix", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &PredefinedMenuItem::separator(app)?, &quit])?;
    TrayIconBuilder::with_id("main")
        .icon(app.default_window_icon().unwrap().clone())
        .tooltip("Fonix")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            "open" => show_main_window(app),
            "quit" => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Every quit path goes through here. Face Lock gating arrives with the Face Lock stage.
pub fn request_quit(app: &AppHandle) {
    *app.state::<AppState>().quit_approved.lock().unwrap() = true;
    crate::voice::shutdown();
    crate::wake_word::shutdown();
    crate::computer::shutdown();
    crate::ptt::shutdown();
    crate::gesture::shutdown(app);
    crate::presence::shutdown(app);
    app.exit(0);
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let quiet = is_quiet(&args);

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(link) = find_link(&argv) {
                handle_deep_link(app, link);
            } else if !is_quiet(&argv) {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .register_uri_scheme_protocol("stonic-media", media_protocol)
        .invoke_handler(tauri::generate_handler![ipc::ipc_invoke, ipc::ipc_send])
        .setup(move |app| {
            let handle = app.handle().clone();
            let dist = resolve_dir(&handle, "ui", "../Desktop UI/dist");
            if !dist.join("index.html").exists() {
                eprintln!("[Fonix] UI build not found at {} — run `npm run build:ui` first.", dist.display());
            }
            let media = resolve_dir(&handle, "videos", "../resources/videos");
            let media_dir = media.clone();
            let port = ui_server::start(dist, media)?;
            app.manage(AppState {
                port,
                media_dir,
                quiet: Mutex::new(quiet),
                quit_approved: Mutex::new(false),
            });

            // fonix:// registration (registry entry on Windows dev runs; the installer sets it for releases).
            #[cfg(any(windows, target_os = "linux"))]
            let _ = app.deep_link().register("fonix");
            let h2 = handle.clone();
            app.deep_link().on_open_url(move |ev| {
                if let Some(u) = ev.urls().first() {
                    handle_deep_link(&h2, u.to_string());
                }
            });
            if let Some(link) = find_link(&args) {
                handle_deep_link(&handle, link);
            }

            create_window(&handle, quiet)?;
            create_tray(&handle)?;
            crate::presence::boot(&handle);
            if quiet {
                crate::presence::set_background(&handle, true);
            }
            // Electron's powerMonitor lock-screen/resume hooks: poll the session
            // state (cheap Win32 call) and re-lock Face Lock when Windows locks.
            let watch = handle.clone();
            std::thread::spawn(move || {
                let mut was_locked = crate::awareness::session_locked();
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(3000));
                    let locked = crate::awareness::session_locked();
                    if locked && !was_locked {
                        crate::facelock::lock_on_system(&watch, "system-lock");
                        crate::gesture::handle_lock(&watch);
                        crate::presence::handle_lock(&watch);
                    } else if !locked && was_locked {
                        crate::presence::resume_after_unlock(&watch);
                    }
                    was_locked = locked;
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // X hides to tray; real quit only via request_quit(). Secondary
            // windows (presence / wallpaper / HUD) close normally.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let approved = *window.app_handle().state::<AppState>().quit_approved.lock().unwrap();
                    if !approved {
                        api.prevent_close();
                        hide_to_background(window.app_handle());
                    }
                }
            }
            if let WindowEvent::Destroyed = event {
                if window.label() == "wallpaper" {
                    crate::presence::on_wallpaper_closed(window.app_handle());
                }
            }
            if let WindowEvent::Resized(_) | WindowEvent::Focused(_) | WindowEvent::Moved(_) = event {
                if window.label() == "main" {
                    crate::presence::on_main_window_event(window.app_handle());
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to build Fonix");

    app.run(|_app, event| {
        // Keep running in the tray when the last window closes.
        if let RunEvent::ExitRequested { api, code, .. } = event {
            if code.is_none() {
                api.prevent_exit();
            }
        }
    });
}

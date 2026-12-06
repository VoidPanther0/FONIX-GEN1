fn main() {
    // App commands must be declared so capabilities can grant them to the loopback UI origin.
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(&["ipc_invoke", "ipc_send"])),
    )
    .expect("failed to run tauri-build");
}

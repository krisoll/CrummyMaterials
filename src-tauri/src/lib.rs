//! Tauri desktop shell. The Rust server runs in-process on localhost and the
//! native webview opens that local URL; the embedded vanilla UI is unchanged.
//!
//! If a CrummyMaterials server is already listening on a local port (for
//! example the headless `crummy-server` or a previous app instance), the new
//! window attaches to it instead of starting a second GPU worker.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crummy_server::updates::UpdateHandle;
use crummy_server::{bind_first_available, projects, router, AppState, Paths, DEFAULT_PORT};
use serde_json::json;
use tauri::{WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_updater::UpdaterExt;
use tokio::sync::mpsc::UnboundedReceiver;
use url::Url;

fn update_error(message: impl Into<String>) -> serde_json::Value {
    json!({
        "state": "error",
        "current_version": crummy_server::VERSION,
        "message": message.into(),
    })
}

async fn run_updater(
    app: tauri::AppHandle,
    handle: UpdateHandle,
    mut commands: UnboundedReceiver<String>,
) {
    let mut pending: Option<tauri_plugin_updater::Update> = None;
    while let Some(command) = commands.recv().await {
        match command.as_str() {
            "check" => {
                handle.set_status(json!({
                    "state": "checking",
                    "current_version": crummy_server::VERSION,
                }));
                let updater = match app.updater_builder().build() {
                    Ok(updater) => updater,
                    Err(err) => {
                        handle.set_status(update_error(format!(
                            "Could not configure the updater: {err}"
                        )));
                        continue;
                    }
                };
                match updater.check().await {
                    Ok(Some(update)) => {
                        handle.set_status(json!({
                            "state": "available",
                            "current_version": update.current_version,
                            "version": update.version,
                            "body": update.body,
                            "date": update.date.map(|d| d.to_string()),
                        }));
                        pending = Some(update);
                    }
                    Ok(None) => {
                        pending = None;
                        handle.set_status(json!({
                            "state": "uptodate",
                            "current_version": crummy_server::VERSION,
                        }));
                    }
                    Err(err) => {
                        pending = None;
                        handle.set_status(update_error(format!("Update check failed: {err}")));
                    }
                }
            }
            "install" => {
                let Some(update) = pending.clone() else {
                    handle.set_status(update_error("No checked update is ready to install."));
                    continue;
                };
                let version = update.version.clone();
                let current = update.current_version.clone();
                handle.set_status(json!({
                    "state": "downloading",
                    "current_version": current,
                    "version": version,
                    "downloaded": 0,
                    "total": null,
                    "percent": 0,
                }));
                let progress_handle = handle.clone();
                let finish_handle = handle.clone();
                let finish_version = version.clone();
                let finish_current = current.clone();
                let result = update
                    .download_and_install(
                        move |chunk_length, content_length| {
                            let mut status = progress_handle.status();
                            let previous = status
                                .get("downloaded")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            let downloaded = previous + chunk_length as u64;
                            let percent = content_length
                                .filter(|total| *total > 0)
                                .map(|total| {
                                    ((downloaded as f64 / total as f64) * 100.0)
                                        .min(100.0)
                                        .round() as u64
                                })
                                .unwrap_or(0);
                            status["state"] = json!("downloading");
                            status["downloaded"] = json!(downloaded);
                            status["total"] = json!(content_length);
                            status["percent"] = json!(percent);
                            progress_handle.set_status(status);
                        },
                        move || {
                            finish_handle.set_status(json!({
                                "state": "installing",
                                "current_version": finish_current,
                                "version": finish_version,
                            }));
                        },
                    )
                    .await;
                match result {
                    Ok(()) => {
                        handle.set_status(json!({
                            "state": "restarting",
                            "current_version": current,
                            "version": version,
                        }));
                        // Windows exits the app while launching the NSIS updater;
                        // other platforms restart explicitly after install.
                        tokio::time::sleep(Duration::from_millis(900)).await;
                        app.restart();
                    }
                    Err(err) => {
                        handle.set_status(update_error(format!("Update install failed: {err}")));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Probe localhost ports for an existing CrummyMaterials `/api/health`.
fn find_running_server() -> Option<u16> {
    for offset in 0..20u16 {
        let port = DEFAULT_PORT.saturating_add(offset);
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(120)) else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        if stream
            .write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .is_err()
        {
            continue;
        }
        let mut response = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    response.extend_from_slice(&chunk[..n]);
                    if response.len() > 32 * 1024 {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&response);
        if text.contains("\"app\":\"CrummyMaterials\"")
            || text.contains("\"app\": \"CrummyMaterials\"")
        {
            return Some(port);
        }
    }
    None
}

pub fn run() {
    let owns_server = Arc::new(AtomicBool::new(false));
    let owns_setup = owns_server.clone();
    let cleanup_paths = Paths::discover();
    let cleanup_setup = cleanup_paths.clone();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            let port;
            if let Some(existing) = find_running_server() {
                port = existing;
                eprintln!("CrummyMaterials desktop attaching to running server on port {port}");
            } else {
                owns_setup.store(true, Ordering::SeqCst);
                let paths = cleanup_setup.clone();
                eprintln!(
                    "CrummyMaterials {} desktop | data: {} | models: {}",
                    crummy_server::VERSION,
                    paths.app_data.display(),
                    paths.model_dir.display()
                );

                let (listener, bound_port) =
                    tauri::async_runtime::block_on(bind_first_available(DEFAULT_PORT, 20))
                        .map_err(|err| {
                            std::io::Error::new(
                                std::io::ErrorKind::AddrInUse,
                                format!("Could not bind a local port for CrummyMaterials: {err}"),
                            )
                        })?;
                port = bound_port;

                let (update_handle, update_rx) = UpdateHandle::new();
                let state = tauri::async_runtime::block_on(AppState::new_with_update(
                    paths,
                    Some(update_handle.clone()),
                ));
                let updater_app = app.handle().clone();
                tauri::async_runtime::spawn(run_updater(updater_app, update_handle, update_rx));
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = axum::serve(listener, router(state)).await {
                        eprintln!("CrummyMaterials server stopped: {err}");
                    }
                });
            }

            let url = Url::parse(&format!("http://127.0.0.1:{port}/"))?;
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url))
                .title("CrummyMaterials")
                .inner_size(1480.0, 960.0)
                .min_inner_size(1080.0, 700.0)
                // Let WebView2 deliver HTML5 drag/drop events for files; Tauri's
                // native drop handler otherwise swallows OS file drops.
                .disable_drag_drop_handler()
                .build()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building CrummyMaterials");

    app.run(move |_app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if owns_server.load(Ordering::SeqCst) {
                // Ephemeral generated textures/cutouts are cleared on exit; the
                // next launch also clears leftovers after a crash.
                projects::cleanup_cache(&cleanup_paths);
            }
        }
    });
}

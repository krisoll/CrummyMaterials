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

use crummy_server::{bind_first_available, projects, router, AppState, Paths, DEFAULT_PORT};
use tauri::{WebviewUrl, WebviewWindowBuilder};
use url::Url;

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

                let state = tauri::async_runtime::block_on(AppState::new(paths));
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

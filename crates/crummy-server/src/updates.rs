//! Auto-update bridge between the HTTP UI and the Tauri updater task.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

#[derive(Clone)]
pub struct UpdateHandle {
    status: Arc<Mutex<Value>>,
    commands: UnboundedSender<String>,
}

impl UpdateHandle {
    pub fn new() -> (Self, UnboundedReceiver<String>) {
        let (tx, rx) = unbounded_channel();
        (
            Self {
                status: Arc::new(Mutex::new(json!({
                    "state": "idle",
                    "current_version": crate::config::VERSION,
                }))),
                commands: tx,
            },
            rx,
        )
    }

    pub fn status(&self) -> Value {
        self.status
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(
                |_| json!({"state": "error", "message": "Update status is unavailable."}),
            )
    }

    pub fn set_status(&self, value: Value) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = value;
        }
    }

    pub fn send(&self, command: &str) -> bool {
        self.commands.send(command.to_string()).is_ok()
    }
}

pub fn unsupported_status() -> Value {
    json!({
        "state": "unsupported",
        "current_version": crate::config::VERSION,
        "message": "Auto-update is available in the installed desktop app.",
    })
}

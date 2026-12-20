//! CrummyMaterials server library.
//!
//! The Rust server owns the HTTP API, jobs and archives, the palette reduction
//! engine, Background Remover result storage, and Blender add-on packaging.
//! Heavy GPU inference stays in a local Python sidecar worker.

pub mod app;
pub mod bg_store;
pub mod config;
pub mod jobs;
pub mod material_export;
pub mod palette;
pub mod photo;
pub mod postprocess;
pub mod projects;
pub mod updates;
pub mod worker;

pub use app::{bind_first_available, router, run_cli, serve_listener, AppState};
pub use config::{Paths, DEFAULT_PORT, VERSION};

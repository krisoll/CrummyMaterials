//! Runtime configuration, directory discovery and shared constants.

use std::env;
use std::path::{Path, PathBuf};

pub const VERSION: &str = env!("CRUMMY_VERSION");
pub const ADDON_VERSION: &str = env!("CRUMMY_ADDON_VERSION");
pub const ADDON_FILENAME_PREFIX: &str = "crummy_materials_blender";
pub const APP_NAME: &str = "CrummyMaterials";
pub const DEFAULT_PORT: u16 = 8765;
pub const SERVER_BIND: &str = "127.0.0.1";

pub const MODEL_REPO_ID: &str = "gvecchio/StableMaterials";
pub const MODEL_REVISION: &str = "4d452731535bd5c74261d6645623a573326f6f36";
pub const MODEL_README_URL: &str = "https://huggingface.co/gvecchio/StableMaterials";

pub const BG_MODEL_REPO_ID: &str = "ZhengPeng7/BiRefNet-V2-DIS5K";
pub const BG_MODEL_REVISION: &str = "aac41a2f9b42a1a43b6b386f938c8dfbad41e91f";
pub const BG_MODEL_NAME: &str = "BiRefNet-V2-DIS5K";
pub const BG_LICENSE_NAME: &str = "MIT (with DINOv3-licensed backbone)";
pub const BG_LICENSE_URL: &str = "https://huggingface.co/ZhengPeng7/BiRefNet-V2-DIS5K";
pub const BG_REQUIRED_FILES: [&str; 6] = [
    "config.json",
    "modeling_birefnet_v2.py",
    "blocks_birefnet_v2.py",
    "configuration_birefnet_v2.py",
    "preprocessor_config.json",
    "model.safetensors",
];

pub const MAX_BG_UPLOAD_BYTES: usize = 256 * 1024 * 1024;
pub const BG_MAX_SIDE: u32 = 8192;
pub const MAX_UPLOAD_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_CANDIDATES: i64 = 8;
pub const DEFAULT_NEGATIVE_PROMPT: &str = "blurry, low quality, distorted, visible seams, watermark, text, logo, strong directional lighting, hard shadows";
pub const NATIVE_SIZE: u32 = 512;
pub const DEFAULT_SIZE: u32 = 512;
pub const DEFAULT_GUIDE_STRENGTH: f64 = 0.35;
pub const SUPPORTED_SIZES: [u32; 8] = [64, 128, 256, 512, 768, 1024, 1536, 2048];

pub const MAX_ERODE: i32 = 20;
pub const MAX_FEATHER: f64 = 20.0;
pub const THUMB_SIZE: u32 = 160;
pub const HISTORY_LIMIT: usize = 40;

pub const SOURCE_DIR_NAME: &str = ".source";
pub const BASECOLOR_FILE: &str = "T_Material_BaseColor.png";

/// Validate edge refinement values (pixels), mirroring `app.bg_store.validate_edges`.
pub fn validate_edges(erode: i64, feather: f64) -> Result<(i32, f64), String> {
    if !(-MAX_ERODE as i64..=MAX_ERODE as i64).contains(&erode) {
        return Err(format!(
            "erode must be between -{MAX_ERODE} and {MAX_ERODE} pixels."
        ));
    }
    if !feather.is_finite() || !(0.0..=MAX_FEATHER).contains(&feather) {
        return Err(format!(
            "feather must be between 0 and {MAX_FEATHER} pixels."
        ));
    }
    Ok((erode as i32, feather))
}

pub fn addon_filename(version: &str) -> String {
    format!("{ADDON_FILENAME_PREFIX}-{version}.zip")
}

pub fn bg_model_present(model_dir: &Path) -> bool {
    BG_REQUIRED_FILES.iter().all(|rel| {
        let path = model_dir.join(rel);
        path.metadata()
            .map(|m| m.is_file() && m.len() > 0)
            .unwrap_or(false)
    })
}

pub fn model_dir_files_present(model_dir: &Path) -> bool {
    model_dir.join("model_index.json").is_file() && model_dir.join("pipeline.py").is_file()
}

/// Normalize a prompt into a short filename slug (same rules as `app.jobs.slugify`).
pub fn slugify(text: &str, fallback: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed: String = out.trim_matches('-').chars().take(40).collect();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.trim_matches('-').to_string()
    }
}

/// ISO-8601 UTC timestamp like Python's `datetime.now(timezone.utc).isoformat(timespec="seconds")`.
pub fn utc_now() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S+00:00")
        .to_string()
}

fn local_app_data() -> PathBuf {
    // Keep mutable data (models, outputs, worker env) outside the installer's
    // default install folder `%LOCALAPPDATA%\CrummyMaterials`, so upgrades and
    // uninstalls never touch generated materials or downloaded weights.
    if let Ok(v) = env::var("LOCALAPPDATA") {
        if !v.trim().is_empty() {
            return PathBuf::from(v).join("CrummyMaterialsData");
        }
    }
    if let Ok(v) = env::var("APPDATA") {
        if !v.trim().is_empty() {
            return PathBuf::from(v).join("CrummyMaterialsData");
        }
    }
    if let Ok(v) = env::var("HOME") {
        if !v.trim().is_empty() {
            return PathBuf::from(v).join(".local/share/CrummyMaterialsData");
        }
    }
    PathBuf::from(".crummy-materials")
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Find the source checkout when running from `cargo run` / `target/debug|cargo build`.
fn detect_project_root() -> Option<PathBuf> {
    let mut starts: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        starts.push(cwd);
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            starts.push(dir.to_path_buf());
        }
    }
    for start in starts {
        let mut cur = Some(start.as_path());
        let mut depth = 0;
        while let Some(dir) = cur {
            let looks_like_repo = dir.join("worker").join("crummy_worker.py").is_file()
                && dir.join("app").join("engine.py").is_file()
                && dir
                    .join("blender_addon")
                    .join("blender_manifest.toml")
                    .is_file();
            if looks_like_repo {
                return Some(dir.to_path_buf());
            }
            depth += 1;
            if depth > 8 {
                break;
            }
            cur = dir.parent();
        }
    }
    None
}

#[derive(Debug, Clone)]
pub struct Paths {
    pub project_root: Option<PathBuf>,
    /// Per-user application data (worker extraction, managed environments, logs).
    pub app_data: PathBuf,
    /// Ephemeral session cache cleared when the app closes/starts. Generated
    /// materials and cutouts live here until the user saves a project/export.
    pub cache_root: PathBuf,
    pub model_dir: PathBuf,
    pub bg_model_dir: PathBuf,
    pub output_dir: PathBuf,
    pub bg_output_dir: PathBuf,
    /// True when output_dir/bg_output_dir are the ephemeral cache directories
    /// (i.e. not the legacy CRUMMY_OUTPUT_DIR/CRUMMY_BG_OUTPUT_DIR overrides).
    pub output_is_cache: bool,
    pub bg_output_is_cache: bool,
}

impl Paths {
    pub fn discover() -> Self {
        let project_root = detect_project_root();
        let app_data = env_path("CRUMMY_APP_DATA").unwrap_or_else(local_app_data);
        let cache_root = env_path("CRUMMY_CACHE_DIR").unwrap_or_else(|| app_data.join("cache"));
        let data_base = env_path("CRUMMY_DATA_DIR").unwrap_or_else(|| {
            if let Some(root) = &project_root {
                root.clone()
            } else {
                app_data.clone()
            }
        });
        let model_dir = env_path("CRUMMY_MODEL_DIR")
            .unwrap_or_else(|| data_base.join("models").join("StableMaterials"));
        let bg_model_dir = env_path("CRUMMY_BG_MODEL_DIR")
            .unwrap_or_else(|| data_base.join("models").join("bg-removal").join("BiRefNet-V2-DIS5K"));
        // Session outputs are ephemeral cache by default. The legacy env vars
        // remain explicit persistent overrides for tests/reference setups.
        let (output_dir, output_is_cache) = match env_path("CRUMMY_OUTPUT_DIR") {
            Some(dir) => (dir, false),
            None => (cache_root.join("outputs"), true),
        };
        let (bg_output_dir, bg_output_is_cache) = match env_path("CRUMMY_BG_OUTPUT_DIR") {
            Some(dir) => (dir, false),
            None => (cache_root.join("bg_outputs"), true),
        };
        Self {
            project_root,
            app_data,
            cache_root,
            model_dir,
            bg_model_dir,
            output_dir,
            bg_output_dir,
            output_is_cache,
            bg_output_is_cache,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_prompts_like_the_python_reference() {
        assert_eq!(
            slugify("Weathered Red Brick Wall, mortar!", "fallback"),
            "weathered-red-brick-wall-mortar"
        );
        assert_eq!(
            slugify("   ", "20261219-120000-abcdef"),
            "20261219-120000-abcdef"
        );
        assert!(slugify(&"a".repeat(80), "x").len() <= 40);
    }

    #[test]
    fn version_and_addon_name_agree() {
        assert_eq!(VERSION, ADDON_VERSION);
        assert_eq!(
            addon_filename(ADDON_VERSION),
            format!("crummy_materials_blender-{VERSION}.zip")
        );
    }

    #[test]
    fn edge_limits() {
        assert_eq!(validate_edges(-20, 20.0).unwrap(), (-20, 20.0));
        assert!(validate_edges(21, 0.0).is_err());
        assert!(validate_edges(0, -0.1).is_err());
        assert!(validate_edges(0, f64::NAN).is_err());
    }
}

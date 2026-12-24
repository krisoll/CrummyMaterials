//! Axum HTTP application for CrummyMaterials.
//!
//! Route names, payloads and error messages mirror the Python FastAPI
//! reference (`app/main.py`) so the embedded browser UI, the Blender add-on
//! and existing results keep working unchanged.

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{
    DefaultBodyLimit, FromRequest, Multipart, Path as AxPath, Query, Request, State,
};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use image::{DynamicImage, Rgb, RgbImage};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc};

use crate::bg_store::{cutout_filename, mask_filename, zip_filename, BGStore, BgError};
use crate::config::{
    addon_filename, bg_model_present, validate_edges, ADDON_VERSION, APP_NAME, BASECOLOR_FILE,
    BG_MAX_SIDE, DEFAULT_GUIDE_STRENGTH, DEFAULT_NEGATIVE_PROMPT, DEFAULT_SIZE,
    MAX_BG_UPLOAD_BYTES, MAX_CANDIDATES, MAX_UPLOAD_BYTES, MODEL_README_URL, MODEL_REPO_ID,
    MODEL_REVISION, NATIVE_SIZE, SOURCE_DIR_NAME, SUPPORTED_SIZES, VERSION,
};
use crate::jobs::{replace_with_retry, write_text_retry, Job, JobParams, JobStore};
use crate::palette::{
    apply_palette, encode_png_rgb, palette_png_bytes, parse_palette_bytes, read_palette_png,
    RgbColor, MAX_PALETTE_BYTES, PATTERNS,
};
use crate::postprocess::basecolor_seam;
use crate::projects;
use crate::worker::{addon_zip_bytes, Worker};

// Embedded frontend assets (the browser UI is plain HTML/CSS/JS: no Node build).
const INDEX_HTML: &[u8] = include_bytes!("../../../app/static/index.html");
const APP_JS: &[u8] = include_bytes!("../../../app/static/app.js");
const BG_JS: &[u8] = include_bytes!("../../../app/static/bg.js");
const PERSPECTIVE_JS: &[u8] = include_bytes!("../../../app/static/perspective.js");
const STYLES_CSS: &[u8] = include_bytes!("../../../app/static/styles.css");
const STUDIO_CSS: &[u8] = include_bytes!("../../../app/static/studio.css");
const LAYOUT_JS: &[u8] = include_bytes!("../../../app/static/layout.js");

pub struct AppStateInner {
    pub paths: crate::config::Paths,
    pub jobs: JobStore,
    pub bg: BGStore,
    pub worker: Worker,
    pub queue_tx: mpsc::UnboundedSender<String>,
    pub updates: Option<crate::updates::UpdateHandle>,
    pub resize_lock: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<AppStateInner>,
}

type ApiResult<T> = Result<T, Response>;

impl AppState {
    pub async fn new(paths: crate::config::Paths) -> Self {
        Self::new_with_update(paths, None).await
    }

    pub async fn new_with_update(
        paths: crate::config::Paths,
        updates: Option<crate::updates::UpdateHandle>,
    ) -> Self {
        // Ephemeral session cache: always start from a clean slate so nothing
        // generated in a previous run survives unless the user saved it.
        let _ = fs::create_dir_all(&paths.cache_root);
        if paths.output_is_cache {
            let _ = crate::projects::clear_directory(&paths.output_dir);
        }
        if paths.bg_output_is_cache {
            let _ = crate::projects::clear_directory(&paths.bg_output_dir);
        }
        let refs = paths.cache_root.join("references");
        if paths.output_is_cache && refs.is_dir() {
            let _ = fs::remove_dir_all(&refs);
        }
        let _ = fs::create_dir_all(&paths.output_dir);
        let _ = fs::create_dir_all(&paths.bg_output_dir);
        let jobs = JobStore::load(paths.output_dir.clone());
        let bg = BGStore::new(paths.bg_output_dir.clone());
        let worker = Worker::spawn(paths.clone()).await;
        if let Some(err) = worker.startup_error() {
            eprintln!("[worker] {err}");
        }
        let (queue_tx, queue_rx) = mpsc::unbounded_channel::<String>();
        let state = Self {
            inner: Arc::new(AppStateInner {
                paths,
                jobs,
                bg,
                worker,
                queue_tx,
                updates,
                resize_lock: tokio::sync::Mutex::new(()),
            }),
        };
        let queue_state = state.clone();
        tokio::spawn(async move {
            run_queue(queue_rx, queue_state).await;
        });
        state
    }
}

// ---------------------------------------------------------------------------
// Response and multipart helpers
// ---------------------------------------------------------------------------

fn api_error(status: StatusCode, message: impl Into<String>) -> Response {
    let mut response = (status, Json(json!({"detail": message.into()}))).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn json_ok(value: Value) -> Response {
    (StatusCode::OK, Json(value)).into_response()
}

fn safe_header_filename(name: &str) -> String {
    name.replace(['"', '\r', '\n'], "")
}

fn bytes_response(bytes: Vec<u8>, content_type: &'static str) -> Response {
    let mut response = Response::new(Body::from(bytes));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

fn attachment_response(bytes: Vec<u8>, content_type: &'static str, filename: &str) -> Response {
    let mut response = bytes_response(bytes, content_type);
    if let Ok(value) = HeaderValue::from_str(&format!(
        "attachment; filename=\"{}\"",
        safe_header_filename(filename)
    )) {
        response
            .headers_mut()
            .insert(header::CONTENT_DISPOSITION, value);
    }
    response
}

fn png_response(bytes: Vec<u8>) -> Response {
    let mut response = bytes_response(bytes, "image/png");
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn read_file_bytes(path: &FsPath) -> Result<Vec<u8>, Response> {
    fs::read(path).map_err(|_| api_error(StatusCode::NOT_FOUND, "File not found."))
}

#[derive(Default)]
struct FormUpload {
    fields: HashMap<String, String>,
    file_name: Option<String>,
    file_bytes: Option<Vec<u8>>,
}

async fn read_multipart(multipart: &mut Multipart, file_field: &str) -> ApiResult<FormUpload> {
    let mut out = FormUpload::default();
    loop {
        let field = multipart
            .next_field()
            .await
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Invalid form data: {e}")))?;
        let Some(field) = field else { break };
        let name = field.name().unwrap_or("").to_string();
        if name == file_field {
            let fname = field.file_name().map(|s| s.to_string());
            if let Some(fname) = fname {
                if !fname.is_empty() {
                    let bytes = field.bytes().await.map_err(|e| {
                        api_error(StatusCode::BAD_REQUEST, format!("Invalid upload: {e}"))
                    })?;
                    out.file_name = Some(fname);
                    out.file_bytes = Some(bytes.to_vec());
                }
            }
        } else {
            let text = field.text().await.map_err(|e| {
                api_error(
                    StatusCode::BAD_REQUEST,
                    format!("Invalid form field '{name}': {e}"),
                )
            })?;
            out.fields.insert(name, text);
        }
    }
    Ok(out)
}

/// Read a multipart or URL-encoded form body into text fields plus one
/// optional file. FastAPI's `Form(...)` accepts both encodings; supporting
/// both keeps scripts/tests written for the Python reference working.
async fn read_request_form<S: Send + Sync>(
    request: Request,
    state: &S,
    file_field: &str,
) -> ApiResult<FormUpload> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.starts_with("multipart/form-data") {
        let mut multipart = Multipart::from_request(request, state)
            .await
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, e.body_text()))?;
        read_multipart(&mut multipart, file_field).await
    } else {
        let bytes = axum::body::to_bytes(request.into_body(), 300 * 1024 * 1024)
            .await
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Invalid form body: {e}")))?;
        let mut fields = HashMap::new();
        for (key, value) in form_urlencoded::parse(&bytes) {
            fields.insert(key.to_string(), value.to_string());
        }
        Ok(FormUpload {
            fields,
            file_name: None,
            file_bytes: None,
        })
    }
}

fn field_str(fields: &HashMap<String, String>, key: &str, default: &str) -> String {
    fields
        .get(key)
        .cloned()
        .unwrap_or_else(|| default.to_string())
}

fn parse_bool_text(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "t" | "y" => Some(true),
        "false" | "0" | "no" | "off" | "f" | "n" | "" => Some(false),
        _ => None,
    }
}

fn bool_field(fields: &HashMap<String, String>, key: &str, default: bool) -> ApiResult<bool> {
    match fields.get(key) {
        None => Ok(default),
        Some(text) => parse_bool_text(text)
            .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, format!("{key} must be a boolean."))),
    }
}

fn parse_field<T: std::str::FromStr>(
    fields: &HashMap<String, String>,
    key: &str,
    default: T,
) -> ApiResult<T> {
    match fields.get(key) {
        None => Ok(default),
        Some(text) => text
            .trim()
            .parse::<T>()
            .map_err(|_| api_error(StatusCode::BAD_REQUEST, format!("Invalid value for {key}."))),
    }
}

fn parse_opt_i64(text: Option<&String>, default: i64, message: &str) -> ApiResult<i64> {
    match text {
        None => Ok(default),
        Some(value) => value
            .trim()
            .parse::<i64>()
            .map_err(|_| api_error(StatusCode::BAD_REQUEST, message)),
    }
}

fn parse_opt_f64(text: Option<&String>, default: f64, message: &str) -> ApiResult<f64> {
    match text {
        None => Ok(default),
        Some(value) => value
            .trim()
            .parse::<f64>()
            .map_err(|_| api_error(StatusCode::BAD_REQUEST, message)),
    }
}

fn validate_palette_fields(fields: &HashMap<String, String>) -> ApiResult<(String, i64, f64)> {
    let pattern = field_str(fields, "palette_pattern", "bayer8")
        .trim()
        .to_lowercase();
    if !PATTERNS.contains(&pattern.as_str()) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("palette_pattern must be one of: {}.", PATTERNS.join(", ")),
        ));
    }
    let scale = parse_field::<i64>(fields, "palette_scale", 1)?;
    if !(1..=16).contains(&scale) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "palette_scale must be between 1 and 16.",
        ));
    }
    let strength = parse_field::<f64>(fields, "palette_strength", 1.0)?;
    if !(0.0..=1.0).contains(&strength) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "palette_strength must be between 0 and 1.",
        ));
    }
    Ok((pattern, scale, strength))
}

fn resolve_palette(upload: &FormUpload, stored_path: &FsPath) -> ApiResult<Vec<RgbColor>> {
    if let (Some(fname), Some(bytes)) = (&upload.file_name, &upload.file_bytes) {
        if bytes.len() > MAX_PALETTE_BYTES {
            return Err(api_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Palette file is too large (max 1 MB).",
            ));
        }
        if !bytes.is_empty() {
            return parse_palette_bytes(bytes, fname)
                .map_err(|e| api_error(StatusCode::BAD_REQUEST, e));
        }
    }
    if stored_path.is_file() {
        if let Ok(colors) = read_palette_png(stored_path) {
            return Ok(colors);
        }
    }
    Err(api_error(
        StatusCode::BAD_REQUEST,
        "Upload a palette PNG or .pal file.",
    ))
}

fn flatten_dynamic_rgb(img: &DynamicImage) -> RgbImage {
    if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let p = rgba.get_pixel(x, y);
            let a = p[3] as u32;
            let comp = |c: u8| -> u8 {
                (((c as u32 * a + 255 * (255 - a)) as f64) / 255.0)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            Rgb([comp(p[0]), comp(p[1]), comp(p[2])])
        })
    } else {
        img.to_rgb8()
    }
}

fn load_reference_rgb(bytes: &[u8]) -> Result<RgbImage, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    Ok(flatten_dynamic_rgb(&img))
}

fn epoch_millis() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------------
// Frontend assets and output files
// ---------------------------------------------------------------------------

async fn index() -> Response {
    bytes_response(INDEX_HTML.to_vec(), "text/html; charset=utf-8")
}

async fn static_asset(AxPath(path): AxPath<String>) -> Response {
    // The embedded static assets are intentionally a small fixed set.
    let asset: (&[u8], &'static str) = match path.as_str() {
        "app.js" => (APP_JS, "text/javascript; charset=utf-8"),
        "bg.js" => (BG_JS, "text/javascript; charset=utf-8"),
        "perspective.js" => (PERSPECTIVE_JS, "text/javascript; charset=utf-8"),
        "styles.css" => (STYLES_CSS, "text/css; charset=utf-8"),
        "studio.css" => (STUDIO_CSS, "text/css; charset=utf-8"),
        "layout.js" => (LAYOUT_JS, "text/javascript; charset=utf-8"),
        "index.html" => (INDEX_HTML, "text/html; charset=utf-8"),
        _ => return api_error(StatusCode::NOT_FOUND, "Not found."),
    };
    let mut response = bytes_response(asset.0.to_vec(), asset.1);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn safe_tail_path(root: &FsPath, tail: &str) -> Option<PathBuf> {
    if tail.is_empty() || tail.contains('\\') || tail.contains(':') {
        return None;
    }
    let rel = FsPath::new(tail);
    let mut out = PathBuf::from(root);
    let mut count = 0usize;
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => {
                let text = part.to_string_lossy();
                if text.is_empty() || text == "." || text == ".." {
                    return None;
                }
                out.push(part);
                count += 1;
            }
            _ => return None,
        }
    }
    if count == 0 {
        None
    } else {
        Some(out)
    }
}

async fn output_file(State(state): State<AppState>, AxPath(tail): AxPath<String>) -> Response {
    let Some(path) = safe_tail_path(&state.inner.paths.output_dir, &tail) else {
        return api_error(StatusCode::NOT_FOUND, "File not found.");
    };
    let Ok(bytes) = fs::read(&path) else {
        return api_error(StatusCode::NOT_FOUND, "File not found.");
    };
    let content_type = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
    {
        Some(ext) if ext == "png" => "image/png",
        Some(ext) if ext == "json" => "application/json",
        Some(ext) if ext == "zip" => "application/zip",
        _ => "application/octet-stream",
    };
    let mut response = bytes_response(bytes, content_type);
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn fallback() -> Response {
    api_error(StatusCode::NOT_FOUND, "Not Found")
}

async fn no_store(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut response = next.run(req).await;
    if path == "/"
        || path.starts_with("/static/")
        || path.starts_with("/api/")
        || path.starts_with("/outputs/")
    {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

// ---------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------

async fn fetch_worker_status(state: &AppState) -> Value {
    if state.inner.worker.ready() {
        match state
            .inner
            .worker
            .request(json!({"op": "status"}), 700)
            .await
        {
            Ok(value) if value.get("model").is_some() && value.get("bg").is_some() => value,
            _ => state.inner.worker.fallback_health(),
        }
    } else {
        state.inner.worker.fallback_health()
    }
}

async fn health(State(state): State<AppState>) -> Response {
    let status = fetch_worker_status(&state).await;
    let busy = state.inner.jobs.any_busy();
    json_ok(json!({
        "app": APP_NAME,
        "version": VERSION,
        "model": status.get("model").cloned().unwrap_or(Value::Null),
        "model_repo": MODEL_REPO_ID,
        "model_revision": MODEL_REVISION,
        "model_card": MODEL_README_URL,
        "native_size": NATIVE_SIZE,
        "sizes": SUPPORTED_SIZES,
        "generation_sizes": [512, 768, 1024],
        "default_render_size": 512,
        "busy": busy,
        "output_dir": state.inner.paths.output_dir,
        "bg_output_dir": state.inner.paths.bg_output_dir,
        "session_cache": state.inner.paths.output_is_cache,
        "blender_addon": {
            "version": ADDON_VERSION,
            "url": "/api/blender/addon.zip",
            "filename": addon_filename(ADDON_VERSION),
        },
        "defaults": {
            "negative_prompt": DEFAULT_NEGATIVE_PROMPT,
            "guidance": 7.5,
            "candidates": 4,
            "size": DEFAULT_SIZE,
            "guide_strength": DEFAULT_GUIDE_STRENGTH,
            "lcm_steps": 4,
            "standard_steps": 50,
        },
    }))
}

// ---------------------------------------------------------------------------
// PBR jobs
// ---------------------------------------------------------------------------

async fn list_jobs(State(state): State<AppState>) -> Response {
    json_ok(Value::Array(state.inner.jobs.list_public(30)))
}

async fn get_job(State(state): State<AppState>, AxPath(job_id): AxPath<String>) -> Response {
    match state.inner.jobs.public_job(&job_id) {
        Some(job) => json_ok(job),
        None => api_error(StatusCode::NOT_FOUND, "Job not found."),
    }
}

async fn create_job(State(state): State<AppState>, request: Request) -> Response {
    let upload = match read_request_form(request, &state, "reference").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match create_job_inner(state, upload).await {
        Ok(response) => response,
        Err(response) => response,
    }
}

async fn create_job_inner(state: AppState, upload: FormUpload) -> ApiResult<Response> {
    let fields = &upload.fields;

    let mut prompt = field_str(fields, "prompt", "").trim().to_string();
    let negative_prompt = field_str(fields, "negative_prompt", DEFAULT_NEGATIVE_PROMPT)
        .trim()
        .to_string();
    let mode = field_str(fields, "mode", "lcm");
    let seed = parse_field::<i64>(fields, "seed", 0)?;
    let candidates = parse_field::<i64>(fields, "candidates", 4)?;
    let mut steps = parse_field::<i64>(fields, "steps", 0)?;
    let guidance = parse_field::<f64>(fields, "guidance", 7.5)?;
    let size = parse_field::<i64>(fields, "size", DEFAULT_SIZE as i64)?;
    let requested_render = match fields.get("render_size") {
        Some(text) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| api_error(StatusCode::BAD_REQUEST, "Invalid value for render_size."))?,
        None => {
            if size == 768 || size == 1024 {
                size
            } else {
                512
            }
        }
    };
    if !matches!(requested_render, 512 | 768 | 1024) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "render_size must be one of: 512, 768, 1024.",
        ));
    }
    let reference_mode = field_str(fields, "reference_mode", "ai")
        .trim()
        .to_lowercase();
    let mut guide_prompt = field_str(fields, "guide_prompt", "").trim().to_string();
    let mut guide_strength = parse_field::<f64>(fields, "guide_strength", DEFAULT_GUIDE_STRENGTH)?;
    let tileable = bool_field(fields, "tileable", true)?;

    if !matches!(reference_mode.as_str(), "ai" | "faithful") {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "reference_mode must be 'ai' or 'faithful'.",
        ));
    }
    if prompt.chars().count() > 2000 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Prompt is too long (max 2000 chars).",
        ));
    }
    if negative_prompt.chars().count() > 2000 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Negative prompt is too long (max 2000 chars).",
        ));
    }
    if guide_prompt.chars().count() > 2000 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Text guidance is too long (max 2000 chars).",
        ));
    }
    if !(0.0..=1.0).contains(&guide_strength) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "guide_strength must be between 0 and 1.",
        ));
    }
    if !matches!(mode.as_str(), "lcm" | "standard") {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "mode must be 'lcm' or 'standard'.",
        ));
    }
    if !(1..=MAX_CANDIDATES).contains(&candidates) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("candidates must be between 1 and {MAX_CANDIDATES}."),
        ));
    }
    if !(0..=0xFFFF_FFFFi64).contains(&seed) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "seed must be between 0 and 4294967295.",
        ));
    }
    if !(1.0..=20.0).contains(&guidance) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "guidance must be between 1 and 20.",
        ));
    }
    if !SUPPORTED_SIZES.iter().any(|s| *s as i64 == size) {
        let allowed = SUPPORTED_SIZES
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("size must be one of: {allowed}."),
        ));
    }

    // New flow: generation always starts at its native render size; output
    // size changes happen afterwards through the live resize endpoint.
    let size = requested_render;
    if steps <= 0 {
        steps = if mode == "lcm" { 4 } else { 50 };
    }
    if mode == "lcm" && !(1..=12).contains(&steps) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "LCM steps must be between 1 and 12.",
        ));
    }
    if mode == "standard" && !(10..=60).contains(&steps) {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Standard mode steps must be between 10 and 60.",
        ));
    }

    let mut reference_bytes: Option<Vec<u8>> = None;
    if let (Some(_), Some(bytes)) = (&upload.file_name, &upload.file_bytes) {
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(api_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Reference image is too large (max 256 MB).",
            ));
        }
        if !bytes.is_empty() {
            reference_bytes = Some(bytes.clone());
        }
    }

    if reference_mode == "faithful" {
        if reference_bytes.is_none() {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "Photo Material requires a reference image.",
            ));
        }
        if !(1..=4).contains(&candidates) {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "Photo Material supports 1 to 4 variants.",
            ));
        }
        prompt = String::new();
        guide_prompt = String::new();
        guide_strength = 0.0;
    } else if prompt.is_empty() && reference_bytes.is_none() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Enter a material prompt or upload a reference image.",
        ));
    } else if reference_bytes.is_none() {
        if !guide_prompt.is_empty() {
            return Err(api_error(
                StatusCode::BAD_REQUEST,
                "Text guidance requires a reference image.",
            ));
        }
        guide_strength = 0.0;
    } else if guide_prompt.is_empty() {
        guide_strength = 0.0;
    }

    let reference = match &reference_bytes {
        Some(bytes) => match load_reference_rgb(bytes) {
            Ok(image) => Some(image),
            Err(_) => {
                return Err(api_error(
                    StatusCode::BAD_REQUEST,
                    "Could not read the reference image. Upload a valid PNG, JPG, or WebP.",
                ))
            }
        },
        None => None,
    };

    let photo_settings = match fields.get("photo_settings") {
        Some(text) if !text.trim().is_empty() => {
            serde_json::from_str::<crate::photo::PhotoSettings>(text)
                .map(|s| s.sanitized())
                .unwrap_or_default()
        }
        _ => crate::photo::PhotoSettings::default(),
    };
    if reference_mode == "faithful" && candidates > 1 && photo_settings.variation <= 0.0 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Multiple Photo Material variants need Variation above 0, otherwise they are identical. Raise Variation or choose 1 variant.",
        ));
    }
    let params = JobParams {
        prompt,
        negative_prompt,
        mode,
        seed: seed as u64,
        candidates,
        steps,
        guidance,
        tileable,
        size: size as u32,
        render_size: size as u32,
        reference_mode,
        guide_prompt,
        guide_strength,
        palette_pattern: "none".to_string(),
        palette_scale: 1,
        palette_strength: 1.0,
        palette_colors: 0,
        has_reference: reference.is_some(),
        photo: photo_settings,
    };

    let job = state
        .inner
        .jobs
        .create(params, reference.as_ref())
        .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
    let public = job.public();
    let _ = state.inner.queue_tx.send(job.id.clone());
    Ok((StatusCode::ACCEPTED, Json(public)).into_response())
}

async fn job_reference(State(state): State<AppState>, AxPath(job_id): AxPath<String>) -> Response {
    let Some(job) = state.inner.jobs.get(&job_id) else {
        return api_error(StatusCode::NOT_FOUND, "Job not found.");
    };
    let path = job
        .output_dir(&state.inner.paths.output_dir)
        .join("reference.png");
    match fs::read(&path) {
        Ok(bytes) => png_response(bytes),
        Err(_) => api_error(
            StatusCode::NOT_FOUND,
            "Reference photo is not available for this job.",
        ),
    }
}

async fn download_job(State(state): State<AppState>, AxPath(job_id): AxPath<String>) -> Response {
    let Some(job) = state.inner.jobs.get(&job_id) else {
        return api_error(StatusCode::NOT_FOUND, "Job not found.");
    };
    if job.status != "complete" {
        return api_error(StatusCode::CONFLICT, "Job is not complete.");
    }
    match state.inner.jobs.build_download(&job_id) {
        Ok(path) => {
            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "material.zip".to_string());
            match fs::read(&path) {
                Ok(bytes) => attachment_response(bytes, "application/zip", &filename),
                Err(_) => api_error(StatusCode::NOT_FOUND, "Archive not found."),
            }
        }
        Err(err) => api_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

// ---------------------------------------------------------------------------
// PBR palette reduction
// ---------------------------------------------------------------------------

fn basecolor_path(cand_dir: &FsPath) -> PathBuf {
    cand_dir.join(BASECOLOR_FILE)
}

fn source_basecolor_path(cand_dir: &FsPath) -> PathBuf {
    cand_dir.join(SOURCE_DIR_NAME).join(BASECOLOR_FILE)
}

fn get_completed_candidate(
    state: &AppState,
    job_id: &str,
    index: usize,
) -> ApiResult<(Job, Value, PathBuf)> {
    let job = state
        .inner
        .jobs
        .get(job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    if job.status != "complete" {
        return Err(api_error(StatusCode::CONFLICT, "Job is not complete."));
    }
    let cand = job
        .candidates
        .get(index)
        .cloned()
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Candidate not found."))?;
    let folder = cand
        .get("folder")
        .and_then(|v| v.as_str())
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Candidate not found."))?;
    let cand_dir = state.inner.paths.output_dir.join(folder);
    Ok((job, cand, cand_dir))
}

fn load_rgb_or_404(path: &FsPath, detail: &'static str) -> ApiResult<RgbImage> {
    image::open(path)
        .map(|img| img.to_rgb8())
        .map_err(|_| api_error(StatusCode::NOT_FOUND, detail))
}

async fn palette_preview(
    State(state): State<AppState>,
    AxPath((job_id, index)): AxPath<(String, usize)>,
    request: Request,
) -> Response {
    let upload = match read_request_form(request, &state, "palette").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match palette_preview_inner(state, job_id, index, upload).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn palette_preview_inner(
    state: AppState,
    job_id: String,
    index: usize,
    upload: FormUpload,
) -> ApiResult<Response> {
    let (pattern, scale, strength) = validate_palette_fields(&upload.fields)?;
    let (_job, _cand, cand_dir) = get_completed_candidate(&state, &job_id, index)?;
    let colors = resolve_palette(&upload, &cand_dir.join("palette.png"))?;
    let source = source_basecolor_path(&cand_dir);
    let read_path = if source.is_file() {
        source
    } else {
        basecolor_path(&cand_dir)
    };
    let base = load_rgb_or_404(&read_path, "Base Color image is missing.")?;
    let processed = apply_palette(&base, &colors, &pattern, scale, strength)
        .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
    let bytes =
        encode_png_rgb(&processed).map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(png_response(bytes))
}

async fn palette_apply(
    State(state): State<AppState>,
    AxPath((job_id, index)): AxPath<(String, usize)>,
    request: Request,
) -> Response {
    let upload = match read_request_form(request, &state, "palette").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match palette_apply_inner(state, job_id, index, upload).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn palette_apply_inner(
    state: AppState,
    job_id: String,
    index: usize,
    upload: FormUpload,
) -> ApiResult<Response> {
    let (pattern, scale, strength) = validate_palette_fields(&upload.fields)?;
    let reset = bool_field(&upload.fields, "reset", false)?;
    let (_job, cand, cand_dir) = get_completed_candidate(&state, &job_id, index)?;
    let folder = cand
        .get("folder")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let base_path = basecolor_path(&cand_dir);
    let source_path = source_basecolor_path(&cand_dir);

    let (processed, palette_payload, palette_seconds) = if reset {
        if !source_path.is_file() {
            return Err(api_error(
                StatusCode::CONFLICT,
                "No original Base Color backup is available for this job.",
            ));
        }
        let img = load_rgb_or_404(&source_path, "Base Color image is missing.")?;
        (img, None, 0.0)
    } else {
        let colors = resolve_palette(&upload, &cand_dir.join("palette.png"))?;
        if !source_path.is_file() {
            if !base_path.is_file() {
                return Err(api_error(
                    StatusCode::NOT_FOUND,
                    "Base Color image is missing.",
                ));
            }
            if let Some(parent) = source_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            }
            let base_bytes = fs::read(&base_path)
                .map_err(|_| api_error(StatusCode::NOT_FOUND, "Base Color image is missing."))?;
            fs::write(&source_path, base_bytes)
                .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        let base = load_rgb_or_404(&source_path, "Base Color image is missing.")?;
        let started = Instant::now();
        let processed = apply_palette(&base, &colors, &pattern, scale, strength)
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
        let seconds = started.elapsed().as_secs_f64();
        (processed, Some(colors), seconds)
    };

    // Encode the new Base Color (and palette strip) before taking the store lock.
    let tmp_png = cand_dir.join(format!("{BASECOLOR_FILE}.tmp"));
    let png =
        encode_png_rgb(&processed).map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    fs::write(&tmp_png, png)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let version = epoch_millis();
    let seam = basecolor_seam(&processed);
    let palette_info = if let Some(colors) = &palette_payload {
        let info = json!({
            "colors": colors.len(),
            "pattern": pattern,
            "scale": scale,
            "strength": strength,
            "seconds": round3(palette_seconds),
            "url": format!("/outputs/{folder}/palette.png?v={version}"),
        });
        let pal_tmp = cand_dir.join("palette.png.tmp");
        let pal_bytes =
            palette_png_bytes(colors).map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
        fs::write(&pal_tmp, pal_bytes)
            .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        Some(info)
    } else {
        None
    };

    let mutation = state
        .inner
        .jobs
        .mutate_job(&job_id, |job| -> Result<(), String> {
            let cand_mut = job
                .candidates
                .get_mut(index)
                .ok_or_else(|| "Candidate not found.".to_string())?;
            replace_with_retry(&tmp_png, &base_path).map_err(|e| e.to_string())?;
            if let Some(maps) = cand_mut.get_mut("maps").and_then(|v| v.as_object_mut()) {
                maps.insert(
                    "basecolor".into(),
                    json!(format!("/outputs/{folder}/{BASECOLOR_FILE}?v={version}")),
                );
            }
            if let Some(seam_map) = cand_mut.get_mut("seam").and_then(|v| v.as_object_mut()) {
                seam_map.insert("basecolor".into(), seam.clone());
            }
            if reset {
                cand_mut["palette"] = Value::Null;
                if let Some(generator) = cand_mut
                    .get_mut("generator")
                    .and_then(|v| v.as_object_mut())
                {
                    generator.remove("palette");
                }
                let old_palette = cand_dir.join("palette.png");
                if old_palette.exists() {
                    let _ = fs::remove_file(&old_palette);
                }
            } else if let Some(info) = &palette_info {
                cand_mut["palette"] = info.clone();
                if let Some(generator) = cand_mut
                    .get_mut("generator")
                    .and_then(|v| v.as_object_mut())
                {
                    let mut gp = info.as_object().cloned().unwrap_or_default();
                    gp.remove("url");
                    generator.insert("palette".into(), Value::Object(gp));
                }
                replace_with_retry(
                    &cand_dir.join("palette.png.tmp"),
                    &cand_dir.join("palette.png"),
                )
                .map_err(|e| e.to_string())?;
            }
            Ok(())
        });
    match mutation {
        Some(Ok(())) => {}
        Some(Err(err)) => return Err(api_error(StatusCode::INTERNAL_SERVER_ERROR, err)),
        None => return Err(api_error(StatusCode::NOT_FOUND, "Job not found.")),
    }

    // Keep each candidate's material.json in sync, then rebuild manifest + ZIP.
    let job_after = state
        .inner
        .jobs
        .get(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    let cand_after = job_after
        .candidates
        .get(index)
        .cloned()
        .unwrap_or(Value::Null);
    let material_path = cand_dir.join("material.json");
    let mut material: Map<String, Value> = fs::read_to_string(&material_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    material.insert(
        "maps".into(),
        cand_after.get("maps").cloned().unwrap_or(Value::Null),
    );
    material.insert(
        "seam".into(),
        cand_after.get("seam").cloned().unwrap_or(Value::Null),
    );
    material.insert(
        "palette".into(),
        cand_after.get("palette").cloned().unwrap_or(Value::Null),
    );
    let material_text = serde_json::to_string_pretty(&Value::Object(material)).unwrap_or_default();
    write_text_retry(&material_path, &material_text)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state
        .inner
        .jobs
        .rebuild_archive(&job_id)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let public = state
        .inner
        .jobs
        .public_job(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    Ok(json_ok(public))
}

// ---------------------------------------------------------------------------
// PBR job queue / worker runner
// ---------------------------------------------------------------------------

async fn run_queue(mut rx: mpsc::UnboundedReceiver<String>, state: AppState) {
    while let Some(job_id) = rx.recv().await {
        run_job(&job_id, &state).await;
    }
}

async fn run_job(job_id: &str, state: &AppState) {
    let Some(job) = state.inner.jobs.get(job_id) else {
        return;
    };
    let started = Instant::now();
    let faithful = job.params.reference_mode == "faithful";
    let total = job.params.candidates.max(1);
    let initial_phase = if faithful {
        "Deriving PBR maps from photo"
    } else {
        "Preparing model"
    };
    state
        .inner
        .jobs
        .set_progress(job_id, Some("running"), initial_phase, 0.02, None);
    if faithful {
        run_photo_job(job_id, state, &job, started).await;
        return;
    }

    let job_dir = job.output_dir(&state.inner.paths.output_dir);
    let reference_path = if job.params.has_reference {
        Some(job_dir.join("reference.png").to_string_lossy().to_string())
    } else {
        None
    };
    let payload = json!({
        "op": "generate",
        "job_id": job_id,
        "job_dir": job_dir.to_string_lossy(),
        "params": job.params.to_json(),
        "reference_path": reference_path,
    });
    let (request_id, mut response_rx, mut events_rx) =
        match state.inner.worker.start_request(payload).await {
            Ok(v) => v,
            Err(err) => {
                state.inner.jobs.fail_job(job_id, &err);
                return;
            }
        };

    loop {
        tokio::select! {
            response = &mut response_rx => {
                match response {
                    Ok(Ok(value)) => match Worker::parse_response(value) {
                        Ok(_result) => {
                            if let Err(err) = state.inner.jobs.complete_job(job_id, started) {
                                state.inner.jobs.fail_job(job_id, &err);
                            }
                        }
                        Err(err) => state.inner.jobs.fail_job(job_id, &err),
                    },
                    Ok(Err(err)) => state.inner.jobs.fail_job(job_id, &err),
                    Err(_) => state.inner.jobs.fail_job(
                        job_id,
                        "The GPU worker stopped before the job completed.",
                    ),
                }
                break;
            }
            event = events_rx.recv() => {
                match event {
                    Ok(value) => {
                        if value.get("request_id").and_then(|v| v.as_str()) != Some(request_id.as_str()) {
                            continue;
                        }
                        match value.get("event").and_then(|v| v.as_str()) {
                            Some("progress") => {
                                let phase = value.get("phase").and_then(|v| v.as_str()).unwrap_or("Generating");
                                let progress = value.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                state.inner.jobs.set_progress(job_id, None, phase, progress, None);
                            }
                            Some("candidate") => {
                                if let Some(candidate) = value.get("candidate") {
                                    if let Some(folder) = candidate.get("folder").and_then(|v| v.as_str()) {
                                        let cand_dir = state.inner.paths.output_dir.join(folder);
                                        if let Err(err) = crate::material_export::ensure_native_backup(&cand_dir) {
                                            eprintln!("[native] {err}");
                                        }
                                    }
                                    let idx = candidate.get("index").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
                                    let progress = 0.05 + 0.9 * (idx as f64 / total as f64);
                                    state.inner.jobs.add_candidate(job_id, candidate.clone(), progress);
                                    state.inner.jobs.set_progress(
                                        job_id,
                                        None,
                                        &format!("Finished {idx}/{total}"),
                                        progress,
                                        None,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        state.inner.jobs.fail_job(job_id, "The GPU worker event stream closed.");
                        break;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Background Remover
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct EdgeQuery {
    #[serde(default)]
    erode: Option<String>,
    #[serde(default)]
    feather: Option<String>,
    #[serde(default)]
    dl: Option<String>,
}

fn parse_query_edges(query: &EdgeQuery) -> ApiResult<(i64, f64)> {
    let erode = parse_opt_i64(
        query.erode.as_ref(),
        0,
        "erode must be an integer number of pixels.",
    )?;
    let feather = parse_opt_f64(query.feather.as_ref(), 0.0, "feather must be a number.")?;
    let (erode, feather) =
        validate_edges(erode, feather).map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
    Ok((erode as i64, feather))
}

fn parse_form_edges(fields: &HashMap<String, String>) -> ApiResult<(i64, f64)> {
    let erode = parse_opt_i64(
        fields.get("erode"),
        0,
        "erode must be an integer number of pixels.",
    )?;
    let feather = parse_opt_f64(fields.get("feather"), 0.0, "feather must be a number.")?;
    let (erode, feather) =
        validate_edges(erode, feather).map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
    Ok((erode as i64, feather))
}

fn query_download(query: &EdgeQuery) -> ApiResult<bool> {
    match &query.dl {
        None => Ok(false),
        Some(text) => parse_bool_text(text)
            .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "dl must be a boolean.")),
    }
}

fn bg_not_found() -> Response {
    api_error(StatusCode::NOT_FOUND, "Result not found.")
}

fn bg_error_to_response(err: BgError, bad_request: bool) -> Response {
    match err {
        BgError::NotFound => bg_not_found(),
        BgError::Message(msg) => {
            if bad_request {
                api_error(StatusCode::BAD_REQUEST, msg)
            } else {
                api_error(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
        }
    }
}

async fn bg_status(State(state): State<AppState>) -> Response {
    let status = fetch_worker_status(&state).await;
    json_ok(status.get("bg").cloned().unwrap_or(Value::Null))
}

async fn bg_download_model(State(state): State<AppState>) -> Response {
    match state
        .inner
        .worker
        .request(json!({"op": "bg_download_model"}), 5000)
        .await
    {
        Ok(value) => json_ok(value),
        Err(err) => api_error(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

async fn bg_list_results(State(state): State<AppState>) -> Response {
    json_ok(Value::Array(state.inner.bg.list(40)))
}

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

async fn bg_remove(State(state): State<AppState>, request: Request) -> Response {
    let upload = match read_request_form(request, &state, "file").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match bg_remove_inner(state, upload).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn bg_remove_inner(state: AppState, upload: FormUpload) -> ApiResult<Response> {
    let Some(bytes) = upload.file_bytes else {
        return Err(api_error(StatusCode::BAD_REQUEST, "Upload an image first."));
    };
    if bytes.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Upload an image first."));
    }
    if bytes.len() > MAX_BG_UPLOAD_BYTES {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Image is too large (max 256 MB).",
        ));
    }
    let decoded = image::load_from_memory(&bytes).map_err(|_| {
        api_error(
            StatusCode::BAD_REQUEST,
            "Could not read that image. Upload a valid PNG, JPG, or WebP.",
        )
    })?;
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "The image has no pixels.",
        ));
    }
    if w.max(h) > BG_MAX_SIDE {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("Image is too large (max {BG_MAX_SIDE} px per side)."),
        ));
    }
    if !bg_model_present(&state.inner.paths.bg_model_dir) {
        return Err(api_error(
            StatusCode::CONFLICT,
            format!("{} is not downloaded yet. Download the model first.", crate::config::BG_MODEL_NAME),
        ));
    }
    let flattened = flatten_dynamic_rgb(&decoded);
    let (result_id, folder) = state
        .inner
        .bg
        .allocate()
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.message()))?;
    let staging = state
        .inner
        .paths
        .bg_output_dir
        .join(format!(".incoming-{result_id}.png"));
    let stage_bytes = match encode_png_rgb(&flattened) {
        Ok(b) => b,
        Err(err) => {
            let _ = fs::remove_dir_all(&folder);
            return Err(api_error(StatusCode::INTERNAL_SERVER_ERROR, err));
        }
    };
    if let Err(err) = fs::write(&staging, stage_bytes) {
        let _ = fs::remove_dir_all(&folder);
        return Err(api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            err.to_string(),
        ));
    }

    let payload = json!({
        "op": "bg_remove",
        "input_path": staging.to_string_lossy(),
        "out_dir": folder.to_string_lossy(),
    });
    let request_result = async {
        let (_id, rx, _events) = state.inner.worker.start_request(payload).await?;
        match tokio::time::timeout(Duration::from_secs(900), rx).await {
            Ok(Ok(Ok(value))) => Worker::parse_response(value),
            Ok(Ok(Err(err))) => Err(err),
            Ok(Err(_)) => Err("The GPU worker dropped the background-removal request.".to_string()),
            Err(_) => Err("Background removal timed out.".to_string()),
        }
    }
    .await;

    let worker_value = match request_result {
        Ok(value) => value,
        Err(err) => {
            let _ = fs::remove_file(&staging);
            let _ = fs::remove_dir_all(&folder);
            let msg = truncate_chars(&err, 300);
            if msg.contains("not downloaded yet") {
                return Err(api_error(StatusCode::CONFLICT, msg));
            }
            return Err(api_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Background removal failed: {msg}"),
            ));
        }
    };
    let seconds = worker_value
        .get("seconds")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let filename = upload.file_name.unwrap_or_else(|| "image.png".to_string());
    match state
        .inner
        .bg
        .finalize(&result_id, &folder, &filename, seconds)
    {
        Ok(meta) => Ok((StatusCode::CREATED, Json(meta)).into_response()),
        Err(err) => {
            let _ = fs::remove_dir_all(&folder);
            Err(bg_error_to_response(err, false))
        }
    }
}

async fn bg_get_result(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
) -> Response {
    match state.inner.bg.get(&result_id) {
        Ok(meta) => json_ok(meta),
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_delete_result(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
) -> Response {
    match state.inner.bg.delete(&result_id) {
        Ok(true) => json_ok(json!({"deleted": true, "id": result_id})),
        Ok(false) => bg_not_found(),
        Err(_) => bg_not_found(),
    }
}

async fn bg_original(State(state): State<AppState>, AxPath(result_id): AxPath<String>) -> Response {
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    match state.inner.bg.original_path(&result_id) {
        Ok(path) => match read_file_bytes(&path) {
            Ok(bytes) => png_response(bytes),
            Err(resp) => resp,
        },
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_thumb(State(state): State<AppState>, AxPath(result_id): AxPath<String>) -> Response {
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    match state.inner.bg.thumb_path(&result_id) {
        Ok(path) => match read_file_bytes(&path) {
            Ok(bytes) => png_response(bytes),
            Err(resp) => resp,
        },
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_cutout(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    Query(query): Query<EdgeQuery>,
) -> Response {
    let (erode, feather) = match parse_query_edges(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let dl = match query_download(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    match state.inner.bg.cutout_png(&result_id, erode, feather) {
        Ok((bytes, meta)) => {
            if dl {
                attachment_response(bytes, "image/png", &cutout_filename(Some(&meta.filename)))
            } else {
                png_response(bytes)
            }
        }
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_mask(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    Query(query): Query<EdgeQuery>,
) -> Response {
    let (erode, feather) = match parse_query_edges(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let dl = match query_download(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    match state.inner.bg.mask_png(&result_id, erode, feather) {
        Ok((bytes, meta)) => {
            if dl {
                attachment_response(bytes, "image/png", &mask_filename(Some(&meta.filename)))
            } else {
                png_response(bytes)
            }
        }
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_download(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    Query(query): Query<EdgeQuery>,
) -> Response {
    let (erode, feather) = match parse_query_edges(&query) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    match state.inner.bg.archive_zip(&result_id, erode, feather) {
        Ok((bytes, meta, _default_name)) => attachment_response(
            bytes,
            "application/zip",
            &zip_filename(Some(&meta.filename)),
        ),
        Err(err) => bg_error_to_response(err, false),
    }
}

async fn bg_palette_strip(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
) -> Response {
    if let Err(err) = state.inner.bg.get(&result_id) {
        return bg_error_to_response(err, false);
    }
    let path = match state.inner.bg.palette_png_path(&result_id) {
        Ok(path) => path,
        Err(err) => return bg_error_to_response(err, false),
    };
    if !path.is_file() {
        return api_error(
            StatusCode::NOT_FOUND,
            "No palette is applied to this result.",
        );
    }
    match read_file_bytes(&path) {
        Ok(bytes) => png_response(bytes),
        Err(resp) => resp,
    }
}

async fn bg_palette_preview(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    request: Request,
) -> Response {
    let upload = match read_request_form(request, &state, "palette").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match bg_palette_preview_inner(state, result_id, upload).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn bg_palette_preview_inner(
    state: AppState,
    result_id: String,
    upload: FormUpload,
) -> ApiResult<Response> {
    if let Err(err) = state.inner.bg.get(&result_id) {
        return Err(bg_error_to_response(err, false));
    }
    let (erode, feather) = parse_form_edges(&upload.fields)?;
    let (pattern, scale, strength) = validate_palette_fields(&upload.fields)?;
    let stored_path = state
        .inner
        .bg
        .palette_png_path(&result_id)
        .map_err(|e| bg_error_to_response(e, false))?;
    let colors = resolve_palette(&upload, &stored_path)?;
    match state.inner.bg.preview_palette_png(
        &result_id, &colors, &pattern, scale, strength, erode, feather,
    ) {
        Ok(bytes) => Ok(png_response(bytes)),
        Err(err) => Err(bg_error_to_response(err, true)),
    }
}

async fn bg_palette_apply(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    request: Request,
) -> Response {
    let upload = match read_request_form(request, &state, "palette").await {
        Ok(upload) => upload,
        Err(resp) => return resp,
    };
    match bg_palette_apply_inner(state, result_id, upload).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn bg_palette_apply_inner(
    state: AppState,
    result_id: String,
    upload: FormUpload,
) -> ApiResult<Response> {
    if let Err(err) = state.inner.bg.get(&result_id) {
        return Err(bg_error_to_response(err, false));
    }
    let reset = bool_field(&upload.fields, "reset", false)?;
    if reset {
        return match state.inner.bg.reset_palette(&result_id) {
            Ok(meta) => Ok(json_ok(meta)),
            Err(err) => Err(bg_error_to_response(err, false)),
        };
    }
    let (pattern, scale, strength) = validate_palette_fields(&upload.fields)?;
    let stored_path = state
        .inner
        .bg
        .palette_png_path(&result_id)
        .map_err(|e| bg_error_to_response(e, false))?;
    let colors = resolve_palette(&upload, &stored_path)?;
    match state
        .inner
        .bg
        .apply_palette(&result_id, &colors, &pattern, scale, strength)
    {
        Ok(meta) => Ok(json_ok(meta)),
        Err(err) => Err(bg_error_to_response(err, true)),
    }
}

// ---------------------------------------------------------------------------
// Native export / save dialogs and workspace projects (.crummy)
// ---------------------------------------------------------------------------

fn path_from_body(body: &Value) -> Option<PathBuf> {
    body.get("path")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn save_dialog_failed(message: impl Into<String>) -> Response {
    api_error(StatusCode::INTERNAL_SERVER_ERROR, message)
}

async fn export_pbr(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match export_pbr_inner(state, &body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn export_pbr_inner(state: AppState, body: &Value) -> ApiResult<Response> {
    let job_id = body
        .get("job_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "Missing job_id."))?;
    let job = state
        .inner
        .jobs
        .get(job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    if job.status != "complete" {
        return Err(api_error(StatusCode::CONFLICT, "Job is not complete."));
    }
    let zip_path = state
        .inner
        .jobs
        .build_download(job_id)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let default_name = zip_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "material.zip".to_string());
    let dest = match path_from_body(body) {
        Some(path) => path,
        None => {
            let d = default_name.clone();
            tokio::task::spawn_blocking(move || {
                projects::pick_save_path("Export material", &d, "ZIP archive", &["zip"])
            })
            .await
            .map_err(|e| save_dialog_failed(e.to_string()))?
            .ok_or_else(|| json_ok(json!({"saved": false, "cancelled": true})))?
        }
    };
    let src = zip_path.clone();
    let dst = dest.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(parent) = dst.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::copy(&src, &dst).map(|_| ()).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| save_dialog_failed(e.to_string()))?
    .map_err(|e| save_dialog_failed(e))?;
    Ok(json_ok(json!({
        "saved": true,
        "cancelled": false,
        "path": dest.to_string_lossy(),
        "filename": dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(default_name),
    })))
}

async fn export_bg(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match export_bg_inner(state, &body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn export_bg_inner(state: AppState, body: &Value) -> ApiResult<Response> {
    let result_id = body
        .get("result_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "Missing result_id."))?;
    let kind = body
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("cutout");
    let erode = body.get("erode").and_then(|v| v.as_i64()).unwrap_or(0);
    let feather = body.get("feather").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let (bytes, default_name, title, filter_name, exts): (Vec<u8>, String, &str, &str, &[&str]) =
        match kind {
            "cutout" => {
                let (bytes, meta) = state
                    .inner
                    .bg
                    .cutout_png(result_id, erode, feather)
                    .map_err(|e| bg_error_to_response(e, false))?;
                (
                    bytes,
                    cutout_filename(Some(&meta.filename)),
                    "Export cutout",
                    "PNG image",
                    &["png"],
                )
            }
            "mask" => {
                let (bytes, meta) = state
                    .inner
                    .bg
                    .mask_png(result_id, erode, feather)
                    .map_err(|e| bg_error_to_response(e, false))?;
                (
                    bytes,
                    mask_filename(Some(&meta.filename)),
                    "Export mask",
                    "PNG image",
                    &["png"],
                )
            }
            "zip" => {
                let (bytes, meta, _) = state
                    .inner
                    .bg
                    .archive_zip(result_id, erode, feather)
                    .map_err(|e| bg_error_to_response(e, false))?;
                (
                    bytes,
                    zip_filename(Some(&meta.filename)),
                    "Export cutout archive",
                    "ZIP archive",
                    &["zip"],
                )
            }
            _ => {
                return Err(api_error(
                    StatusCode::BAD_REQUEST,
                    "kind must be cutout, mask or zip.",
                ))
            }
        };
    let dest = match path_from_body(body) {
        Some(path) => path,
        None => {
            let d = default_name.clone();
            tokio::task::spawn_blocking(move || {
                projects::pick_save_path(title, &d, filter_name, exts)
            })
            .await
            .map_err(|e| save_dialog_failed(e.to_string()))?
            .ok_or_else(|| json_ok(json!({"saved": false, "cancelled": true})))?
        }
    };
    let dst = dest.clone();
    tokio::task::spawn_blocking(move || projects::write_bytes_atomic(&dst, &bytes))
        .await
        .map_err(|e| save_dialog_failed(e.to_string()))?
        .map_err(|e| save_dialog_failed(e))?;
    Ok(json_ok(json!({
        "saved": true,
        "cancelled": false,
        "path": dest.to_string_lossy(),
        "filename": dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(default_name),
    })))
}

fn project_busy_error() -> Response {
    api_error(
        StatusCode::CONFLICT,
        "Wait for the current generation job to finish before changing projects.",
    )
}

fn project_kind(body: &Value) -> ApiResult<String> {
    let kind = body.get("kind").and_then(|v| v.as_str()).unwrap_or("pbr");
    if kind != "pbr" && kind != "bg" {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Project kind must be 'pbr' or 'bg'.",
        ));
    }
    Ok(kind.to_string())
}

async fn project_save(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match project_save_inner(state, &body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn project_save_inner(state: AppState, body: &Value) -> ApiResult<Response> {
    if state.inner.jobs.any_busy() {
        return Err(project_busy_error());
    }
    let kind = project_kind(body)?;
    let default_title = body
        .get("default_name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(if kind == "bg" {
            "cutout-project"
        } else {
            "material-project"
        });
    let proposed = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let dest = match path_from_body(body) {
        Some(path) => {
            if path.extension().is_none() {
                path.with_extension("crummy")
            } else {
                path
            }
        }
        None => {
            let default_file = format!(
                "{}.crummy",
                crate::config::slugify(proposed.as_deref().unwrap_or(default_title), "project")
            );
            let d = default_file.clone();
            tokio::task::spawn_blocking(move || {
                projects::pick_save_path(
                    "Save CrummyMaterials project",
                    &d,
                    "CrummyMaterials project",
                    &["crummy"],
                )
            })
            .await
            .map_err(|e| save_dialog_failed(e.to_string()))?
            .ok_or_else(|| json_ok(json!({"saved": false, "cancelled": true})))?
        }
    };
    let name = dest
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .or(proposed)
        .unwrap_or_else(|| default_title.to_string());
    let paths = state.inner.paths.clone();
    let kind2 = kind.clone();
    let name2 = name.clone();
    let dst = dest.clone();
    tokio::task::spawn_blocking(move || {
        projects::save_project_archive(&paths, &kind2, &name2, &dst)
    })
    .await
    .map_err(|e| save_dialog_failed(e.to_string()))?
    .map_err(|e| save_dialog_failed(e))?;
    Ok(json_ok(json!({
        "saved": true,
        "cancelled": false,
        "project": {
            "kind": kind,
            "name": name,
            "path": dest.to_string_lossy(),
        }
    })))
}

async fn project_open(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match project_open_inner(state, &body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn project_open_inner(state: AppState, body: &Value) -> ApiResult<Response> {
    if state.inner.jobs.any_busy() {
        return Err(project_busy_error());
    }
    let source = match path_from_body(body) {
        Some(path) => path,
        None => tokio::task::spawn_blocking(projects::pick_open_project)
            .await
            .map_err(|e| save_dialog_failed(e.to_string()))?
            .ok_or_else(|| json_ok(json!({"opened": false, "cancelled": true})))?,
    };
    let paths = state.inner.paths.clone();
    let src = source.clone();
    let (kind, name) =
        tokio::task::spawn_blocking(move || projects::read_project_archive(&paths, &src))
            .await
            .map_err(|e| save_dialog_failed(e.to_string()))?
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?;
    if kind == "pbr" {
        state.inner.jobs.reload();
    }
    Ok(json_ok(json!({
        "opened": true,
        "cancelled": false,
        "project": {
            "kind": kind,
            "name": name,
            "path": source.to_string_lossy(),
        }
    })))
}

async fn project_new(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match project_new_inner(state, &body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn project_new_inner(state: AppState, body: &Value) -> ApiResult<Response> {
    if state.inner.jobs.any_busy() {
        return Err(project_busy_error());
    }
    let kind = project_kind(body)?;
    let paths = state.inner.paths.clone();
    let kind2 = kind.clone();
    tokio::task::spawn_blocking(move || projects::reset_workspace_cache(&paths, &kind2))
        .await
        .map_err(|e| save_dialog_failed(e.to_string()))?
        .map_err(|e| save_dialog_failed(e))?;
    if kind == "pbr" {
        state.inner.jobs.reload();
    }
    Ok(json_ok(json!({"ok": true, "kind": kind})))
}

// ---------------------------------------------------------------------------
// Photo Material: Rust-run seamless pipeline, previews and settings re-apply
// ---------------------------------------------------------------------------

fn references_dir(state: &AppState) -> PathBuf {
    state.inner.paths.cache_root.join("references")
}

fn valid_reference_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn load_staged_reference(state: &AppState, id: &str) -> ApiResult<RgbImage> {
    if !valid_reference_id(id) {
        return Err(api_error(StatusCode::BAD_REQUEST, "Invalid reference_id."));
    }
    let path = references_dir(state).join(format!("{id}.png"));
    image::open(&path)
        .map(|i| i.to_rgb8())
        .map_err(|_| api_error(StatusCode::NOT_FOUND, "Staged reference not found."))
}

fn photo_settings_from_body(body: &Value) -> crate::photo::PhotoSettings {
    body.get("settings")
        .cloned()
        .and_then(|v| serde_json::from_value::<crate::photo::PhotoSettings>(v).ok())
        .unwrap_or_default()
        .sanitized()
}

async fn stage_reference(State(state): State<AppState>, mut multipart: Multipart) -> Response {
    match stage_reference_inner(state, &mut multipart).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn stage_reference_inner(state: AppState, multipart: &mut Multipart) -> ApiResult<Response> {
    let upload = read_multipart(multipart, "file").await?;
    let Some(bytes) = upload.file_bytes else {
        return Err(api_error(StatusCode::BAD_REQUEST, "Upload an image first."));
    };
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err(api_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Reference image is too large (max 256 MB).",
        ));
    }
    let img = load_reference_rgb(&bytes).map_err(|_| {
        api_error(
            StatusCode::BAD_REQUEST,
            "Could not read the reference image. Upload a valid PNG, JPG, or WebP.",
        )
    })?;
    let dir = references_dir(&state);
    fs::create_dir_all(&dir)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut rnd = [0u8; 4];
    use rand::RngCore;
    rand::thread_rng().fill_bytes(&mut rnd);
    let id = format!(
        "{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        rnd.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let path = dir.join(format!("{id}.png"));
    crate::jobs::save_png_rgb_atomic(&path, &img)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(json_ok(
        json!({"id": id, "width": img.width(), "height": img.height()}),
    ))
}

async fn photo_preview(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match photo_preview_inner(state, body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn photo_preview_inner(state: AppState, body: Value) -> ApiResult<Response> {
    let id = body
        .get("reference_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let reference = load_staged_reference(&state, id)?;
    let settings = photo_settings_from_body(&body);
    let map = body
        .get("map")
        .and_then(|v| v.as_str())
        .unwrap_or("basecolor")
        .to_string();
    let size = body.get("size").and_then(|v| v.as_u64()).unwrap_or(512) as u32;
    let tile = body.get("tile").and_then(|v| v.as_u64()).unwrap_or(2) as u32;
    let info = tokio::task::spawn_blocking(move || {
        crate::photo::render_preview_info(&reference, &settings, &map, size, tile)
    })
    .await
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let mut response = png_response(info.png);
    let headers = response.headers_mut();
    let verdict = info
        .seam
        .get("verdict")
        .and_then(|v| v.as_str())
        .unwrap_or("check")
        .to_string();
    let ratio = info
        .seam
        .get("seam_ratio")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0);
    let ratio_low = info
        .seam
        .get("seam_ratio_low")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0);
    if let Ok(value) = HeaderValue::from_str(&verdict) {
        headers.insert("x-seam-verdict", value);
    }
    if let Ok(value) = HeaderValue::from_str(&format!("{ratio:.3}")) {
        headers.insert("x-seam-ratio", value);
    }
    if let Ok(value) = HeaderValue::from_str(&format!("{ratio_low:.3}")) {
        headers.insert("x-seam-ratio-low", value);
    }
    Ok(response)
}

async fn photo_auto_strength(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    match photo_auto_strength_inner(state, body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn photo_auto_strength_inner(state: AppState, body: Value) -> ApiResult<Response> {
    let id = body
        .get("reference_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let reference = load_staged_reference(&state, id)?;
    let settings = photo_settings_from_body(&body);
    let size = body.get("size").and_then(|v| v.as_u64()).unwrap_or(512) as u32;
    let result = tokio::task::spawn_blocking(move || {
        crate::photo::auto_strength(&reference, &settings, size)
    })
    .await
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(json_ok(result))
}

async fn photo_presets() -> Response {
    json_ok(json!({"presets": crate::photo::presets_json()}))
}

async fn run_photo_job(job_id: &str, state: &AppState, job: &Job, started: Instant) {
    let job_dir = job.output_dir(&state.inner.paths.output_dir);
    let reference = job_dir.join("reference.png");
    let base_seed = job.params.seed as u32;
    let size = job.params.size.max(64);
    let base_settings = job.params.photo.clone().sanitized();
    let total = job.params.candidates.clamp(1, 4) as usize;
    for index in 0..total {
        let variant_seed = base_seed.wrapping_add(index as u32);
        let mut requested = base_settings.clone();
        requested.seed = variant_seed;
        let effective = crate::photo::effective_settings(&requested, variant_seed);
        let cand_dir = job_dir.join(format!("{:02}_seed-{}", index + 1, variant_seed));
        let progress = 0.05 + 0.9 * ((index + 1) as f64 / total as f64);
        state.inner.jobs.set_progress(
            job_id,
            Some("running"),
            &format!("Deriving variant {}/{}", index + 1, total),
            progress - 0.02,
            None,
        );
        let job_id_owned = job_id.to_string();
        let ref_for_task = reference.clone();
        let cand_for_task = cand_dir.clone();
        let settings_for_task = requested.clone();
        let effective_for_task = effective.clone();
        let outcome = tokio::task::spawn_blocking(move || -> Result<Value, String> {
            let summary = crate::photo::rebuild_candidate(
                &ref_for_task,
                &cand_for_task,
                size,
                &effective_for_task,
                None,
            )?;
            let (candidate, material) = crate::photo::build_candidate_json(
                &job_id_owned,
                &cand_for_task,
                index,
                total,
                variant_seed,
                size,
                &settings_for_task,
                &effective_for_task,
                &summary,
                None,
            );
            let text = serde_json::to_string_pretty(&material).map_err(|e| e.to_string())?;
            fs::write(cand_for_task.join("material.json"), text).map_err(|e| e.to_string())?;
            Ok(candidate)
        })
        .await;
        match outcome {
            Ok(Ok(candidate)) => {
                state.inner.jobs.add_candidate(job_id, candidate, progress);
                state.inner.jobs.set_progress(
                    job_id,
                    Some("running"),
                    &format!("Derived variant {}/{}", index + 1, total),
                    progress,
                    None,
                );
            }
            Ok(Err(err)) => {
                state.inner.jobs.fail_job(job_id, &err);
                return;
            }
            Err(err) => {
                state.inner.jobs.fail_job(job_id, &err.to_string());
                return;
            }
        }
    }
    state
        .inner
        .jobs
        .set_progress(job_id, None, "Finished", 0.98, None);
    if let Err(err) = state.inner.jobs.complete_job(job_id, started) {
        state.inner.jobs.fail_job(job_id, &err);
    }
}

async fn reapply_photo_settings(
    State(state): State<AppState>,
    AxPath((job_id, index)): AxPath<(String, usize)>,
    Json(body): Json<Value>,
) -> Response {
    match reapply_photo_settings_inner(state, job_id, index, body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn reapply_photo_settings_inner(
    state: AppState,
    job_id: String,
    index: usize,
    body: Value,
) -> ApiResult<Response> {
    let (_job, cand, cand_dir) = get_completed_candidate(&state, &job_id, index)?;
    if state.inner.jobs.any_busy() {
        return Err(api_error(
            StatusCode::CONFLICT,
            "Wait for the current generation job to finish before re-applying settings.",
        ));
    }
    let _guard = state.inner.resize_lock.lock().await;
    let job = state
        .inner
        .jobs
        .get(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    let reference = job
        .output_dir(&state.inner.paths.output_dir)
        .join("reference.png");
    if !reference.is_file() {
        return Err(api_error(
            StatusCode::NOT_FOUND,
            "The stored reference photo is missing.",
        ));
    }
    let settings: crate::photo::PhotoSettings = photo_settings_from_body(&body);
    let effective = crate::photo::effective_settings(&settings, settings.seed);
    let target_size = cand.get("size").and_then(|v| v.as_u64()).unwrap_or(512) as u32;
    let palette = if cand.get("palette").map(|v| v.is_object()).unwrap_or(false)
        && cand_dir.join("palette.png").is_file()
    {
        crate::palette::read_palette_png(&cand_dir.join("palette.png"))
            .ok()
            .map(|colors| {
                let info = &cand["palette"];
                let pattern = info
                    .get("pattern")
                    .and_then(|v| v.as_str())
                    .unwrap_or("bayer8")
                    .to_string();
                let scale = info.get("scale").and_then(|v| v.as_i64()).unwrap_or(1);
                let strength = info.get("strength").and_then(|v| v.as_f64()).unwrap_or(1.0);
                (colors, pattern, scale, strength)
            })
    } else {
        None
    };
    let palette_for_job = palette.clone();
    let dir_for_job = cand_dir.clone();
    let settings_for_job = effective.clone();
    let summary = tokio::task::spawn_blocking(move || {
        crate::photo::rebuild_candidate(
            &reference,
            &dir_for_job,
            target_size,
            &settings_for_job,
            palette_for_job.as_ref(),
        )
    })
    .await
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let version = epoch_millis();
    let folder = cand
        .get("folder")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let maps_for_closure = json!({
        "basecolor": format!("/outputs/{folder}/{BASECOLOR_FILE}?v={version}"),
        "normal_opengl": format!("/outputs/{folder}/T_Material_Normal_OpenGL.png?v={version}"),
        "normal_directx": format!("/outputs/{folder}/T_Material_Normal_DirectX.png?v={version}"),
        "height": format!("/outputs/{folder}/T_Material_Height.png?v={version}"),
        "height_8bit": format!("/outputs/{folder}/T_Material_Height_8bit.png?v={version}"),
        "roughness": format!("/outputs/{folder}/T_Material_Roughness.png?v={version}"),
        "metallic": format!("/outputs/{folder}/T_Material_Metallic.png?v={version}"),
        "ao": format!("/outputs/{folder}/T_Material_AO.png?v={version}"),
        "orm": format!("/outputs/{folder}/T_Material_ORM.png?v={version}"),
    });
    let seam = summary.seam.clone();
    let normal_info = summary.normal.clone();
    let settings_json = settings.to_json();
    let effective_json = effective.to_json();
    let mutation = state
        .inner
        .jobs
        .mutate_job(&job_id, |job| -> Result<(), String> {
            let cand_mut = job
                .candidates
                .get_mut(index)
                .ok_or_else(|| "Candidate not found.".to_string())?;
            job.params.photo = settings.clone();
            cand_mut["seed"] = json!(settings.seed);
            cand_mut["maps"] = maps_for_closure.clone();
            cand_mut["seam"] = seam.clone();
            cand_mut["normal_convention"] = normal_info["convention"].clone();
            cand_mut["normal_confidence"] = normal_info["confidence"].clone();
            cand_mut["normal_corr_x"] = normal_info["corr_x"].clone();
            if cand_mut
                .get("palette")
                .map(|v| v.is_object())
                .unwrap_or(false)
            {
                if let Some(p) = cand_mut.get_mut("palette").and_then(|v| v.as_object_mut()) {
                    p.insert(
                        "url".into(),
                        json!(format!("/outputs/{folder}/palette.png?v={version}")),
                    );
                }
            }
            if let Some(g) = cand_mut
                .get_mut("generator")
                .and_then(|v| v.as_object_mut())
            {
                g.insert("photo".into(), settings_json.clone());
                g.insert("photo_effective".into(), effective_json.clone());
                g.insert("seed".into(), json!(settings.seed));
            }
            Ok(())
        });
    match mutation {
        Some(Ok(())) => {}
        Some(Err(err)) => return Err(api_error(StatusCode::INTERNAL_SERVER_ERROR, err)),
        None => return Err(api_error(StatusCode::NOT_FOUND, "Job not found.")),
    }
    let job_after = state
        .inner
        .jobs
        .get(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    let cand_after = job_after
        .candidates
        .get(index)
        .cloned()
        .unwrap_or(Value::Null);
    let material_path = cand_dir.join("material.json");
    let mut material: Map<String, Value> = fs::read_to_string(&material_path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    material.insert("maps".into(), cand_after["maps"].clone());
    material.insert("seam".into(), cand_after["seam"].clone());
    material.insert("palette".into(), cand_after["palette"].clone());
    material.insert("normal".into(), cand_after["normal"].clone());
    material.insert("photo".into(), settings_json);
    material.insert("photo_effective".into(), effective_json);
    material.insert("seed".into(), json!(settings.seed));
    let text = serde_json::to_string_pretty(&Value::Object(material)).unwrap_or_default();
    write_text_retry(&material_path, &text)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state
        .inner
        .jobs
        .rebuild_archive(&job_id)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let public = state
        .inner
        .jobs
        .public_job(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    Ok(json_ok(public))
}

// ---------------------------------------------------------------------------
// Live resize (PBR material + BG cutout)
// ---------------------------------------------------------------------------

async fn resize_candidate(
    State(state): State<AppState>,
    AxPath((job_id, index)): AxPath<(String, usize)>,
    Json(body): Json<Value>,
) -> Response {
    match resize_candidate_inner(state, job_id, index, body).await {
        Ok(resp) => resp,
        Err(resp) => resp,
    }
}

async fn resize_candidate_inner(
    state: AppState,
    job_id: String,
    index: usize,
    body: Value,
) -> ApiResult<Response> {
    let target = body.get("size").and_then(|v| v.as_i64()).unwrap_or(0);
    if !SUPPORTED_SIZES.iter().any(|s| *s as i64 == target) {
        let allowed = SUPPORTED_SIZES
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            format!("size must be one of: {allowed}."),
        ));
    }
    let target = target as u32;
    let (job, cand, cand_dir) = get_completed_candidate(&state, &job_id, index)?;
    let ao_strength = if job.params.reference_mode == "faithful" {
        cand.pointer("/generator/photo_effective/ao_strength")
            .and_then(|v| v.as_f64())
            .or_else(|| {
                cand.pointer("/generator/photo/ao_strength")
                    .and_then(|v| v.as_f64())
            })
            .map(|v| v as f32)
            .or(Some(job.params.photo.ao_strength as f32))
    } else {
        None
    };
    if state.inner.jobs.any_busy() {
        return Err(api_error(
            StatusCode::CONFLICT,
            "Wait for the current generation job to finish before resizing.",
        ));
    }
    let _guard = state.inner.resize_lock.lock().await;
    let native_size = cand
        .get("render_size")
        .and_then(|v| v.as_u64())
        .or_else(|| cand.get("size").and_then(|v| v.as_u64()))
        .unwrap_or(512) as u32;
    let palette = if cand.get("palette").map(|v| v.is_object()).unwrap_or(false)
        && cand_dir.join("palette.png").is_file()
    {
        crate::palette::read_palette_png(&cand_dir.join("palette.png"))
            .ok()
            .map(|colors| {
                let info = &cand["palette"];
                let pattern = info
                    .get("pattern")
                    .and_then(|v| v.as_str())
                    .unwrap_or("bayer8")
                    .to_string();
                let scale = info.get("scale").and_then(|v| v.as_i64()).unwrap_or(1);
                let strength = info.get("strength").and_then(|v| v.as_f64()).unwrap_or(1.0);
                (colors, pattern, scale, strength)
            })
    } else {
        None
    };
    let palette_for_job = palette.clone();
    let dir_for_job = cand_dir.clone();
    let summary = tokio::task::spawn_blocking(move || {
        crate::material_export::resize_material_candidate(
            &dir_for_job,
            target,
            native_size,
            palette_for_job.as_ref(),
            ao_strength,
        )
    })
    .await
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let version = epoch_millis();
    let folder = cand
        .get("folder")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let maps_for_closure = json!({
        "basecolor": format!("/outputs/{folder}/{BASECOLOR_FILE}?v={version}"),
        "normal_opengl": format!("/outputs/{folder}/T_Material_Normal_OpenGL.png?v={version}"),
        "normal_directx": format!("/outputs/{folder}/T_Material_Normal_DirectX.png?v={version}"),
        "height": format!("/outputs/{folder}/T_Material_Height.png?v={version}"),
        "height_8bit": format!("/outputs/{folder}/T_Material_Height_8bit.png?v={version}"),
        "roughness": format!("/outputs/{folder}/T_Material_Roughness.png?v={version}"),
        "metallic": format!("/outputs/{folder}/T_Material_Metallic.png?v={version}"),
        "ao": format!("/outputs/{folder}/T_Material_AO.png?v={version}"),
        "orm": format!("/outputs/{folder}/T_Material_ORM.png?v={version}"),
    });
    let seam = summary.seam.clone();
    let normal_info = summary.normal.clone();
    let resampled = target != native_size;
    let mode_value = if target < native_size {
        json!("down")
    } else if target > native_size {
        json!("up")
    } else {
        Value::Null
    };
    let mutation = state
        .inner
        .jobs
        .mutate_job(&job_id, |job| -> Result<(), String> {
            let cand_mut = job
                .candidates
                .get_mut(index)
                .ok_or_else(|| "Candidate not found.".to_string())?;
            cand_mut["maps"] = maps_for_closure.clone();
            cand_mut["seam"] = seam.clone();
            cand_mut["normal_convention"] = normal_info["convention"].clone();
            cand_mut["normal_confidence"] = normal_info["confidence"].clone();
            cand_mut["normal_corr_x"] = normal_info["corr_x"].clone();
            cand_mut["size"] = json!(target);
            cand_mut["render_size"] = json!(native_size);
            cand_mut["resampled"] = json!(resampled);
            cand_mut["resample_mode"] = mode_value.clone();
            if cand_mut
                .get("palette")
                .map(|v| v.is_object())
                .unwrap_or(false)
            {
                if let Some(p) = cand_mut.get_mut("palette").and_then(|v| v.as_object_mut()) {
                    p.insert(
                        "url".into(),
                        json!(format!("/outputs/{folder}/palette.png?v={version}")),
                    );
                }
            }
            if let Some(g) = cand_mut
                .get_mut("generator")
                .and_then(|v| v.as_object_mut())
            {
                g.insert("size".into(), json!(target));
                g.insert("resampled".into(), json!(resampled));
                g.insert("resample_mode".into(), mode_value.clone());
                if let Some(p) = g.get_mut("palette").and_then(|v| v.as_object_mut()) {
                    p.remove("url");
                }
            }
            Ok(())
        });
    match mutation {
        Some(Ok(())) => {}
        Some(Err(err)) => return Err(api_error(StatusCode::INTERNAL_SERVER_ERROR, err)),
        None => return Err(api_error(StatusCode::NOT_FOUND, "Job not found.")),
    }
    let job_after = state
        .inner
        .jobs
        .get(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    let cand_after = job_after
        .candidates
        .get(index)
        .cloned()
        .unwrap_or(Value::Null);
    let material_path = cand_dir.join("material.json");
    let mut material: Map<String, Value> = fs::read_to_string(&material_path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    material.insert("maps".into(), cand_after["maps"].clone());
    material.insert("seam".into(), cand_after["seam"].clone());
    material.insert("palette".into(), cand_after["palette"].clone());
    material.insert("normal".into(), cand_after["normal"].clone());
    material.insert("size".into(), cand_after["size"].clone());
    material.insert("render_size".into(), cand_after["render_size"].clone());
    material.insert("resampled".into(), cand_after["resampled"].clone());
    material.insert("resample_mode".into(), cand_after["resample_mode"].clone());
    let text = serde_json::to_string_pretty(&Value::Object(material)).unwrap_or_default();
    write_text_retry(&material_path, &text)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state
        .inner
        .jobs
        .rebuild_archive(&job_id)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let public = state
        .inner
        .jobs
        .public_job(&job_id)
        .ok_or_else(|| api_error(StatusCode::NOT_FOUND, "Job not found."))?;
    Ok(json_ok(public))
}

async fn resize_bg_result(
    State(state): State<AppState>,
    AxPath(result_id): AxPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let size = match body.get("size") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(n) if SUPPORTED_SIZES.iter().any(|s| *s as u64 == n) => Some(n as u32),
            Some(0) => None,
            _ => {
                let allowed = SUPPORTED_SIZES
                    .iter()
                    .map(|s| s.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return api_error(
                    StatusCode::BAD_REQUEST,
                    format!("size must be one of: {allowed}."),
                );
            }
        },
    };
    let _guard = state.inner.resize_lock.lock().await;
    match state.inner.bg.set_output_size(&result_id, size) {
        Ok(meta) => json_ok(meta),
        Err(err) => bg_error_to_response(err, false),
    }
}

// ---------------------------------------------------------------------------
// Auto-update bridge (desktop app only)
// ---------------------------------------------------------------------------

async fn updates_status(State(state): State<AppState>) -> Response {
    match &state.inner.updates {
        Some(handle) => json_ok(handle.status()),
        None => json_ok(crate::updates::unsupported_status()),
    }
}

async fn updates_check(State(state): State<AppState>) -> Response {
    let Some(handle) = &state.inner.updates else {
        return json_ok(crate::updates::unsupported_status());
    };
    let current = handle.status();
    let active = matches!(
        current.get("state").and_then(|v| v.as_str()),
        Some("checking" | "downloading" | "installing" | "restarting")
    );
    if !active {
        handle.set_status(json!({
            "state": "checking",
            "current_version": VERSION,
        }));
        if !handle.send("check") {
            handle.set_status(json!({
                "state": "error",
                "current_version": VERSION,
                "message": "The updater task is not running.",
            }));
        }
    }
    json_ok(handle.status())
}

async fn updates_install(State(state): State<AppState>) -> Response {
    let Some(handle) = &state.inner.updates else {
        return json_ok(crate::updates::unsupported_status());
    };
    let current = handle.status();
    if current.get("state").and_then(|v| v.as_str()) != Some("available") {
        return api_error(
            StatusCode::CONFLICT,
            current
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("No update is ready to install."),
        );
    }
    if !handle.send("install") {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "The updater task is not running.",
        );
    }
    json_ok(handle.status())
}

// ---------------------------------------------------------------------------
// Blender add-on
// ---------------------------------------------------------------------------

fn find_blender() -> Option<PathBuf> {
    if let Some(custom) = std::env::var("CRUMMY_BLENDER").ok().map(PathBuf::from) {
        if custom.is_file() {
            return Some(custom);
        }
    }
    #[cfg(windows)]
    {
        let bases = [
            std::env::var("ProgramFiles").ok().map(PathBuf::from),
            std::env::var("ProgramFiles(x86)").ok().map(PathBuf::from),
        ];
        for base in bases.into_iter().flatten() {
            let root = base.join("Blender Foundation");
            let mut candidates: Vec<PathBuf> = fs::read_dir(&root)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path().join("blender.exe"))
                .filter(|p| p.is_file())
                .collect();
            candidates.sort_by(|a, b| b.cmp(a));
            if let Some(found) = candidates.into_iter().next() {
                return Some(found);
            }
        }
    }
    #[cfg(not(windows))]
    {
        for candidate in [
            "/usr/bin/blender",
            "/usr/local/bin/blender",
            "/snap/bin/blender",
            "/var/lib/flatpak/exports/bin/org.blender.Blender",
        ] {
            let path = PathBuf::from(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let local = PathBuf::from(&home).join(".local/bin/blender");
            if local.is_file() {
                return Some(local);
            }
        }
        if let Ok(output) = std::process::Command::new("which").arg("blender").output() {
            if output.status.success() {
                let path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn open_in_file_manager(folder: &FsPath) {
    if std::env::var("CRUMMY_DISABLE_DIALOGS")
        .map(|v| v == "1")
        .unwrap_or(false)
    {
        return;
    }
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe")
            .arg(folder)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(folder).spawn();
    }
}

async fn blender_install(State(state): State<AppState>) -> Response {
    let filename = addon_filename(ADDON_VERSION);
    let folder = state.inner.paths.app_data.join("blender_addon");
    if let Err(err) = fs::create_dir_all(&folder) {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not create the add-on folder: {err}"),
        );
    }
    let zip_path = folder.join(&filename);
    if let Err(err) = fs::write(&zip_path, addon_zip_bytes()) {
        return api_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Could not write the add-on ZIP: {err}"),
        );
    }
    let folder_string = folder.to_string_lossy().to_string();
    if let Some(blender) = find_blender() {
        let mut command = tokio::process::Command::new(&blender);
        command
            .args([
                "--command",
                "extension",
                "install-file",
                "-r",
                "user_default",
                "--no-prefs",
            ])
            .arg(&zip_path);
        let output = tokio::time::timeout(Duration::from_secs(90), command.output()).await;
        match output {
            Ok(Ok(out)) if out.status.success() => {
                return json_ok(json!({
                    "installed": true,
                    "blender": blender.to_string_lossy(),
                    "folder": folder_string,
                    "zip": zip_path.to_string_lossy(),
                    "filename": filename,
                    "version": ADDON_VERSION,
                    "message": format!("CrummyMaterials {} installed in Blender. Open Blender and press N to open the CrummyMaterials tab.", ADDON_VERSION),
                }));
            }
            Ok(Ok(out)) => {
                open_in_file_manager(&folder);
                let detail = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                let detail: String = detail.trim().chars().take(300).collect();
                return json_ok(json!({
                    "installed": false,
                    "blender": blender.to_string_lossy(),
                    "folder": folder_string,
                    "zip": zip_path.to_string_lossy(),
                    "filename": filename,
                    "version": ADDON_VERSION,
                    "message": format!("Blender could not install the add-on automatically ({}). The add-on ZIP folder was opened; use Blender > Preferences > Get Extensions > Install from Disk.", if detail.is_empty() { "unknown error".to_string() } else { detail }),
                }));
            }
            Ok(Err(err)) => {
                open_in_file_manager(&folder);
                return json_ok(json!({
                    "installed": false,
                    "blender": blender.to_string_lossy(),
                    "folder": folder_string,
                    "zip": zip_path.to_string_lossy(),
                    "filename": filename,
                    "version": ADDON_VERSION,
                    "message": format!("Could not start Blender ({err}). The add-on ZIP folder was opened; install it from Blender > Preferences > Get Extensions > Install from Disk."),
                }));
            }
            Err(_) => {
                open_in_file_manager(&folder);
                return json_ok(json!({
                    "installed": false,
                    "blender": blender.to_string_lossy(),
                    "folder": folder_string,
                    "zip": zip_path.to_string_lossy(),
                    "filename": filename,
                    "version": ADDON_VERSION,
                    "message": "Blender took too long to install the add-on. The add-on ZIP folder was opened; install it from Blender > Preferences > Get Extensions > Install from Disk.",
                }));
            }
        }
    }
    open_in_file_manager(&folder);
    json_ok(json!({
        "installed": false,
        "blender": Value::Null,
        "folder": folder_string,
        "zip": zip_path.to_string_lossy(),
        "filename": filename,
        "version": ADDON_VERSION,
        "message": "Blender was not found automatically. The add-on ZIP folder was opened; install it from Blender > Preferences > Get Extensions > Install from Disk.",
    }))
}

async fn blender_addon_download() -> Response {
    let bytes = addon_zip_bytes().to_vec();
    attachment_response(bytes, "application/zip", &addon_filename(ADDON_VERSION))
}

// ---------------------------------------------------------------------------
// Router and server startup
// ---------------------------------------------------------------------------

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/static/{*path}", get(static_asset))
        .route("/outputs/{*path}", get(output_file))
        .route("/api/health", get(health))
        .route("/api/jobs", get(list_jobs).post(create_job))
        .route("/api/jobs/{job_id}", get(get_job))
        .route("/api/jobs/{job_id}/reference", get(job_reference))
        .route("/api/jobs/{job_id}/download", get(download_job))
        .route(
            "/api/jobs/{job_id}/candidates/{index}/palette-preview",
            post(palette_preview),
        )
        .route(
            "/api/jobs/{job_id}/candidates/{index}/palette",
            post(palette_apply),
        )
        .route("/api/bg/status", get(bg_status))
        .route("/api/bg/model/download", post(bg_download_model))
        .route("/api/bg/results", get(bg_list_results))
        .route("/api/bg/remove", post(bg_remove))
        .route(
            "/api/bg/results/{result_id}",
            get(bg_get_result).delete(bg_delete_result),
        )
        .route("/api/bg/results/{result_id}/original", get(bg_original))
        .route("/api/bg/results/{result_id}/thumb", get(bg_thumb))
        .route("/api/bg/results/{result_id}/cutout", get(bg_cutout))
        .route("/api/bg/results/{result_id}/mask", get(bg_mask))
        .route("/api/bg/results/{result_id}/download", get(bg_download))
        .route(
            "/api/bg/results/{result_id}/palette",
            get(bg_palette_strip).post(bg_palette_apply),
        )
        .route(
            "/api/bg/results/{result_id}/palette-preview",
            post(bg_palette_preview),
        )
        .route("/api/blender/addon.zip", get(blender_addon_download))
        .route("/api/blender/install", post(blender_install))
        .route("/api/export/pbr", post(export_pbr))
        .route("/api/export/bg", post(export_bg))
        .route("/api/projects/save", post(project_save))
        .route("/api/projects/open", post(project_open))
        .route("/api/projects/new", post(project_new))
        .route(
            "/api/jobs/{job_id}/candidates/{index}/resize",
            post(resize_candidate),
        )
        .route("/api/bg/results/{result_id}/resize", post(resize_bg_result))
        .route("/api/reference", post(stage_reference))
        .route("/api/photo/preview", post(photo_preview))
        .route("/api/photo/auto-strength", post(photo_auto_strength))
        .route("/api/photo/presets", get(photo_presets))
        .route(
            "/api/jobs/{job_id}/candidates/{index}/photo-settings",
            post(reapply_photo_settings),
        )
        .route("/api/updates/status", get(updates_status))
        .route("/api/updates/check", post(updates_check))
        .route("/api/updates/install", post(updates_install))
        .fallback(fallback)
        .layer(DefaultBodyLimit::max(300 * 1024 * 1024))
        .layer(middleware::from_fn(no_store))
        .with_state(state)
}

/// Bind the first free localhost port in `start..start+count`.
pub async fn bind_first_available(start: u16, count: u16) -> std::io::Result<(TcpListener, u16)> {
    let mut last_err = None;
    for offset in 0..count {
        let port = start.saturating_add(offset);
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        match TcpListener::bind(addr).await {
            Ok(listener) => return Ok((listener, port)),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::AddrInUse, "no free port")))
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

/// Serve the API on an existing listener until Ctrl+C. Ephemeral session
/// cache is cleared when the server exits.
pub async fn serve_listener(
    listener: TcpListener,
    paths: crate::config::Paths,
) -> Result<(), String> {
    let cleanup_paths = paths.clone();
    let state = AppState::new(paths).await;
    let result = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| e.to_string());
    projects::cleanup_cache(&cleanup_paths);
    result
}

/// CLI entry point: bind a fixed port, optionally open the default browser.
pub async fn run_cli(
    paths: crate::config::Paths,
    port: u16,
    open_browser: bool,
) -> Result<(), String> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Could not bind http://127.0.0.1:{port}: {e}"))?;
    let actual_port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    if !open_browser {
        return serve_listener(listener, paths).await;
    }
    let cleanup_paths = paths.clone();
    let state = AppState::new(paths).await;
    let url = format!("http://127.0.0.1:{actual_port}/");
    println!("Starting CrummyMaterials at http://127.0.0.1:{actual_port} (Ctrl+C to stop)");
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", &url])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&url).spawn();
    }
    let result = axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| e.to_string());
    projects::cleanup_cache(&cleanup_paths);
    result
}

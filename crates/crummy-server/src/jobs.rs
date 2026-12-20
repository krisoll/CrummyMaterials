//! PBR job storage, manifests, archives and history loading.
//!
//! The on-disk layout is compatible with the Python reference server, so
//! existing `outputs/` folders appear in the Rust app and the Blender add-on.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;
use image::RgbImage;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::config::{
    slugify, utc_now, APP_NAME, DEFAULT_GUIDE_STRENGTH, DEFAULT_NEGATIVE_PROMPT, DEFAULT_SIZE,
    MODEL_README_URL, MODEL_REPO_ID, MODEL_REVISION, VERSION,
};
use crate::palette::encode_png_rgb;

pub fn replace_with_retry(tmp: &Path, path: &Path) -> io::Result<()> {
    for attempt in 0..6 {
        match fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                if attempt == 5 {
                    // Fall back to an in-place write so finished work is not lost
                    // to transient SMB/indexer locks on Windows shares.
                    let data = fs::read(tmp)?;
                    fs::write(path, &data)?;
                    let _ = fs::remove_file(tmp);
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(120 * (attempt + 1) as u64));
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Write a text file atomically, with retries for transient Windows/SMB locks.
pub fn write_text_retry(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path.with_file_name(format!("{file_name}.tmp"));
    for attempt in 0..6 {
        if let Err(err) = fs::write(&tmp, text.as_bytes()).and_then(|_| fs::rename(&tmp, path)) {
            if err.kind() == io::ErrorKind::PermissionDenied {
                if attempt == 5 {
                    fs::write(path, text.as_bytes())?;
                    let _ = fs::remove_file(&tmp);
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(120 * (attempt + 1) as u64));
            } else {
                return Err(err);
            }
        } else {
            return Ok(());
        }
    }
    Ok(())
}

pub fn save_png_rgb_atomic(path: &Path, image: &RgbImage) -> Result<(), String> {
    let data = encode_png_rgb(image)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "image.png".to_string());
    let tmp = path.with_file_name(format!("{file_name}.tmp"));
    fs::write(&tmp, data).map_err(|e| e.to_string())?;
    replace_with_retry(&tmp, path).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobParams {
    #[serde(default)]
    pub prompt: String,
    #[serde(default = "default_negative_prompt")]
    pub negative_prompt: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub seed: u64,
    #[serde(default = "default_candidates")]
    pub candidates: i64,
    #[serde(default = "default_steps")]
    pub steps: i64,
    #[serde(default = "default_guidance")]
    pub guidance: f64,
    #[serde(default = "default_true")]
    pub tileable: bool,
    #[serde(default = "default_size")]
    pub size: u32,
    #[serde(default = "default_render_size")]
    pub render_size: u32,
    #[serde(default = "default_reference_mode")]
    pub reference_mode: String,
    #[serde(default)]
    pub guide_prompt: String,
    #[serde(default = "default_guide_strength")]
    pub guide_strength: f64,
    #[serde(default = "default_palette_pattern")]
    pub palette_pattern: String,
    #[serde(default = "default_one")]
    pub palette_scale: i64,
    #[serde(default = "default_palette_strength")]
    pub palette_strength: f64,
    #[serde(default)]
    pub palette_colors: i64,
    #[serde(default)]
    pub has_reference: bool,
    #[serde(default)]
    pub photo: crate::photo::PhotoSettings,
}

fn default_negative_prompt() -> String {
    DEFAULT_NEGATIVE_PROMPT.to_string()
}
fn default_mode() -> String {
    "lcm".to_string()
}
fn default_candidates() -> i64 {
    4
}
fn default_steps() -> i64 {
    4
}
fn default_guidance() -> f64 {
    7.5
}
fn default_true() -> bool {
    true
}
fn default_size() -> u32 {
    DEFAULT_SIZE
}
fn default_render_size() -> u32 {
    512
}
fn default_reference_mode() -> String {
    "ai".to_string()
}
fn default_guide_strength() -> f64 {
    DEFAULT_GUIDE_STRENGTH
}
fn default_palette_pattern() -> String {
    "none".to_string()
}
fn default_one() -> i64 {
    1
}
fn default_palette_strength() -> f64 {
    1.0
}

impl Default for JobParams {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            negative_prompt: default_negative_prompt(),
            mode: default_mode(),
            seed: 0,
            candidates: default_candidates(),
            steps: default_steps(),
            guidance: default_guidance(),
            tileable: true,
            size: default_size(),
            render_size: default_render_size(),
            reference_mode: default_reference_mode(),
            guide_prompt: String::new(),
            guide_strength: default_guide_strength(),
            palette_pattern: default_palette_pattern(),
            palette_scale: 1,
            palette_strength: 1.0,
            palette_colors: 0,
            has_reference: false,
            photo: crate::photo::PhotoSettings::default(),
        }
    }
}

impl JobParams {
    pub fn to_json(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({}))
    }
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: String,
    pub params: JobParams,
    pub folder: String,
    pub status: String,
    pub phase: String,
    pub progress: f64,
    pub created_at: String,
    pub updated_at: String,
    pub candidates: Vec<Value>,
    pub error: Option<String>,
    pub zip_name: Option<String>,
    pub total_seconds: Option<f64>,
}

impl Job {
    pub fn output_dir(&self, output_root: &Path) -> PathBuf {
        output_root.join(&self.folder)
    }

    pub fn download_url(&self) -> Option<String> {
        if self.status == "complete" {
            if let Some(zip) = &self.zip_name {
                if !zip.is_empty() {
                    return Some(format!("/api/jobs/{}/download", self.id));
                }
            }
        }
        None
    }

    pub fn public(&self) -> Value {
        json!({
            "id": self.id,
            "status": self.status,
            "phase": self.phase,
            "progress": (self.progress * 10000.0).round() / 10000.0,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "params": self.params.to_json(),
            "candidates": self.candidates,
            "error": self.error,
            "download_url": self.download_url(),
            "output_folder": self.folder,
        })
    }

    pub fn manifest(&self) -> Value {
        let mut map = Map::new();
        map.insert("app".into(), json!(APP_NAME));
        map.insert("app_version".into(), json!(VERSION));
        map.insert("job_id".into(), json!(self.id));
        map.insert("status".into(), json!(self.status));
        map.insert("params".into(), self.params.to_json());
        map.insert("created_at".into(), json!(self.created_at));
        map.insert("updated_at".into(), json!(self.updated_at));
        map.insert("candidates".into(), json!(self.candidates));
        map.insert("error".into(), json!(self.error));
        map.insert("zip_name".into(), json!(self.zip_name));
        map.insert("download_url".into(), json!(self.download_url()));
        map.insert(
            "model".into(),
            json!({
                "repo_id": MODEL_REPO_ID,
                "revision": MODEL_REVISION,
                "model_card": MODEL_README_URL,
                "license_note": "StableMaterials is tagged OpenRAIL on Hugging Face. Review the model card before use.",
            }),
        );
        Value::Object(map)
    }
}

pub fn zip_name_for(job: &Job) -> String {
    format!(
        "crummy-materials-{}-{}.zip",
        slugify(&job.params.prompt, &job.id),
        job.id
    )
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            let dir_name = entry.file_name().to_string_lossy().to_string();
            if dir_name == crate::config::SOURCE_DIR_NAME
                || dir_name == crate::material_export::NATIVE_DIR
            {
                continue;
            }
            collect_files(&path, out)?;
        } else if file_type.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
}

fn build_zip_for_job(output_root: &Path, job: &Job, zip_name: &str) -> io::Result<PathBuf> {
    let job_dir = job.output_dir(output_root);
    let zip_path = job_dir.join(zip_name);
    let tmp_path = job_dir.join(format!("{zip_name}.tmp"));
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }
    let model_notice = format!(
        "CrummyMaterials material export\n==========================\n\nModel: {MODEL_REPO_ID}\nRevision: {MODEL_REVISION}\nModel card: {MODEL_README_URL}\n\nStableMaterials is tagged OpenRAIL on Hugging Face. Review its model card\nand license before using the model or its outputs. The model weights are not\nincluded in this archive.\n"
    );
    let mut zip = ZipWriter::new(File::create(&tmp_path)?);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zip.start_file("MODEL_NOTICE.txt", options)?;
    zip.write_all(model_notice.as_bytes())?;

    let mut files: Vec<PathBuf> = Vec::new();
    collect_files(&job_dir, &mut files)?;
    files.sort();

    for path in files {
        if path == zip_path || path == tmp_path {
            continue;
        }
        let rel = path
            .strip_prefix(&job_dir)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel == "manifest.json" {
            let mut data = job.manifest();
            data["zip_name"] = json!(zip_name);
            zip.start_file("material_manifest.json", options)?;
            zip.write_all(pretty(&data).as_bytes())?;
            continue;
        }
        // Skip stray temp files at the job root.
        if rel.ends_with(".zip.tmp") || rel.ends_with(".tmp") {
            continue;
        }
        zip.start_file(rel, options)?;
        zip.write_all(&fs::read(&path)?)?;
    }
    let zip_file = zip.finish()?;
    drop(zip_file);
    replace_with_retry(&tmp_path, &zip_path)?;
    Ok(zip_path)
}

pub struct JobStore {
    pub output_dir: PathBuf,
    jobs: Mutex<HashMap<String, Job>>,
}

impl JobStore {
    pub fn load(output_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&output_dir);
        let mut jobs: HashMap<String, Job> = HashMap::new();
        let mut manifests: Vec<(SystemTime, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&output_dir) {
            for entry in entries.flatten() {
                let manifest = entry.path().join("manifest.json");
                if manifest.is_file() {
                    let mtime = manifest
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(SystemTime::UNIX_EPOCH);
                    manifests.push((mtime, manifest));
                }
            }
        }
        manifests.sort_by(|a, b| b.0.cmp(&a.0));
        manifests.truncate(50);

        for (_, manifest_path) in manifests {
            let Ok(text) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(data) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(job_id) = data
                .get("job_id")
                .and_then(|v| v.as_str())
                .map(String::from)
            else {
                continue;
            };
            let params: JobParams = match data.get("params") {
                Some(v) => match serde_json::from_value::<JobParams>(v.clone()) {
                    Ok(p) => p,
                    Err(_) => continue,
                },
                None => continue,
            };
            let raw_status = data
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("complete");
            let complete = raw_status == "complete";
            let mut job = Job {
                id: job_id.clone(),
                params,
                folder: job_id.clone(),
                status: if complete {
                    "complete".into()
                } else {
                    "error".into()
                },
                phase: if complete {
                    "Complete".into()
                } else {
                    "Interrupted".into()
                },
                progress: if complete { 1.0 } else { 0.0 },
                created_at: data
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .unwrap_or_else(utc_now),
                updated_at: data
                    .get("updated_at")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .unwrap_or_else(utc_now),
                candidates: data
                    .get("candidates")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default(),
                error: data.get("error").and_then(|v| v.as_str()).map(String::from),
                zip_name: data
                    .get("zip_name")
                    .and_then(|v| v.as_str())
                    .map(String::from),
                total_seconds: data.get("total_seconds").and_then(|v| v.as_f64()),
            };
            if complete {
                let zip_exists = job
                    .zip_name
                    .as_ref()
                    .map(|name| !name.is_empty() && output_dir.join(&job_id).join(name).is_file())
                    .unwrap_or(false);
                if !zip_exists {
                    let zip_name = zip_name_for(&job);
                    if let Ok(zip_path) = build_zip_for_job(&output_dir, &job, &zip_name) {
                        if let Some(name) = zip_path.file_name() {
                            job.zip_name = Some(name.to_string_lossy().to_string());
                        }
                    }
                }
            }
            jobs.insert(job.id.clone(), job);
        }

        Self {
            output_dir,
            jobs: Mutex::new(jobs),
        }
    }

    fn manifest_now(&self, job: &mut Job) -> Value {
        job.updated_at = utc_now();
        let mut data = job.manifest();
        if let Some(seconds) = job.total_seconds {
            data["total_seconds"] = json!(seconds);
        }
        data
    }

    fn write_manifest(&self, job: &mut Job) -> io::Result<()> {
        let data = self.manifest_now(job);
        let dir = job.output_dir(&self.output_dir);
        fs::create_dir_all(&dir)?;
        write_text_retry(&dir.join("manifest.json"), &pretty(&data))
    }

    pub fn create(&self, params: JobParams, reference: Option<&RgbImage>) -> Result<Job, String> {
        let _ = fs::create_dir_all(&self.output_dir);
        let mut jobs = self
            .jobs
            .lock()
            .map_err(|_| "Job store lock failed.".to_string())?;
        let mut job_id = String::new();
        let mut job_dir = PathBuf::new();
        for _ in 0..50 {
            let now = Local::now();
            let mut bytes = [0u8; 3];
            rand::thread_rng().fill_bytes(&mut bytes);
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            let candidate = format!("{}-{hex}", now.format("%Y%m%d-%H%M%S"));
            if jobs.contains_key(&candidate) {
                continue;
            }
            let dir = self.output_dir.join(&candidate);
            match fs::create_dir(&dir) {
                Ok(()) => {
                    job_id = candidate;
                    job_dir = dir;
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err.to_string()),
            }
        }
        if job_id.is_empty() {
            return Err("Could not allocate a job folder.".to_string());
        }

        let mut params = params;
        params.has_reference = reference.is_some();
        if let Some(img) = reference {
            save_png_rgb_atomic(&job_dir.join("reference.png"), img)?;
        }
        let _ = fs::write(job_dir.join("request.json"), pretty(&params.to_json()));
        let now = utc_now();
        let mut job = Job {
            id: job_id.clone(),
            params,
            folder: job_id.clone(),
            status: "queued".into(),
            phase: "Queued".into(),
            progress: 0.0,
            created_at: now.clone(),
            updated_at: now,
            candidates: Vec::new(),
            error: None,
            zip_name: None,
            total_seconds: None,
        };
        self.write_manifest(&mut job).map_err(|e| e.to_string())?;
        jobs.insert(job_id, job.clone());
        Ok(job)
    }

    /// Re-read job history from disk (used after opening/creating a project).
    pub fn reload(&self) {
        let fresh = Self::load(self.output_dir.clone());
        if let Ok(mut guard) = self.jobs.lock() {
            if let Ok(map) = fresh.jobs.into_inner() {
                *guard = map;
            }
        }
    }

    pub fn get(&self, job_id: &str) -> Option<Job> {
        self.jobs.lock().ok()?.get(job_id).cloned()
    }

    pub fn public_job(&self, job_id: &str) -> Option<Value> {
        self.get(job_id).map(|j| j.public())
    }

    pub fn list_public(&self, limit: usize) -> Vec<Value> {
        let Ok(jobs) = self.jobs.lock() else {
            return Vec::new();
        };
        let mut values: Vec<&Job> = jobs.values().collect();
        values.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        values.into_iter().take(limit).map(|j| j.public()).collect()
    }

    pub fn any_busy(&self) -> bool {
        let Ok(jobs) = self.jobs.lock() else {
            return false;
        };
        jobs.values()
            .any(|j| j.status == "queued" || j.status == "running")
    }

    pub fn set_progress(
        &self,
        job_id: &str,
        status: Option<&str>,
        phase: &str,
        progress: f64,
        error: Option<String>,
    ) {
        let Ok(mut jobs) = self.jobs.lock() else {
            return;
        };
        let Some(job) = jobs.get_mut(job_id) else {
            return;
        };
        if let Some(s) = status {
            job.status = s.to_string();
        }
        job.phase = phase.to_string();
        job.progress = progress;
        if let Some(err) = error {
            job.error = Some(err);
        }
        let data = self.manifest_now(job);
        let dir = job.output_dir(&self.output_dir);
        let _ = write_text_retry(&dir.join("manifest.json"), &pretty(&data));
    }

    pub fn add_candidate(&self, job_id: &str, candidate: Value, progress: f64) -> Option<usize> {
        let mut jobs = self.jobs.lock().ok()?;
        let job = jobs.get_mut(job_id)?;
        job.candidates.push(candidate);
        let count = job.candidates.len();
        job.progress = progress;
        let data = self.manifest_now(job);
        let dir = job.output_dir(&self.output_dir);
        let _ = write_text_retry(&dir.join("manifest.json"), &pretty(&data));
        Some(count)
    }

    pub fn complete_job(&self, job_id: &str, started: Instant) -> Result<(), String> {
        {
            let mut jobs = self.jobs.lock().map_err(|_| "lock failed".to_string())?;
            let job = jobs.get_mut(job_id).ok_or("Job not found")?;
            let zip_name = zip_name_for(job);
            job.status = "complete".into();
            job.phase = "Complete".into();
            job.progress = 1.0;
            job.error = None;
            job.zip_name = Some(zip_name);
            self.write_manifest(job).map_err(|e| e.to_string())?;
            let _ = build_zip_for_job(&self.output_dir, job, job.zip_name.as_deref().unwrap_or(""));
        }
        // Final manifest with total_seconds, matching the Python reference.
        let mut jobs = self.jobs.lock().map_err(|_| "lock failed".to_string())?;
        let job = jobs.get_mut(job_id).ok_or("Job not found")?;
        job.total_seconds = Some(started.elapsed().as_secs_f64());
        self.write_manifest(job).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn fail_job(&self, job_id: &str, error: &str) {
        self.set_progress(
            job_id,
            Some("error"),
            "Failed",
            0.0,
            Some(error.to_string()),
        );
    }

    /// Build (or reuse) the archive for a completed job and return its path.
    pub fn build_download(&self, job_id: &str) -> Result<PathBuf, String> {
        let mut jobs = self.jobs.lock().map_err(|_| "lock failed".to_string())?;
        let job = jobs.get_mut(job_id).ok_or("Job not found")?;
        if let Some(name) = &job.zip_name {
            let path = job.output_dir(&self.output_dir).join(name);
            if !name.is_empty() && path.is_file() {
                return Ok(path);
            }
        }
        let zip_name = zip_name_for(job);
        let path =
            build_zip_for_job(&self.output_dir, job, &zip_name).map_err(|e| e.to_string())?;
        job.zip_name = Some(zip_name);
        self.write_manifest(job).map_err(|e| e.to_string())?;
        Ok(path)
    }

    /// Rewrite manifests and the archive after post-generation edits.
    pub fn rebuild_archive(&self, job_id: &str) -> Result<(), String> {
        let mut jobs = self.jobs.lock().map_err(|_| "lock failed".to_string())?;
        let job = jobs.get_mut(job_id).ok_or("Job not found")?;
        self.write_manifest(job).map_err(|e| e.to_string())?;
        let zip_name = zip_name_for(job);
        let _ = build_zip_for_job(&self.output_dir, job, &zip_name).map_err(|e| e.to_string())?;
        job.zip_name = Some(zip_name);
        self.write_manifest(job).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Run a mutation while holding the store lock, then write the manifest.
    /// Used by palette apply/reset.
    pub fn mutate_job<R>(&self, job_id: &str, f: impl FnOnce(&mut Job) -> R) -> Option<R> {
        let mut jobs = self.jobs.lock().ok()?;
        let job = jobs.get_mut(job_id)?;
        let result = f(job);
        let data = self.manifest_now(job);
        let dir = job.output_dir(&self.output_dir);
        let _ = write_text_retry(&dir.join("manifest.json"), &pretty(&data));
        Some(result)
    }
}

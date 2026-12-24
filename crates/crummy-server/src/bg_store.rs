//! Result storage, non-destructive edge refinement and palette reduction for
//! the Background Remover. Mirrors `app/bg_store.py`.

use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use image::imageops::FilterType;
use image::{GrayImage, RgbImage, Rgba, RgbaImage};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::config::{validate_edges, THUMB_SIZE};
use crate::jobs::{replace_with_retry, write_text_retry};
use crate::palette::{
    apply_palette as reduce_to_palette, encode_png_gray, encode_png_rgb, encode_png_rgba,
    normalize_palette, palette_png_bytes, read_palette_png, RgbColor, PATTERNS,
};

#[derive(Debug)]
pub enum BgError {
    NotFound,
    Message(String),
}

impl BgError {
    pub fn message(self) -> String {
        match self {
            BgError::NotFound => "Result not found.".to_string(),
            BgError::Message(m) => m,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaletteInfo {
    pub colors: usize,
    pub pattern: String,
    pub scale: i64,
    pub strength: f64,
    pub seconds: f64,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BgMeta {
    pub id: String,
    pub filename: String,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub output_size: Option<u32>,
    pub seconds: f64,
    pub model: String,
    pub created_at: String,
    #[serde(default)]
    pub palette: Option<PaletteInfo>,
    pub thumb_version: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl BgMeta {
    pub fn public(&self) -> Value {
        let rid = &self.id;
        let mut thumb_url = format!("/api/bg/results/{rid}/thumb");
        if !self.thumb_version.is_empty() {
            thumb_url.push_str(&format!("?v={}", self.thumb_version));
        }
        let mut map = match serde_json::to_value(self) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        };
        // The flattened extras were merged in; rebuild explicitly so the URL
        // fields stay at the end and `palette` is always present.
        map.remove("extra");
        let (ow, oh) = effective_dims(self.width, self.height, self.output_size);
        map.insert("output_width".into(), json!(ow));
        map.insert("output_height".into(), json!(oh));
        map.insert("palette".into(), json!(self.palette));
        map.insert(
            "urls".into(),
            json!({
                "original": format!("/api/bg/results/{rid}/original"),
                "cutout": format!("/api/bg/results/{rid}/cutout"),
                "mask": format!("/api/bg/results/{rid}/mask"),
                "thumb": thumb_url,
                "download": format!("/api/bg/results/{rid}/download"),
                "palette": format!("/api/bg/results/{rid}/palette"),
            }),
        );
        Value::Object(map)
    }
}

pub fn effective_dims(width: u32, height: u32, output_size: Option<u32>) -> (u32, u32) {
    let Some(max_side) = output_size else {
        return (width, height);
    };
    let longest = width.max(height).max(1);
    if longest == max_side {
        return (width, height);
    }
    let scale = max_side as f64 / longest as f64;
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.len() != 20 {
        return false;
    }
    for (i, ch) in b.iter().enumerate() {
        let ok = match i {
            8 | 15 => *ch == b'-',
            0..=7 | 9..=14 => ch.is_ascii_digit(),
            16..=19 => ch.is_ascii_hexdigit() && !ch.is_ascii_uppercase(),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn version() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

fn save_rgba_retry(path: &Path, image: &RgbaImage) -> Result<(), BgError> {
    let data = encode_png_rgba(image).map_err(BgError::Message)?;
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    let tmp = path.with_file_name(format!("{name}.tmp"));
    fs::write(&tmp, data).map_err(|e| BgError::Message(e.to_string()))?;
    replace_with_retry(&tmp, path).map_err(|e| BgError::Message(e.to_string()))
}

fn save_rgb(path: &Path, image: &RgbImage) -> Result<(), BgError> {
    let data = encode_png_rgb(image).map_err(BgError::Message)?;
    fs::write(path, data).map_err(|e| BgError::Message(e.to_string()))
}

fn save_gray(path: &Path, image: &GrayImage) -> Result<(), BgError> {
    let data = encode_png_gray(image).map_err(BgError::Message)?;
    fs::write(path, data).map_err(|e| BgError::Message(e.to_string()))
}

// ---------------------------------------------------------------------------
// Public filename helpers
// ---------------------------------------------------------------------------

pub fn safe_stem(filename: Option<&str>) -> String {
    let raw = filename.unwrap_or("image");
    // Uploads can arrive with either Windows or POSIX directory separators;
    // strip any path prefix consistently on both platforms.
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    let path = Path::new(base);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "image".to_string());
    let mut cleaned = String::new();
    let mut last_sep = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            cleaned.push(ch);
            last_sep = false;
        } else if !last_sep {
            cleaned.push('_');
            last_sep = true;
        }
    }
    let cleaned: String = cleaned
        .trim_matches(|c| c == '.' || c == '_' || c == '-')
        .chars()
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "image".to_string()
    } else {
        cleaned
    }
}

pub fn cutout_filename(filename: Option<&str>) -> String {
    format!("{}-nobg.png", safe_stem(filename))
}

pub fn mask_filename(filename: Option<&str>) -> String {
    format!("{}-mask.png", safe_stem(filename))
}

pub fn zip_filename(filename: Option<&str>) -> String {
    format!("{}-cutout.zip", safe_stem(filename))
}

// ---------------------------------------------------------------------------
// Alpha processing
// ---------------------------------------------------------------------------

fn morph_1d(
    input: &[f32],
    w: usize,
    h: usize,
    radius: usize,
    is_min: bool,
    horizontal: bool,
) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    let line_len = if horizontal { w } else { h };
    let lines = if horizontal { h } else { w };
    let get = |line: usize, pos: usize| -> f32 {
        if horizontal {
            input[line * w + pos]
        } else {
            input[pos * w + line]
        }
    };
    let mut set = |line: usize, pos: usize, val: f32| {
        if horizontal {
            out[line * w + pos] = val;
        } else {
            out[pos * w + line] = val;
        }
    };
    for line in 0..lines {
        for pos in 0..line_len {
            let lo = pos.saturating_sub(radius);
            let hi = (pos + radius).min(line_len - 1);
            let mut acc = get(line, lo);
            for p in (lo + 1)..=hi {
                let v = get(line, p);
                if is_min {
                    if v < acc {
                        acc = v;
                    }
                } else if v > acc {
                    acc = v;
                }
            }
            set(line, pos, acc);
        }
    }
    out
}

pub fn process_alpha(mask: &GrayImage, erode: i32, feather: f64) -> GrayImage {
    let (w, h) = (mask.width() as usize, mask.height() as usize);
    if w == 0 || h == 0 {
        return mask.clone();
    }
    let mut values: Vec<f32> = mask.pixels().map(|p| p[0] as f32).collect();
    if erode != 0 {
        let radius = erode.unsigned_abs() as usize;
        let is_min = erode > 0;
        let tmp = morph_1d(&values, w, h, radius, is_min, true);
        values = morph_1d(&tmp, w, h, radius, is_min, false);
    }
    if feather > 0.0 {
        let sigma = feather as f32;
        let radius = ((sigma * 3.0).ceil() as usize).max(1);
        let mut kernel = Vec::with_capacity(2 * radius + 1);
        let mut sum = 0.0f32;
        for i in -(radius as i32)..=(radius as i32) {
            let v = (-(i * i) as f32 / (2.0 * sigma * sigma)).exp();
            kernel.push(v);
            sum += v;
        }
        for k in &mut kernel {
            *k /= sum;
        }
        // Separable Gaussian blur with clamped borders.
        let mut tmp = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0f32;
                for (k, weight) in kernel.iter().enumerate() {
                    let sx = (x as i32 + k as i32 - radius as i32).clamp(0, w as i32 - 1) as usize;
                    acc += values[y * w + sx] * weight;
                }
                tmp[y * w + x] = acc;
            }
        }
        let mut blurred = vec![0.0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let mut acc = 0.0f32;
                for (k, weight) in kernel.iter().enumerate() {
                    let sy = (y as i32 + k as i32 - radius as i32).clamp(0, h as i32 - 1) as usize;
                    acc += tmp[sy * w + x] * weight;
                }
                blurred[y * w + x] = acc;
            }
        }
        values = blurred;
    }
    let raw: Vec<u8> = values
        .into_iter()
        .map(|v| v.round().clamp(0.0, 255.0) as u8)
        .collect();
    GrayImage::from_raw(w as u32, h as u32, raw).unwrap_or_else(|| mask.clone())
}

fn cutout_with_alpha(rgb: &RgbImage, alpha: &GrayImage) -> RgbaImage {
    let mut out = RgbaImage::new(rgb.width(), rgb.height());
    for (x, y, p) in rgb.enumerate_pixels() {
        let a = alpha.get_pixel(x, y)[0];
        out.put_pixel(x, y, Rgba([p[0], p[1], p[2], a]));
    }
    out
}

fn make_thumb(rgb: &RgbImage, mask: &GrayImage) -> RgbaImage {
    let full = cutout_with_alpha(rgb, mask);
    let (w, h) = (full.width(), full.height());
    if w == 0 || h == 0 {
        return full;
    }
    if w <= THUMB_SIZE && h <= THUMB_SIZE {
        return full;
    }
    let scale = (THUMB_SIZE as f64 / w as f64).min(THUMB_SIZE as f64 / h as f64);
    let tw = ((w as f64 * scale).round() as u32).max(1);
    let th = ((h as f64 * scale).round() as u32).max(1);
    image::imageops::resize(&full, tw, th, FilterType::Lanczos3)
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

pub struct BGStore {
    pub root: PathBuf,
    lock: Mutex<()>,
}

impl BGStore {
    pub fn new(root: PathBuf) -> Self {
        let _ = fs::create_dir_all(&root);
        Self {
            root,
            lock: Mutex::new(()),
        }
    }

    fn dir(&self, result_id: &str) -> Result<PathBuf, BgError> {
        if !valid_id(result_id) {
            return Err(BgError::NotFound);
        }
        Ok(self.root.join(result_id))
    }

    fn read_meta(&self, folder: &Path) -> Result<BgMeta, BgError> {
        let text = fs::read_to_string(folder.join("meta.json")).map_err(|_| BgError::NotFound)?;
        let meta: BgMeta = serde_json::from_str(&text).map_err(|_| BgError::NotFound)?;
        if meta.id.is_empty() {
            return Err(BgError::NotFound);
        }
        Ok(meta)
    }

    fn write_meta(&self, folder: &Path, meta: &BgMeta) -> Result<(), BgError> {
        let text =
            serde_json::to_string_pretty(meta).map_err(|e| BgError::Message(e.to_string()))?;
        write_text_retry(&folder.join("meta.json"), &text)
            .map_err(|e| BgError::Message(e.to_string()))
    }

    fn alloc_id(&self) -> Result<(String, PathBuf), BgError> {
        fs::create_dir_all(&self.root).map_err(|e| BgError::Message(e.to_string()))?;
        for _ in 0..50 {
            let now = Local::now();
            let mut bytes = [0u8; 2];
            rand::thread_rng().fill_bytes(&mut bytes);
            // Python's token_hex(2) produces exactly 4 hex chars.
            let rid = format!(
                "{}-{:02x}{:02x}",
                now.format("%Y%m%d-%H%M%S"),
                bytes[0],
                bytes[1]
            );
            let dir = self.root.join(&rid);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok((rid, dir)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(BgError::Message(err.to_string())),
            }
        }
        Err(BgError::Message(
            "Could not allocate a result folder.".to_string(),
        ))
    }

    /// Reserve a folder for a result and return (id, folder). Used before the
    /// GPU worker writes original.png and mask.png directly.
    pub fn allocate(&self) -> Result<(String, PathBuf), BgError> {
        let _guard = self.lock.lock().ok();
        self.alloc_id()
    }

    /// Create thumbnail and metadata after original.png/mask.png exist.
    pub fn finalize(
        &self,
        result_id: &str,
        folder: &Path,
        filename: &str,
        seconds: f64,
    ) -> Result<Value, BgError> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| BgError::Message("lock failed".into()))?;
        let rgb_img = image::open(folder.join("original.png"))
            .map_err(|_| BgError::NotFound)?
            .to_rgb8();
        let mask_img = image::open(folder.join("mask.png"))
            .map_err(|_| BgError::NotFound)?
            .to_luma8();
        save_rgba_retry(&folder.join("thumb.png"), &make_thumb(&rgb_img, &mask_img))?;
        let meta = BgMeta {
            id: result_id.to_string(),
            filename: if filename.is_empty() {
                "image.png".to_string()
            } else {
                filename.to_string()
            },
            width: rgb_img.width(),
            height: rgb_img.height(),
            output_size: None,
            seconds: (seconds * 1000.0).round() / 1000.0,
            model: "BiRefNet-V2-DIS5K".to_string(),
            created_at: crate::config::utc_now(),
            palette: None,
            thumb_version: version(),
            extra: Map::new(),
        };
        self.write_meta(folder, &meta)?;
        Ok(meta.public())
    }

    pub fn save_components(
        &self,
        rgb: &RgbImage,
        mask: &GrayImage,
        filename: &str,
        seconds: f64,
    ) -> Result<Value, BgError> {
        let (rid, folder) = self.allocate()?;
        if let Err(err) = (|| -> Result<(), BgError> {
            save_rgb(&folder.join("original.png"), rgb)?;
            save_gray(&folder.join("mask.png"), mask)?;
            Ok(())
        })() {
            let _ = fs::remove_dir_all(&folder);
            return Err(err);
        }
        match self.finalize(&rid, &folder, filename, seconds) {
            Ok(meta) => Ok(meta),
            Err(err) => {
                let _ = fs::remove_dir_all(&folder);
                Err(err)
            }
        }
    }

    pub fn list(&self, limit: usize) -> Vec<Value> {
        let mut folders: Vec<PathBuf> = match fs::read_dir(&self.root) {
            Ok(entries) => entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .map(|n| valid_id(&n.to_string_lossy()))
                            .unwrap_or(false)
                })
                .collect(),
            Err(_) => return Vec::new(),
        };
        folders.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
        let mut out = Vec::new();
        for folder in folders {
            if out.len() >= limit {
                break;
            }
            if let Ok(meta) = self.read_meta(&folder) {
                out.push(meta.public());
            }
        }
        out
    }

    pub fn get(&self, result_id: &str) -> Result<Value, BgError> {
        let folder = self.dir(result_id)?;
        let meta = self.read_meta(&folder)?;
        Ok(meta.public())
    }

    pub fn delete(&self, result_id: &str) -> Result<bool, BgError> {
        let folder = self.dir(result_id)?;
        let _guard = self.lock.lock().ok();
        if !folder.is_dir() {
            return Ok(false);
        }
        fs::remove_dir_all(&folder).map_err(|e| BgError::Message(e.to_string()))?;
        Ok(true)
    }

    fn load(&self, result_id: &str) -> Result<(RgbImage, GrayImage, BgMeta), BgError> {
        let folder = self.dir(result_id)?;
        let meta = self.read_meta(&folder)?;
        let rgb = image::open(folder.join("original.png"))
            .map_err(|_| BgError::NotFound)?
            .to_rgb8();
        let mask = image::open(folder.join("mask.png"))
            .map_err(|_| BgError::NotFound)?
            .to_luma8();
        if let Some(max_side) = meta.output_size {
            let (tw, th) = effective_dims(rgb.width(), rgb.height(), Some(max_side));
            if tw != rgb.width() || th != rgb.height() {
                let rgb_resized = crate::material_export::resize_rgb(&rgb, tw, th);
                let mask_resized = crate::material_export::resize_gray8(&mask, tw, th);
                return Ok((rgb_resized, mask_resized, meta));
            }
        }
        Ok((rgb, mask, meta))
    }

    fn stored_palette(&self, folder: &Path, meta: &BgMeta) -> Option<(Vec<RgbColor>, PaletteInfo)> {
        let info = meta.palette.as_ref()?;
        if info.colors == 0 {
            return None;
        }
        let path = folder.join("palette.png");
        if !path.is_file() {
            return None;
        }
        let colors = read_palette_png(&path).ok()?;
        Some((colors, info.clone()))
    }

    fn reduced_rgb(
        &self,
        folder: &Path,
        rgb: &RgbImage,
        meta: &BgMeta,
    ) -> (RgbImage, Option<Vec<RgbColor>>) {
        if let Some((colors, info)) = self.stored_palette(folder, meta) {
            let result = reduce_to_palette(rgb, &colors, &info.pattern, info.scale, info.strength);
            if let Ok(reduced) = result {
                return (reduced, Some(colors));
            }
        }
        (rgb.clone(), None)
    }

    /// Set the non-destructive output size (longest side, aspect preserved); `None` restores original.
    pub fn set_output_size(
        &self,
        result_id: &str,
        output_size: Option<u32>,
    ) -> Result<Value, BgError> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| BgError::Message("lock failed".into()))?;
        let folder = self.dir(result_id)?;
        let mut meta = self.read_meta(&folder)?;
        meta.output_size = output_size;
        meta.thumb_version = version();
        self.write_meta(&folder, &meta)?;
        let (rgb, mask, _) = self.load(result_id)?;
        let (base, _colors) = self.reduced_rgb(&folder, &rgb, &meta);
        save_rgba_retry(&folder.join("thumb.png"), &make_thumb(&base, &mask))?;
        Ok(meta.public())
    }

    pub fn palette_png_path(&self, result_id: &str) -> Result<PathBuf, BgError> {
        Ok(self.dir(result_id)?.join("palette.png"))
    }

    pub fn original_path(&self, result_id: &str) -> Result<PathBuf, BgError> {
        let path = self.dir(result_id)?.join("original.png");
        if !path.is_file() {
            return Err(BgError::NotFound);
        }
        Ok(path)
    }

    pub fn thumb_path(&self, result_id: &str) -> Result<PathBuf, BgError> {
        let path = self.dir(result_id)?.join("thumb.png");
        if !path.is_file() {
            return Err(BgError::NotFound);
        }
        Ok(path)
    }

    /// Raw stored RGB with palette applied and refined alpha.
    pub fn render_cutout(
        &self,
        result_id: &str,
        erode: i64,
        feather: f64,
    ) -> Result<(RgbaImage, BgMeta), BgError> {
        let (erode, feather) = validate_edges(erode, feather).map_err(BgError::Message)?;
        let folder = self.dir(result_id)?;
        let (rgb, mask, meta) = self.load(result_id)?;
        let (base, _colors) = self.reduced_rgb(&folder, &rgb, &meta);
        let alpha = process_alpha(&mask, erode, feather);
        Ok((cutout_with_alpha(&base, &alpha), meta))
    }

    pub fn cutout_png(
        &self,
        result_id: &str,
        erode: i64,
        feather: f64,
    ) -> Result<(Vec<u8>, BgMeta), BgError> {
        let (image, meta) = self.render_cutout(result_id, erode, feather)?;
        Ok((encode_png_rgba(&image).map_err(BgError::Message)?, meta))
    }

    pub fn mask_png(
        &self,
        result_id: &str,
        erode: i64,
        feather: f64,
    ) -> Result<(Vec<u8>, BgMeta), BgError> {
        let (erode, feather) = validate_edges(erode, feather).map_err(BgError::Message)?;
        let (_rgb, mask, meta) = self.load(result_id)?;
        let alpha = process_alpha(&mask, erode, feather);
        Ok((encode_png_gray(&alpha).map_err(BgError::Message)?, meta))
    }

    /// RGBA live preview: palette-reduced RGB + refined alpha (no disk writes).
    #[allow(clippy::too_many_arguments)]
    pub fn preview_palette_png(
        &self,
        result_id: &str,
        colors: &[RgbColor],
        pattern: &str,
        scale: i64,
        strength: f64,
        erode: i64,
        feather: f64,
    ) -> Result<Vec<u8>, BgError> {
        let (erode, feather) = validate_edges(erode, feather).map_err(BgError::Message)?;
        if !PATTERNS.contains(&pattern) {
            return Err(BgError::Message(format!(
                "Unsupported dither pattern: {pattern}"
            )));
        }
        let clean = normalize_palette(colors).map_err(BgError::Message)?;
        let (_rgb, mask, _meta) = self.load(result_id)?;
        let rgb = image::open(self.dir(result_id)?.join("original.png"))
            .map_err(|_| BgError::NotFound)?
            .to_rgb8();
        let reduced =
            reduce_to_palette(&rgb, &clean, pattern, scale, strength).map_err(BgError::Message)?;
        let alpha = process_alpha(&mask, erode, feather);
        encode_png_rgba(&cutout_with_alpha(&reduced, &alpha)).map_err(BgError::Message)
    }

    pub fn apply_palette(
        &self,
        result_id: &str,
        colors: &[RgbColor],
        pattern: &str,
        scale: i64,
        strength: f64,
    ) -> Result<Value, BgError> {
        if !PATTERNS.contains(&pattern) {
            return Err(BgError::Message(format!(
                "Unsupported dither pattern: {pattern}"
            )));
        }
        let clean = normalize_palette(colors).map_err(BgError::Message)?;
        let _guard = self
            .lock
            .lock()
            .map_err(|_| BgError::Message("lock failed".into()))?;
        let folder = self.dir(result_id)?;
        let (rgb, mask, mut meta) = self.load(result_id)?;
        let started = std::time::Instant::now();
        let reduced =
            reduce_to_palette(&rgb, &clean, pattern, scale, strength).map_err(BgError::Message)?;
        let seconds = started.elapsed().as_secs_f64();

        let pal_data = palette_png_bytes(&clean).map_err(BgError::Message)?;
        let tmp = folder.join("palette.png.tmp");
        fs::write(&tmp, pal_data).map_err(|e| BgError::Message(e.to_string()))?;
        replace_with_retry(&tmp, &folder.join("palette.png"))
            .map_err(|e| BgError::Message(e.to_string()))?;
        let ver = version();
        meta.palette = Some(PaletteInfo {
            colors: clean.len(),
            pattern: pattern.to_string(),
            scale,
            strength,
            seconds: (seconds * 1000.0).round() / 1000.0,
            url: format!("/api/bg/results/{result_id}/palette?v={ver}"),
        });
        meta.thumb_version = ver;
        save_rgba_retry(&folder.join("thumb.png"), &make_thumb(&reduced, &mask))?;
        self.write_meta(&folder, &meta)?;
        Ok(meta.public())
    }

    pub fn reset_palette(&self, result_id: &str) -> Result<Value, BgError> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| BgError::Message("lock failed".into()))?;
        let folder = self.dir(result_id)?;
        let (rgb, mask, mut meta) = self.load(result_id)?;
        meta.palette = None;
        meta.thumb_version = version();
        let old = folder.join("palette.png");
        if old.exists() {
            let _ = fs::remove_file(&old);
        }
        save_rgba_retry(&folder.join("thumb.png"), &make_thumb(&rgb, &mask))?;
        self.write_meta(&folder, &meta)?;
        Ok(meta.public())
    }

    pub fn archive_zip(
        &self,
        result_id: &str,
        erode: i64,
        feather: f64,
    ) -> Result<(Vec<u8>, BgMeta, String), BgError> {
        let (erode, feather) = validate_edges(erode, feather).map_err(BgError::Message)?;
        let folder = self.dir(result_id)?;
        let (rgb, mask, meta) = self.load(result_id)?;
        let (base, colors) = self.reduced_rgb(&folder, &rgb, &meta);
        let alpha = process_alpha(&mask, erode, feather);
        let cutout = cutout_with_alpha(&base, &alpha);
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zf = ZipWriter::new(&mut buf);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zf.start_file(cutout_filename(Some(&meta.filename)), options)
                .map_err(|e| BgError::Message(e.to_string()))?;
            zf.write_all(&encode_png_rgba(&cutout).map_err(BgError::Message)?)
                .map_err(|e| BgError::Message(e.to_string()))?;
            zf.start_file(mask_filename(Some(&meta.filename)), options)
                .map_err(|e| BgError::Message(e.to_string()))?;
            zf.write_all(&encode_png_gray(&alpha).map_err(BgError::Message)?)
                .map_err(|e| BgError::Message(e.to_string()))?;
            if let Some(cols) = colors {
                zf.start_file("palette.png", options)
                    .map_err(|e| BgError::Message(e.to_string()))?;
                zf.write_all(&palette_png_bytes(&cols).map_err(BgError::Message)?)
                    .map_err(|e| BgError::Message(e.to_string()))?;
            }
            zf.finish().map_err(|e| BgError::Message(e.to_string()))?;
        }
        let name = zip_filename(Some(&meta.filename));
        Ok((buf.into_inner(), meta, name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_validation_matches_reference_messages() {
        assert_eq!(validate_edges(2, 1.5).unwrap(), (2, 1.5));
        assert_eq!(
            validate_edges(21, 0.0).unwrap_err(),
            "erode must be between -20 and 20 pixels."
        );
        assert_eq!(
            validate_edges(0, 20.5).unwrap_err(),
            "feather must be between 0 and 20 pixels."
        );
    }

    #[test]
    fn filenames_are_sanitized() {
        assert_eq!(safe_stem(Some("My Photo (1).png")), "My_Photo_1");
        assert_eq!(safe_stem(Some(r"C:\dir\cat.jpg")), "cat");
        assert_eq!(safe_stem(Some("...png")), "image");
        assert_eq!(cutout_filename(Some("cat.png")), "cat-nobg.png");
        assert_eq!(mask_filename(Some("cat.png")), "cat-mask.png");
        assert_eq!(zip_filename(Some("cat.png")), "cat-cutout.zip");
    }

    #[test]
    fn alpha_erosion_and_dilation_are_separable_extremes() {
        // Clamped borders (same as the Python reference): a bright 3x3 island
        // shrinks to its centre under erosion and grows to 5x5 under dilation.
        let mut island = GrayImage::from_pixel(9, 9, image::Luma([0]));
        for y in 3..6 {
            for x in 3..6 {
                island.put_pixel(x, y, image::Luma([255]));
            }
        }
        let eroded = process_alpha(&island, 1, 0.0);
        assert_eq!(eroded.get_pixel(4, 4)[0], 255);
        assert_eq!(eroded.get_pixel(3, 3)[0], 0);
        assert_eq!(eroded.get_pixel(4, 3)[0], 0);

        let grown = process_alpha(&island, -1, 0.0);
        assert_eq!(grown.get_pixel(2, 2)[0], 255);
        assert_eq!(grown.get_pixel(6, 6)[0], 255);
        assert_eq!(grown.get_pixel(1, 1)[0], 0);

        // A uniform mask stays unchanged with replicated borders.
        let edge_point = GrayImage::from_pixel(5, 5, image::Luma([255]));
        let eroded_full = process_alpha(&edge_point, 1, 0.0);
        assert_eq!(eroded_full.get_pixel(0, 0)[0], 255);
    }

    #[test]
    fn feather_softens_hard_edges() {
        let mut half = GrayImage::from_pixel(9, 9, image::Luma([0]));
        for y in 0..9 {
            for x in 4..9 {
                half.put_pixel(x, y, image::Luma([255]));
            }
        }
        let soft = process_alpha(&half, 0, 1.5);
        let edge = soft.get_pixel(4, 4)[0];
        assert!(edge > 0 && edge < 255, "edge alpha {edge} should be soft");
        // Clamped borders extend the nearest edge sample, as PIL does.
        assert!(soft.get_pixel(0, 0)[0] < 40);
        assert_eq!(soft.get_pixel(8, 8)[0], 255);
    }
}

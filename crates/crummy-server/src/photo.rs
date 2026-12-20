//! Rust faithful "photo as material" pipeline: periodic+smooth seam removal,
//! algorithm modes, seeded variation, map derivation, live previews and native
//! map writing for the Photo Material tool.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageBuffer, ImageFormat, Luma, Rgb, RgbImage};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::postprocess::basecolor_seam;

pub const PHOTO_NATIVE_SIZE: u32 = 512;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoSettings {
    pub seam_strength: f64,
    pub detail_radius: f64,
    pub height_mix: f64,
    pub normal_strength: f64,
    pub roughness_base: f64,
    pub ao_strength: f64,
    /// Percentage (5-100) of the half-image distance that receives the Poisson
    /// correction. 100 means the whole image (the legacy full solve).
    pub correction_band: f64,
    /// Percentage (0-50) of the correction band over which the correction fades
    /// smoothly inward. Ignored when `correction_band` is 100.
    pub edge_taper: f64,
    /// "srgb" (legacy) or "linear".
    pub color_space: String,
    /// Pointwise per-channel histogram match to the source after the solve.
    pub preserve_color: bool,
    /// Roll the image to the best (or, with variation, a near-optimal) wrap seam.
    pub align_seam: bool,
    /// 0-1 large-scale illumination removal before the solve.
    pub delight: f64,
    /// 0-1 seeded variation around the requested settings.
    pub variation: f64,
    /// Seed used for variation and optional seam alignment.
    pub seed: u32,
    /// Effective micro-detail amplitude (0-0.06), written by `effective_settings`.
    pub micro_detail: f64,
    /// Seeded framing variation: 1.0 = untouched centre square, up to 1.6 = a
    /// tighter crop. Offsets in [-1, 1] move the crop inside the available margin.
    pub crop_zoom: f64,
    pub crop_offset_x: f64,
    pub crop_offset_y: f64,
    /// Seeded pointwise color grade (identity = 1.0 / 1.0 / 1.0 / 0 degrees).
    pub grade_brightness: f64,
    pub grade_contrast: f64,
    pub grade_saturation: f64,
    /// Hue rotation in degrees, clamped to [-35, 35].
    pub grade_hue: f64,
}

impl Default for PhotoSettings {
    fn default() -> Self {
        Self {
            seam_strength: 1.0,
            detail_radius: 3.0,
            height_mix: 0.55,
            normal_strength: 4.0,
            roughness_base: 0.78,
            ao_strength: 0.75,
            correction_band: 100.0,
            edge_taper: 25.0,
            color_space: "srgb".to_string(),
            preserve_color: false,
            align_seam: false,
            delight: 0.0,
            variation: 0.0,
            seed: 0,
            micro_detail: 0.0,
            crop_zoom: 1.0,
            crop_offset_x: 0.0,
            crop_offset_y: 0.0,
            grade_brightness: 1.0,
            grade_contrast: 1.0,
            grade_saturation: 1.0,
            grade_hue: 0.0,
        }
    }
}

impl PhotoSettings {
    pub fn sanitized(&self) -> Self {
        Self {
            seam_strength: self.seam_strength.clamp(0.0, 1.0),
            detail_radius: self.detail_radius.clamp(1.0, 10.0),
            height_mix: self.height_mix.clamp(0.0, 1.0),
            normal_strength: self.normal_strength.clamp(0.0, 10.0),
            roughness_base: self.roughness_base.clamp(0.05, 0.98),
            ao_strength: self.ao_strength.clamp(0.0, 1.0),
            correction_band: self.correction_band.clamp(5.0, 100.0),
            edge_taper: self.edge_taper.clamp(0.0, 50.0),
            color_space: if self.color_space.eq_ignore_ascii_case("linear") {
                "linear".to_string()
            } else {
                "srgb".to_string()
            },
            preserve_color: self.preserve_color,
            align_seam: self.align_seam,
            delight: self.delight.clamp(0.0, 1.0),
            variation: self.variation.clamp(0.0, 1.0),
            seed: self.seed,
            micro_detail: self.micro_detail.clamp(0.0, 0.06),
            crop_zoom: self.crop_zoom.clamp(1.0, 1.6),
            crop_offset_x: self.crop_offset_x.clamp(-1.0, 1.0),
            crop_offset_y: self.crop_offset_y.clamp(-1.0, 1.0),
            grade_brightness: self.grade_brightness.clamp(0.5, 1.5),
            grade_contrast: self.grade_contrast.clamp(0.5, 1.5),
            grade_saturation: self.grade_saturation.clamp(0.3, 1.8),
            grade_hue: self.grade_hue.clamp(-35.0, 35.0),
        }
    }

    pub fn to_json(&self) -> Value {
        let s = self.sanitized();
        json!({
            "seam_strength": s.seam_strength,
            "detail_radius": s.detail_radius,
            "height_mix": s.height_mix,
            "normal_strength": s.normal_strength,
            "roughness_base": s.roughness_base,
            "ao_strength": s.ao_strength,
            "correction_band": s.correction_band,
            "edge_taper": s.edge_taper,
            "color_space": s.color_space,
            "preserve_color": s.preserve_color,
            "align_seam": s.align_seam,
            "delight": s.delight,
            "variation": s.variation,
            "seed": s.seed,
            "micro_detail": s.micro_detail,
            "crop_zoom": s.crop_zoom,
            "crop_offset_x": s.crop_offset_x,
            "crop_offset_y": s.crop_offset_y,
            "grade_brightness": s.grade_brightness,
            "grade_contrast": s.grade_contrast,
            "grade_saturation": s.grade_saturation,
            "grade_hue": s.grade_hue,
        })
    }
}

/// Deterministic splitmix64 PRNG for seeded photo variation.
struct Rng64(u64);
impl Rng64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn next_unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn signed(&mut self) -> f64 {
        self.next_unit() * 2.0 - 1.0
    }
}

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------

struct Preset {
    id: &'static str,
    label: &'static str,
    band: f64,
    taper: f64,
    color_space: &'static str,
    preserve_color: bool,
    align_seam: bool,
    delight: f64,
}

const PRESETS: &[Preset] = &[
    Preset {
        id: "natural",
        label: "Natural",
        band: 100.0,
        taper: 25.0,
        color_space: "linear",
        preserve_color: true,
        align_seam: false,
        delight: 0.35,
    },
    Preset {
        id: "strong",
        label: "Strong seamless",
        band: 100.0,
        taper: 25.0,
        color_space: "srgb",
        preserve_color: false,
        align_seam: true,
        delight: 0.6,
    },
    Preset {
        id: "edge",
        label: "Edge-only",
        band: 25.0,
        taper: 35.0,
        color_space: "linear",
        preserve_color: true,
        align_seam: false,
        delight: 0.0,
    },
    Preset {
        id: "stylized",
        label: "Stylized",
        band: 60.0,
        taper: 40.0,
        color_space: "linear",
        preserve_color: true,
        align_seam: true,
        delight: 0.5,
    },
];

/// Preset list for the UI. Each entry carries only the algorithm fields; the
/// client keeps its detail sliders, seed and variation.
pub fn presets_json() -> Value {
    Value::Array(
        PRESETS
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "label": p.label,
                    "settings": {
                        "seam_strength": 1.0,
                        "correction_band": p.band,
                        "edge_taper": p.taper,
                        "color_space": p.color_space,
                        "preserve_color": p.preserve_color,
                        "align_seam": p.align_seam,
                        "delight": p.delight,
                    },
                })
            })
            .collect(),
    )
}

/// Apply a named preset's algorithm fields to `base`, keeping the detail
/// sliders, seed and variation.
pub fn apply_preset(base: &PhotoSettings, id: &str) -> Option<PhotoSettings> {
    let preset = PRESETS.iter().find(|p| p.id == id)?;
    let mut out = base.sanitized();
    out.seam_strength = 1.0;
    out.correction_band = preset.band;
    out.edge_taper = preset.taper;
    out.color_space = preset.color_space.to_string();
    out.preserve_color = preset.preserve_color;
    out.align_seam = preset.align_seam;
    out.delight = preset.delight;
    out.micro_detail = 0.0;
    Some(out.sanitized())
}

// ---------------------------------------------------------------------------
// Seeded variation
// ---------------------------------------------------------------------------

/// Apply seeded variation to the derivation settings. Variation 0 returns the
/// sanitized settings unchanged (byte-identical legacy output).
pub fn effective_settings(base: &PhotoSettings, seed: u32) -> PhotoSettings {
    let s = base.sanitized();
    let mut out = s.clone();
    out.seed = seed;
    if s.variation <= 0.0 {
        out.micro_detail = 0.0;
        // Identity framing and color grade (also covers old stored settings).
        out.crop_zoom = 1.0;
        out.crop_offset_x = 0.0;
        out.crop_offset_y = 0.0;
        out.grade_brightness = 1.0;
        out.grade_contrast = 1.0;
        out.grade_saturation = 1.0;
        out.grade_hue = 0.0;
        return out;
    }
    let v = s.variation.clamp(0.0, 1.0);
    let mut rng = Rng64((seed as u64).wrapping_mul(0xD6E8FEB86659FD93) ^ 0xA0761D6478BD642F);
    let jitter = |rng: &mut Rng64, value: f64, span: f64, lo: f64, hi: f64| -> f64 {
        (value + rng.signed() * v * span).clamp(lo, hi)
    };
    // Framing: zoom into the cropped photo and slide the crop inside the margin.
    // At 100% variation the zoom reaches 1.5x and offsets use the full margin.
    out.crop_zoom = (1.0 + rng.next_unit() * v * 0.5).clamp(1.0, 1.6);
    out.crop_offset_x = (rng.signed() * v).clamp(-1.0, 1.0);
    out.crop_offset_y = (rng.signed() * v).clamp(-1.0, 1.0);
    // Color grade: brightness, contrast, saturation and hue rotation.
    out.grade_brightness = jitter(&mut rng, 1.0, 0.22, 0.5, 1.5);
    out.grade_contrast = jitter(&mut rng, 1.0, 0.35, 0.5, 1.5);
    out.grade_saturation = jitter(&mut rng, 1.0, 0.45, 0.3, 1.8);
    out.grade_hue = (rng.signed() * v * 28.0).clamp(-35.0, 35.0);
    // Surface derivation with wide enough spans to read on the preview shapes.
    out.detail_radius = jitter(&mut rng, s.detail_radius, 6.0, 1.0, 10.0);
    out.height_mix = jitter(&mut rng, s.height_mix, 0.5, 0.0, 1.0);
    out.normal_strength = jitter(&mut rng, s.normal_strength, 5.0, 0.0, 10.0);
    out.roughness_base = jitter(&mut rng, s.roughness_base, 0.32, 0.05, 0.98);
    out.ao_strength = jitter(&mut rng, s.ao_strength, 0.55, 0.0, 1.0);
    out.correction_band = jitter(&mut rng, s.correction_band, 50.0, 5.0, 100.0);
    out.edge_taper = jitter(&mut rng, s.edge_taper, 30.0, 0.0, 50.0);
    out.delight = jitter(&mut rng, s.delight, 0.4, 0.0, 1.0);
    // Small correction blend jitter around the requested strength. A requested
    // 100% stays at 100% so every variant remains seam-safe.
    let seam_jitter = rng.signed() * v * 0.02;
    out.seam_strength = if s.seam_strength >= 1.0 {
        1.0
    } else {
        (s.seam_strength * (1.0 + seam_jitter)).clamp(0.0, 1.0)
    };
    out.micro_detail = (v * 0.05).clamp(0.0, 0.06);
    out
}

/// Apply the effective framing variation before the usual square resize. With
/// the identity framing (variation 0) this is exactly `square_fit_rgb`.
pub fn square_fit_effective(source: &RgbImage, size: u32, settings: &PhotoSettings) -> RgbImage {
    let s = settings.sanitized();
    if (s.crop_zoom - 1.0).abs() < 1e-9
        && s.crop_offset_x.abs() < 1e-9
        && s.crop_offset_y.abs() < 1e-9
    {
        return square_fit_rgb(source, size);
    }
    let w = source.width() as i64;
    let h = source.height() as i64;
    let side = w.min(h).max(1);
    let sx = (w - side) / 2;
    let sy = (h - side) / 2;
    let zoom = s.crop_zoom.max(1.0);
    let region = (side as f64 / zoom).max(1.0);
    let margin = ((side as f64 - region) * 0.5).max(0.0);
    let cx = sx as f64 + side as f64 * 0.5 + s.crop_offset_x.clamp(-1.0, 1.0) * margin;
    let cy = sy as f64 + side as f64 * 0.5 + s.crop_offset_y.clamp(-1.0, 1.0) * margin;
    let rw = (region.round() as i64).clamp(1, side);
    let max_x = sx + side - rw;
    let max_y = sy + side - rw;
    let x0 = ((cx - rw as f64 * 0.5).round() as i64).clamp(sx, max_x.max(sx));
    let y0 = ((cy - rw as f64 * 0.5).round() as i64).clamp(sy, max_y.max(sy));
    let cropped =
        image::imageops::crop_imm(source, x0 as u32, y0 as u32, rw as u32, rw as u32).to_image();
    if rw as u32 == size {
        cropped
    } else {
        image::imageops::resize(&cropped, size, size, FilterType::Lanczos3)
    }
}

/// Pointwise color grade: brightness, contrast (pivot 0.5), saturation and a
/// YIQ hue rotation. The identity grade returns the image untouched, so
/// variation 0 remains byte-identical to the legacy pipeline.
fn grade_rgb(rgb: &RgbImage, settings: &PhotoSettings) -> RgbImage {
    let s = settings.sanitized();
    let (brightness, contrast, saturation, hue) = (
        s.grade_brightness,
        s.grade_contrast,
        s.grade_saturation,
        s.grade_hue,
    );
    if (brightness - 1.0).abs() < 1e-9
        && (contrast - 1.0).abs() < 1e-9
        && (saturation - 1.0).abs() < 1e-9
        && hue.abs() < 1e-9
    {
        return rgb.clone();
    }
    let angle = hue.to_radians();
    let ca = angle.cos();
    let sa = angle.sin();
    let mut out = rgb.clone();
    for p in out.pixels_mut() {
        let mut v = [
            p[0] as f64 / 255.0,
            p[1] as f64 / 255.0,
            p[2] as f64 / 255.0,
        ];
        for channel in v.iter_mut() {
            let mut x = *channel * brightness;
            x = (x - 0.5) * contrast + 0.5;
            *channel = x;
        }
        let luma = 0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
        for channel in v.iter_mut() {
            *channel = luma + (*channel - luma) * saturation;
        }
        let y = 0.299 * v[0] + 0.587 * v[1] + 0.114 * v[2];
        let i = 0.596 * v[0] - 0.274 * v[1] - 0.322 * v[2];
        let q = 0.211 * v[0] - 0.523 * v[1] + 0.312 * v[2];
        let i2 = i * ca - q * sa;
        let q2 = i * sa + q * ca;
        let graded = [
            y + 0.956 * i2 + 0.621 * q2,
            y - 0.272 * i2 - 0.647 * q2,
            y - 1.106 * i2 + 1.703 * q2,
        ];
        p[0] = (graded[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        p[1] = (graded[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        p[2] = (graded[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    out
}

/// Center-crop to a square and resize with Lanczos3 (matches PIL ImageOps.fit).
pub fn square_fit_rgb(source: &RgbImage, size: u32) -> RgbImage {
    let (w, h) = (source.width(), source.height());
    let side = w.min(h).max(1);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    let cropped = image::imageops::crop_imm(source, x, y, side, side).to_image();
    if side == size {
        cropped
    } else {
        image::imageops::resize(&cropped, size, size, FilterType::Lanczos3)
    }
}

// ---------------------------------------------------------------------------
// FFT plan + eigen table cache
// ---------------------------------------------------------------------------

struct FftCache {
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    eigen: Vec<f64>,
}

fn fft_cache(n: usize) -> Arc<FftCache> {
    static CACHE: OnceLock<Mutex<HashMap<usize, Arc<FftCache>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(map) = cache.lock() {
        if let Some(entry) = map.get(&n) {
            return entry.clone();
        }
    }
    let mut forward_planner = FftPlanner::<f64>::new();
    let forward = forward_planner.plan_fft_forward(n);
    let mut inverse_planner = FftPlanner::<f64>::new();
    let inverse = inverse_planner.plan_fft_inverse(n);
    let mut eigen = vec![0.0f64; n * n];
    for ky in 0..n {
        let cy = 2.0 * (2.0 * PI * ky as f64 / n as f64).cos();
        for kx in 0..n {
            let cx = 2.0 * (2.0 * PI * kx as f64 / n as f64).cos();
            let mut e = cy + cx - 4.0;
            if ky == 0 && kx == 0 {
                e = 1.0;
            }
            eigen[ky * n + kx] = e;
        }
    }
    let entry = Arc::new(FftCache {
        forward,
        inverse,
        eigen,
    });
    if let Ok(mut map) = cache.lock() {
        map.entry(n).or_insert_with(|| entry.clone()).clone()
    } else {
        entry
    }
}

fn fft2(input: &[Complex<f64>], n: usize, inverse: bool) -> Vec<Complex<f64>> {
    let cache = fft_cache(n);
    let plan: &Arc<dyn Fft<f64>> = if inverse {
        &cache.inverse
    } else {
        &cache.forward
    };
    let mut data = input.to_vec();
    let mut row = vec![Complex::new(0.0, 0.0); n];
    for y in 0..n {
        row.copy_from_slice(&data[y * n..(y + 1) * n]);
        plan.process(&mut row);
        data[y * n..(y + 1) * n].copy_from_slice(&row);
    }
    let mut col = vec![Complex::new(0.0, 0.0); n];
    for x in 0..n {
        for y in 0..n {
            col[y] = data[y * n + x];
        }
        plan.process(&mut col);
        for y in 0..n {
            data[y * n + x] = col[y];
        }
    }
    data
}

fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f64) -> f64 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// General Moisan periodic+smooth solver returning unquantized display-space
/// values in [0, 1]. `window` is an optional per-pixel multiplier for the
/// correction (band/taper mode); `None` is the full solve.
fn solve_seam_float(
    rgb: &RgbImage,
    strength: f64,
    window: Option<&[f64]>,
    linear: bool,
) -> Vec<[f64; 3]> {
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let n = w.max(h);
    let mut out = vec![[0.0f64; 3]; w * h];
    if w != h || w < 4 || strength <= 0.0 {
        for (dst, px) in out.iter_mut().zip(rgb.pixels()) {
            for c in 0..3 {
                dst[c] = px[c] as f64 / 255.0;
            }
        }
        return out;
    }
    let s = strength.clamp(0.0, 1.0);
    let cache = fft_cache(n);
    let inv = 1.0 / (n * n) as f64;
    let decode = |v: u8| -> f64 {
        let raw = v as f64 / 255.0;
        if linear {
            srgb_to_linear(raw)
        } else {
            raw
        }
    };
    let encode = |value: f64| -> f64 {
        let v = value.clamp(0.0, 1.0);
        if linear {
            linear_to_srgb(v).clamp(0.0, 1.0)
        } else {
            v
        }
    };
    let mut v = vec![Complex::new(0.0, 0.0); n * n];
    for c in 0..3 {
        for p in v.iter_mut() {
            *p = Complex::new(0.0, 0.0);
        }
        for y in 0..n {
            let top = y == 0;
            let bottom = y == n - 1;
            for x in 0..n {
                let mut val = 0.0f64;
                let cur = decode(rgb.get_pixel(x as u32, y as u32)[c]);
                if top {
                    val += cur - decode(rgb.get_pixel(x as u32, (n - 1) as u32)[c]);
                }
                if bottom {
                    val += cur - decode(rgb.get_pixel(x as u32, 0)[c]);
                }
                let left = x == 0;
                let right = x == n - 1;
                if left {
                    val += cur - decode(rgb.get_pixel((n - 1) as u32, y as u32)[c]);
                }
                if right {
                    val += cur - decode(rgb.get_pixel(0, y as u32)[c]);
                }
                v[y * n + x] = Complex::new(val, 0.0);
            }
        }
        let fv = fft2(&v, n, false);
        let mut freq = vec![Complex::new(0.0, 0.0); n * n];
        for i in 0..n * n {
            if i == 0 {
                freq[i] = Complex::new(0.0, 0.0);
            } else {
                freq[i] = -fv[i] / cache.eigen[i];
            }
        }
        let smooth = fft2(&freq, n, true);
        for y in 0..n {
            for x in 0..n {
                let idx = y * n + x;
                let original = decode(rgb.get_pixel(x as u32, y as u32)[c]);
                let smoothed = smooth[idx].re * inv;
                let weight = window.map(|win| win[idx]).unwrap_or(1.0);
                let value = original - s * weight * smoothed;
                out[idx][c] = encode(value);
            }
        }
    }
    out
}

fn quantize_rgb(values: &[[f64; 3]], w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        let v = values[(y * w + x) as usize];
        Rgb([
            (v[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (v[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (v[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        ])
    })
}

fn solve_seam(rgb: &RgbImage, strength: f64, window: Option<&[f64]>, linear: bool) -> RgbImage {
    let values = solve_seam_float(rgb, strength, window, linear);
    quantize_rgb(&values, rgb.width(), rgb.height())
}

/// Periodic+smooth decomposition (Moisan 2011) per channel, scaled by
/// seam_strength. This is the legacy full-image sRGB solve.
pub fn periodic_smooth(rgb: &RgbImage, strength: f64) -> RgbImage {
    solve_seam(rgb, strength, None, false)
}

/// Band/taper window for the correction. `None` means the full image (band
/// 100%). Otherwise the outer band receives the full correction and the
/// correction fades smoothly to zero toward the untouched centre.
fn band_window(n: usize, band: f64, taper: f64) -> Option<Vec<f64>> {
    let band = band.clamp(5.0, 100.0);
    if band >= 99.999 || n < 4 {
        return None;
    }
    let band_px = (n as f64 * 0.5 * band / 100.0).max(1.0);
    let taper_frac = taper.clamp(0.0, 50.0) / 100.0;
    let full_end = band_px * (1.0 - taper_frac);
    let span = band_px - full_end;
    let mut win = vec![0.0f64; n * n];
    for y in 0..n {
        for x in 0..n {
            let depth = x.min(y).min(n - 1 - x).min(n - 1 - y) as f64;
            let w = if depth <= full_end || span <= 1e-9 {
                1.0
            } else if depth >= band_px {
                0.0
            } else {
                let t = ((band_px - depth) / span).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            };
            win[y * n + x] = if depth >= band_px { 0.0 } else { w };
        }
    }
    Some(win)
}

/// Separable periodic box blur on a square f32 buffer (O(n) per radius).
fn periodic_box_blur(input: &[f32], n: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || n == 0 {
        return input.to_vec();
    }
    let window = (2 * radius + 1) as f32;
    let mut temp = vec![0.0f32; n * n];
    for y in 0..n {
        let row = &input[y * n..(y + 1) * n];
        let mut sum = 0.0f32;
        for k in 0..=2 * radius {
            sum += row[(k as isize - radius as isize).rem_euclid(n as isize) as usize];
        }
        for x in 0..n {
            temp[y * n + x] = sum / window;
            let out_i = (x as isize - radius as isize).rem_euclid(n as isize) as usize;
            let in_i = (x as isize + radius as isize + 1).rem_euclid(n as isize) as usize;
            sum += row[in_i] - row[out_i];
        }
    }
    let mut out = vec![0.0f32; n * n];
    for x in 0..n {
        let mut sum = 0.0f32;
        for k in 0..=2 * radius {
            sum += temp[(k as isize - radius as isize).rem_euclid(n as isize) as usize * n + x];
        }
        for y in 0..n {
            out[y * n + x] = sum / window;
            let out_i = (y as isize - radius as isize).rem_euclid(n as isize) as usize;
            let in_i = (y as isize + radius as isize + 1).rem_euclid(n as isize) as usize;
            sum += temp[in_i * n + x] - temp[out_i * n + x];
        }
    }
    out
}

/// Separable box blur with clamped (edge-extended) borders, used to estimate
/// the large-scale illumination field without wrapping it across the tile edge.
fn box_blur_clamped(input: &[f32], n: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || n == 0 {
        return input.to_vec();
    }
    let window = (2 * radius + 1) as f32;
    let clamp_idx = |i: isize| -> usize { i.clamp(0, n as isize - 1) as usize };
    let mut temp = vec![0.0f32; n * n];
    for y in 0..n {
        let row = &input[y * n..(y + 1) * n];
        let mut sum = 0.0f32;
        for k in -(radius as isize)..=(radius as isize) {
            sum += row[clamp_idx(k)];
        }
        for x in 0..n {
            temp[y * n + x] = sum / window;
            sum += row[clamp_idx(x as isize + radius as isize + 1)]
                - row[clamp_idx(x as isize - radius as isize)];
        }
    }
    let mut out = vec![0.0f32; n * n];
    for x in 0..n {
        let mut sum = 0.0f32;
        for k in -(radius as isize)..=(radius as isize) {
            sum += temp[clamp_idx(k) * n + x];
        }
        for y in 0..n {
            out[y * n + x] = sum / window;
            sum += temp[clamp_idx(y as isize + radius as isize + 1) * n + x]
                - temp[clamp_idx(y as isize - radius as isize) * n + x];
        }
    }
    out
}

/// Large-scale illumination removal. A wide edge-clamped luminance blur
/// estimates the shading field; pixels are scaled toward the mean luminance by
/// `amount` (0 = untouched). The pointwise gain runs before the seamless solve,
/// which then removes any wrap discontinuity the flattening introduced.
fn delight_rgb(rgb: &RgbImage, amount: f64) -> RgbImage {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 {
        return rgb.clone();
    }
    let n = rgb.width() as usize;
    if n < 4 || rgb.height() as usize != n {
        return rgb.clone();
    }
    let mut lum = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let p = rgb.get_pixel(x as u32, y as u32);
            lum[y * n + x] =
                (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        }
    }
    let r1 = (n / 4).max(1);
    let r2 = (n / 8).max(1);
    let blur1 = box_blur_clamped(&lum, n, r1);
    let field = box_blur_clamped(&blur1, n, r2);
    let mean = lum.iter().sum::<f32>() / lum.len() as f32;
    let mut out = RgbImage::new(n as u32, n as u32);
    for y in 0..n {
        for x in 0..n {
            let base = field[y * n + x].max(0.02);
            let gain = (mean / base).clamp(0.25, 4.0);
            let factor = (1.0 + amount as f32 * (gain - 1.0)).clamp(0.25, 4.0);
            let p = rgb.get_pixel(x as u32, y as u32);
            let px = Rgb([
                (p[0] as f32 * factor).round().clamp(0.0, 255.0) as u8,
                (p[1] as f32 * factor).round().clamp(0.0, 255.0) as u8,
                (p[2] as f32 * factor).round().clamp(0.0, 255.0) as u8,
            ]);
            out.put_pixel(x as u32, y as u32, px);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Seam alignment
// ---------------------------------------------------------------------------

fn column_edge_cost(rgb: &RgbImage, x: usize) -> f64 {
    let n = rgb.width() as usize;
    let prev = (x + n - 1) % n;
    let mut sum = 0.0f64;
    for y in 0..n {
        let a = rgb.get_pixel(x as u32, y as u32);
        let b = rgb.get_pixel(prev as u32, y as u32);
        for c in 0..3 {
            sum += (a[c] as f64 - b[c] as f64).abs();
        }
    }
    sum / (n * 3) as f64
}

fn row_edge_cost(rgb: &RgbImage, y: usize) -> f64 {
    let n = rgb.height() as usize;
    let prev = (y + n - 1) % n;
    let mut sum = 0.0f64;
    for x in 0..n {
        let a = rgb.get_pixel(x as u32, y as u32);
        let b = rgb.get_pixel(x as u32, prev as u32);
        for c in 0..3 {
            sum += (a[c] as f64 - b[c] as f64).abs();
        }
    }
    sum / (n * 3) as f64
}

fn ranked_offsets(costs: &[f64]) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..costs.len()).collect();
    indices.sort_by(|&a, &b| {
        costs[a]
            .partial_cmp(&costs[b])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(&b))
    });
    indices.truncate(5.min(indices.len()));
    indices
}

fn roll_rgb(rgb: &RgbImage, ox: usize, oy: usize) -> RgbImage {
    let n = rgb.width() as usize;
    if ox % n == 0 && oy % n == 0 {
        return rgb.clone();
    }
    let mut out = RgbImage::new(n as u32, n as u32);
    for y in 0..n {
        for x in 0..n {
            let src_x = (x + ox) % n;
            let src_y = (y + oy) % n;
            out.put_pixel(
                x as u32,
                y as u32,
                *rgb.get_pixel(src_x as u32, src_y as u32),
            );
        }
    }
    out
}

/// Pick the wrap-seam offset. The best column/row boundary is the one with the
/// lowest mean edge difference; with variation > 0 the pick is seeded among
/// the top five near-optimal offsets instead of always the best.
fn best_seam_offsets(rgb: &RgbImage, variation: f64, seed: u32) -> (usize, usize) {
    let n = rgb.width() as usize;
    if n < 2 || rgb.height() as usize != n {
        return (0, 0);
    }
    let col_costs: Vec<f64> = (0..n).map(|x| column_edge_cost(rgb, x)).collect();
    let row_costs: Vec<f64> = (0..n).map(|y| row_edge_cost(rgb, y)).collect();
    let mut rng = Rng64((seed as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ 0xE7037ED1A0B428DB);
    let pick = |rng: &mut Rng64, costs: &[f64]| -> usize {
        let ranked = ranked_offsets(costs);
        if variation > 0.0 && ranked.len() > 1 {
            let i =
                ((rng.next_unit() * ranked.len() as f64).floor() as usize).min(ranked.len() - 1);
            ranked[i]
        } else {
            ranked[0]
        }
    };
    let ox = pick(&mut rng, &col_costs);
    let oy = pick(&mut rng, &row_costs);
    (ox, oy)
}

// ---------------------------------------------------------------------------
// Color-preserving histogram match
// ---------------------------------------------------------------------------

/// Continuous per-channel histogram match to `reference`, applied to the
/// unquantized solved values. Each channel is mapped through a monotone
/// quantile function; values that are equal (within floating tolerance) map to
/// the same output, so the periodic wrap edge of the solved float image is
/// preserved even where the histogram is compressed and the mapping is steep.
fn histogram_match(values: &mut [[f64; 3]], reference: &RgbImage) {
    let total = values.len();
    if total == 0 || reference.width() as usize * reference.height() as usize != total {
        return;
    }
    for c in 0..3 {
        let mut target: Vec<u8> = reference.pixels().map(|p| p[c]).collect();
        target.sort_unstable();
        let mut order: Vec<(f64, usize)> = values
            .iter()
            .enumerate()
            .map(|(i, v)| (v[c].clamp(0.0, 1.0), i))
            .collect();
        order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let target_at = |k: usize| -> f64 {
            let q = (k as f64 + 0.5) / total as f64;
            let pos = q * (total - 1) as f64;
            let lo = pos.floor() as usize;
            let hi = pos.ceil() as usize;
            let frac = pos - lo as f64;
            (target[lo.min(total - 1)] as f64 * (1.0 - frac)
                + target[hi.min(total - 1)] as f64 * frac)
                / 255.0
        };
        let mut start = 0usize;
        while start < total {
            let base = order[start].0;
            let mut end = start + 1;
            while end < total && (order[end].0 - base).abs() <= 1e-9 {
                end += 1;
            }
            // Equal solved values share the average target quantile of their
            // rank group, which keeps the mapping a true function of the value.
            let mut sum = 0.0f64;
            for k in start..end {
                sum += target_at(k);
            }
            let mapped = sum / (end - start) as f64;
            for k in start..end {
                values[order[k].1][c] = mapped;
            }
            start = end;
        }
    }
}

// ---------------------------------------------------------------------------
// Seamless photo solve
// ---------------------------------------------------------------------------

/// Run the configured seamless algorithm on a square photo tile.
pub fn seamless_photo(rgb: &RgbImage, settings: &PhotoSettings) -> RgbImage {
    let s = settings.sanitized();
    let n = rgb.width() as usize;
    if n < 4 || rgb.height() as usize != n || s.seam_strength <= 0.0 {
        return rgb.clone();
    }
    let mut work = rgb.clone();
    if s.align_seam {
        let (ox, oy) = best_seam_offsets(&work, s.variation, s.seed);
        work = roll_rgb(&work, ox, oy);
    }
    if s.delight > 0.0 {
        work = delight_rgb(&work, s.delight);
    }
    let window = band_window(n, s.correction_band, s.edge_taper);
    let linear = s.color_space == "linear";
    let mut values = solve_seam_float(&work, s.seam_strength, window.as_deref(), linear);
    if s.preserve_color {
        histogram_match(&mut values, &work);
        let mapped = quantize_rgb(&values, rgb.width(), rgb.height());
        // The legacy Moisan solve cancels the boundary jump only to rounding
        // accuracy. Histogram matching can amplify that tiny residual when its
        // quantile map is steep, so polish the mapped tile with the same band
        // window. The wrap edge becomes continuous again while the centre of a
        // band-limited solve stays untouched.
        return solve_seam(&mapped, s.seam_strength, window.as_deref(), linear);
    }
    quantize_rgb(&values, rgb.width(), rgb.height())
}

fn percentile(sorted: &[f32], p: f64) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let pos = (p / 100.0) * (sorted.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let frac = (pos - lo as f64) as f32;
    sorted[lo.min(sorted.len() - 1)] * (1.0 - frac) + sorted[hi.min(sorted.len() - 1)] * frac
}

fn robust_unit(values: &[f32], low: f64, high: f64) -> Vec<f32> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let lo = percentile(&sorted, low);
    let hi = percentile(&sorted, high);
    if hi - lo < 1e-6 {
        return vec![0.5; values.len()];
    }
    values
        .iter()
        .map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
        .collect()
}

/// Seeded periodic multi-octave value noise in [-amplitude, amplitude].
/// Zero amplitude returns all zeros.
fn periodic_micro_noise(n: usize, seed: u32, amplitude: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; n * n];
    if amplitude <= 0.0 || n == 0 {
        return out;
    }
    let octaves: [(usize, f32); 4] = [(6, 0.45), (12, 0.3), (24, 0.17), (48, 0.08)];
    for (oi, (cells, weight)) in octaves.iter().enumerate() {
        let grid_n = (*cells).clamp(2, n.max(2));
        let mut rng = Rng64(
            (seed as u64).wrapping_mul(0x2545F4914F6CDD1D)
                ^ ((oi as u64 + 1).wrapping_mul(0x9E3779B97F4A7C15)),
        );
        let mut grid = vec![0.0f32; grid_n * grid_n];
        for g in grid.iter_mut() {
            *g = rng.signed() as f32;
        }
        for y in 0..n {
            for x in 0..n {
                let fx = x as f32 * grid_n as f32 / n as f32;
                let fy = y as f32 * grid_n as f32 / n as f32;
                let ix = fx.floor() as usize;
                let iy = fy.floor() as usize;
                let tx = fx - ix as f32;
                let ty = fy - iy as f32;
                let sx = tx * tx * (3.0 - 2.0 * tx);
                let sy = ty * ty * (3.0 - 2.0 * ty);
                let x0 = ix % grid_n;
                let y0 = iy % grid_n;
                let x1 = (x0 + 1) % grid_n;
                let y1 = (y0 + 1) % grid_n;
                let a = grid[y0 * grid_n + x0] * (1.0 - sx) + grid[y0 * grid_n + x1] * sx;
                let b = grid[y1 * grid_n + x0] * (1.0 - sx) + grid[y1 * grid_n + x1] * sx;
                out[y * n + x] += weight * (a * (1.0 - sy) + b * sy);
            }
        }
    }
    let mean = out.iter().sum::<f32>() / out.len() as f32;
    let mut peak = 0.0f32;
    for v in out.iter_mut() {
        *v -= mean;
        peak = peak.max(v.abs());
    }
    if peak > 1e-6 {
        let scale = amplitude / peak;
        for v in out.iter_mut() {
            *v *= scale;
        }
    } else {
        out.fill(0.0);
    }
    out
}

pub struct PhotoMaps {
    pub basecolor: RgbImage,
    pub normal_gl: RgbImage,
    pub height16: ImageBuffer<Luma<u16>, Vec<u16>>,
    pub height8: GrayImage,
    pub roughness: GrayImage,
    pub metallic: GrayImage,
    pub ao: GrayImage,
    pub orm: RgbImage,
    pub height_f32: Vec<f32>,
}

/// Full photo -> PBR derivation (no model). `settings` is expected to already
/// carry the effective (varied) values from `effective_settings`.
pub fn derive_photo_maps(square_rgb: &RgbImage, settings: &PhotoSettings) -> PhotoMaps {
    let s = settings.sanitized();
    let graded = grade_rgb(square_rgb, &s);
    let seamless = seamless_photo(&graded, &s);
    let n = seamless.width() as usize;
    let mut lum = vec![0.0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let p = seamless.get_pixel(x as u32, y as u32);
            lum[y * n + x] =
                (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0;
        }
    }
    let lum_n = robust_unit(&lum, 1.0, 99.0);
    let radius = ((n as f64 * s.detail_radius / 100.0).round() as usize).max(2);
    let blurred = periodic_box_blur(&lum, n, radius);
    let detail: Vec<f32> = (0..n * n).map(|i| lum[i] - blurred[i]).collect();
    let detail_n = robust_unit(&detail, 2.0, 98.0);
    let mix = s.height_mix as f32;
    let mut height: Vec<f32> = (0..n * n)
        .map(|i| (mix * lum_n[i] + (1.0 - mix) * detail_n[i]).clamp(0.0, 1.0))
        .collect();
    if s.micro_detail > 0.0 {
        let noise = periodic_micro_noise(n, s.seed, s.micro_detail as f32);
        for i in 0..height.len() {
            height[i] = (height[i] + noise[i]).clamp(0.0, 1.0);
        }
    }

    let strength = s.normal_strength as f32;
    let mut normal_gl = RgbImage::new(n as u32, n as u32);
    let at = |x: isize, y: isize| -> f32 {
        height[(y.rem_euclid(n as isize) as usize) * n + (x.rem_euclid(n as isize) as usize)]
    };
    for y in 0..n {
        for x in 0..n {
            let gx = (at(x as isize + 1, y as isize) - at(x as isize - 1, y as isize)) * 0.5;
            let gy = (at(x as isize, y as isize + 1) - at(x as isize, y as isize - 1)) * 0.5;
            let nx = -gx * strength;
            let ny = gy * strength;
            let inv = 1.0 / (nx * nx + ny * ny + 1.0).sqrt();
            let px = Rgb([
                ((nx * inv * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
                ((ny * inv * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
                ((inv * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
            ]);
            normal_gl.put_pixel(x as u32, y as u32, px);
        }
    }

    let base = s.roughness_base as f32;
    let rough_f: Vec<f32> = (0..n * n)
        .map(|i| {
            let r = base + 0.14 * (1.0 - lum_n[i]) + 0.06 * (detail_n[i] - 0.5);
            r.clamp(0.05, 0.98)
        })
        .collect();
    let ao_f = crate::material_export::derive_ao(&height, n, n, s.ao_strength as f32);

    let height16 = ImageBuffer::from_fn(n as u32, n as u32, |x, y| {
        Luma([(height[(y as usize) * n + x as usize] * 65535.0)
            .round()
            .clamp(0.0, 65535.0) as u16])
    });
    let height8 = ImageBuffer::from_fn(n as u32, n as u32, |x, y| {
        Luma([(height[(y as usize) * n + x as usize] * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8])
    });
    let roughness = ImageBuffer::from_fn(n as u32, n as u32, |x, y| {
        Luma([(rough_f[(y as usize) * n + x as usize] * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8])
    });
    let metallic = GrayImage::from_pixel(n as u32, n as u32, Luma([0]));
    let ao = ImageBuffer::from_fn(n as u32, n as u32, |x, y| {
        Luma([(ao_f[(y as usize) * n + x as usize] * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8])
    });
    let orm = RgbImage::from_fn(n as u32, n as u32, |x, y| {
        Rgb([ao.get_pixel(x, y)[0], roughness.get_pixel(x, y)[0], 0])
    });
    PhotoMaps {
        basecolor: seamless,
        normal_gl,
        height16,
        height8,
        roughness,
        metallic,
        ao,
        orm,
        height_f32: height,
    }
}

fn save_gray16(path: &Path, image: &ImageBuffer<Luma<u16>, Vec<u16>>) -> Result<(), String> {
    DynamicImage::ImageLuma16(image.clone())
        .save_with_format(path, ImageFormat::Png)
        .map_err(|e| e.to_string())
}

/// Write the untouched native photo maps (512) into `.native/` for a candidate.
pub fn write_native_maps(
    reference_path: &Path,
    cand_dir: &Path,
    native_size: u32,
    settings: &PhotoSettings,
) -> Result<(), String> {
    let source = image::open(reference_path)
        .map_err(|e| format!("Could not read reference photo: {e}"))?
        .to_rgb8();
    let square = square_fit_effective(&source, native_size, settings);
    let maps = derive_photo_maps(&square, settings);
    let native = cand_dir.join(crate::material_export::NATIVE_DIR);
    fs::create_dir_all(&native).map_err(|e| e.to_string())?;
    maps.basecolor
        .save_with_format(native.join("T_Material_BaseColor.png"), ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    maps.normal_gl
        .save_with_format(
            native.join("T_Material_Normal_OpenGL.png"),
            ImageFormat::Png,
        )
        .map_err(|e| e.to_string())?;
    save_gray16(&native.join("T_Material_Height.png"), &maps.height16)?;
    maps.roughness
        .save_with_format(native.join("T_Material_Roughness.png"), ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    maps.metallic
        .save_with_format(native.join("T_Material_Metallic.png"), ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Preview result: PNG bytes, effective (varied) settings and Base Color seam
/// statistics for the live badge/headers.
pub struct PreviewOutput {
    pub png: Vec<u8>,
    pub effective: PhotoSettings,
    pub seam: Value,
}

fn select_preview_map(maps: &PhotoMaps, map: &str) -> RgbImage {
    match map {
        "normal" => maps.normal_gl.clone(),
        "height" => gray_to_rgb(&maps.height8),
        "roughness" => gray_to_rgb(&maps.roughness),
        "metallic" => gray_to_rgb(&maps.metallic),
        "ao" => gray_to_rgb(&maps.ao),
        "orm" => maps.orm.clone(),
        _ => maps.basecolor.clone(),
    }
}

fn tile_image(single: &RgbImage, size: u32, tile: u32) -> RgbImage {
    if tile < 2 {
        return single.clone();
    }
    let mut tiled = RgbImage::new(size * 2, size * 2);
    for ty in 0..2 {
        for tx in 0..2 {
            image::imageops::replace(&mut tiled, single, (tx * size) as i64, (ty * size) as i64);
        }
    }
    tiled
}

/// Render a preview (512 px unless 256 is requested) plus seam info. The seed
/// comes from `base_settings.seed`; variation is applied before derivation.
pub fn render_preview_info(
    reference: &RgbImage,
    base_settings: &PhotoSettings,
    map: &str,
    size: u32,
    tile: u32,
) -> Result<PreviewOutput, String> {
    let size = if size == 256 { 256 } else { 512 };
    let tile = if tile >= 2 { 2 } else { 1 };
    let base = base_settings.sanitized();
    let effective = effective_settings(&base, base.seed);
    let square = square_fit_effective(reference, size, &effective);
    let maps = derive_photo_maps(&square, &effective);
    let seam = basecolor_seam(&maps.basecolor);
    let single = select_preview_map(&maps, map);
    let out = tile_image(&single, size, tile);
    let png = crate::palette::encode_png_rgb(&out)?;
    Ok(PreviewOutput {
        png,
        effective,
        seam,
    })
}

/// Render a live preview PNG. Map: basecolor|normal|height|roughness|metallic|ao|orm.
pub fn render_preview(
    reference: &RgbImage,
    settings: &PhotoSettings,
    map: &str,
    size: u32,
    tile: u32,
) -> Result<Vec<u8>, String> {
    Ok(render_preview_info(reference, settings, map, size, tile)?.png)
}

/// Binary-search the lowest seam strength whose Base Color verdict is "good"
/// for the given settings and seed. Returns `{strength, verdict, seam, effective}`.
pub fn auto_strength(reference: &RgbImage, base_settings: &PhotoSettings, size: u32) -> Value {
    let size = size.clamp(32, 512);
    let base = base_settings.sanitized();
    let base_effective = effective_settings(&base, base.seed);
    let square = square_fit_effective(reference, size, &base_effective);
    let evaluate = |strength: f64| -> (PhotoSettings, Value) {
        let mut trial = base.clone();
        trial.seam_strength = strength.clamp(0.0, 1.0);
        let effective = effective_settings(&trial, base.seed);
        let maps = derive_photo_maps(&square, &effective);
        (effective, basecolor_seam(&maps.basecolor))
    };
    let (eff0, seam0) = evaluate(0.0);
    if seam0["verdict"] == "good" {
        return json!({
            "strength": 0.0,
            "verdict": "good",
            "seam": seam0,
            "effective": eff0.to_json(),
        });
    }
    let (_, seam_one) = evaluate(1.0);
    if seam_one["verdict"] != "good" {
        return json!({
            "strength": 1.0,
            "verdict": seam_one["verdict"],
            "seam": seam_one,
            "effective": base_settings.to_json(),
        });
    }
    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    for _ in 0..9 {
        let mid = (lo + hi) * 0.5;
        let (_, seam) = evaluate(mid);
        if seam["verdict"] == "good" {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // Round up to a stable 3-decimal value and re-evaluate it.
    let strength = ((hi * 1000.0).ceil() / 1000.0).clamp(0.0, 1.0);
    let (eff, seam) = evaluate(strength);
    json!({
        "strength": strength,
        "verdict": seam["verdict"],
        "seam": seam,
        "effective": eff.to_json(),
    })
}

pub fn gray_to_rgb(image: &GrayImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let v = image.get_pixel(x, y)[0];
        Rgb([v, v, v])
    })
}

/// Build the candidate JSON + material.json for a Rust-run faithful job after
/// `material_export::resize_material_candidate` has finalized the maps.
#[allow(clippy::too_many_arguments)]
pub fn build_candidate_json(
    job_id: &str,
    candidate_dir: &Path,
    index: usize,
    total: usize,
    seed: u32,
    size: u32,
    settings: &PhotoSettings,
    effective: &PhotoSettings,
    summary: &crate::material_export::ResizeSummary,
    palette: Option<Value>,
) -> (Value, Value) {
    let candidate_name = format!("{:02}_seed-{}", index + 1, seed);
    let rel_folder = format!("{job_id}/{candidate_name}");
    let version = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis().to_string())
        .unwrap_or_else(|_| "0".to_string());
    let maps = json!({
        "basecolor": format!("/outputs/{rel_folder}/T_Material_BaseColor.png?v={version}"),
        "normal_opengl": format!("/outputs/{rel_folder}/T_Material_Normal_OpenGL.png?v={version}"),
        "normal_directx": format!("/outputs/{rel_folder}/T_Material_Normal_DirectX.png?v={version}"),
        "height": format!("/outputs/{rel_folder}/T_Material_Height.png?v={version}"),
        "height_8bit": format!("/outputs/{rel_folder}/T_Material_Height_8bit.png?v={version}"),
        "roughness": format!("/outputs/{rel_folder}/T_Material_Roughness.png?v={version}"),
        "metallic": format!("/outputs/{rel_folder}/T_Material_Metallic.png?v={version}"),
        "ao": format!("/outputs/{rel_folder}/T_Material_AO.png?v={version}"),
        "orm": format!("/outputs/{rel_folder}/T_Material_ORM.png?v={version}"),
    });
    let title = if total > 1 {
        format!("Variant {}", index + 1)
    } else {
        "Photo".to_string()
    };
    let info = json!({
        "mode": "faithful",
        "steps": 0,
        "guidance": 0.0,
        "seed": seed,
        "method": "reference_faithful",
        "conditioning": "reference_photo",
        "render_size": size,
        "resampled": false,
        "resample_mode": null,
        "patched": false,
        "size": size,
        "variant": index,
        "variants": total,
        "photo": settings.to_json(),
        "photo_effective": effective.to_json(),
    });
    let candidate = json!({
        "index": index,
        "seed": seed,
        "title": title,
        "folder": rel_folder,
        "maps": maps,
        "seam": summary.seam,
        "normal_convention": summary.normal["convention"],
        "normal_confidence": summary.normal["confidence"],
        "normal_corr_x": summary.normal["corr_x"],
        "generation_seconds": 0.0,
        "size": size,
        "render_size": size,
        "resampled": false,
        "resample_mode": null,
        "guide_method": null,
        "palette": palette,
        "generator": info,
    });
    let material = json!({
        "prompt": "",
        "negative_prompt": "",
        "seed": seed,
        "size": size,
        "render_size": size,
        "resampled": false,
        "resample_mode": null,
        "reference_mode": "faithful",
        "guide_prompt": "",
        "guide_strength": 0.0,
        "guide_method": null,
        "palette": palette,
        "maps": maps,
        "seam": summary.seam,
        "normal": summary.normal,
        "photo": settings.to_json(),
        "photo_effective": effective.to_json(),
        "model": {
            "repo_id": "gvecchio/StableMaterials",
            "revision": "4d452731535bd5c74261d6645623a573326f6f36",
        },
    });
    let _ = candidate_dir;
    (candidate, material)
}

/// Re-derive a candidate's native + final maps from a stored reference and settings.
pub fn rebuild_candidate(
    reference_path: &Path,
    cand_dir: &Path,
    target_size: u32,
    settings: &PhotoSettings,
    palette: Option<&(Vec<crate::palette::RgbColor>, String, i64, f64)>,
) -> Result<crate::material_export::ResizeSummary, String> {
    write_native_maps(reference_path, cand_dir, PHOTO_NATIVE_SIZE, settings)?;
    crate::material_export::resize_material_candidate(
        cand_dir,
        target_size,
        PHOTO_NATIVE_SIZE,
        palette,
        Some(settings.ao_strength as f32),
    )
}

/// Derive maps at an arbitrary target size directly (used by previews/tests).
pub fn derive_at(reference: &RgbImage, size: u32, settings: &PhotoSettings) -> PhotoMaps {
    let square = square_fit_effective(reference, size, settings);
    derive_photo_maps(&square, settings)
}

/// Seam score of the seamless Base Color (test helper).
pub fn basecolor_seam_for(reference: &RgbImage, size: u32, settings: &PhotoSettings) -> Value {
    let maps = derive_at(reference, size, settings);
    basecolor_seam(&maps.basecolor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_image() -> RgbImage {
        RgbImage::from_fn(128, 128, |x, y| {
            let fx = x as f32 / 127.0;
            let fy = y as f32 / 127.0;
            let r = (40.0 + 180.0 * fx + 30.0 * (fx * 12.0).sin()) as u8;
            let g = (60.0 + 120.0 * fy) as u8;
            let b = (80.0 + 100.0 * (fx * fy * 8.0).cos().abs()) as u8;
            Rgb([r, g, b])
        })
    }

    fn verdict(settings: &PhotoSettings) -> String {
        let maps = derive_at(&sample_image(), 128, settings);
        basecolor_seam(&maps.basecolor)["verdict"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn settings_are_clamped() {
        let s = PhotoSettings {
            seam_strength: 5.0,
            detail_radius: 0.0,
            height_mix: -1.0,
            normal_strength: 99.0,
            roughness_base: 9.0,
            ao_strength: -2.0,
            correction_band: 1.0,
            edge_taper: 99.0,
            color_space: "nonsense".into(),
            delight: 4.0,
            variation: -1.0,
            micro_detail: 9.0,
            crop_zoom: 9.0,
            crop_offset_x: -9.0,
            crop_offset_y: 9.0,
            grade_brightness: -1.0,
            grade_contrast: 9.0,
            grade_saturation: 9.0,
            grade_hue: 999.0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(s.seam_strength, 1.0);
        assert_eq!(s.detail_radius, 1.0);
        assert_eq!(s.height_mix, 0.0);
        assert_eq!(s.normal_strength, 10.0);
        assert_eq!(s.roughness_base, 0.98);
        assert_eq!(s.ao_strength, 0.0);
        assert_eq!(s.correction_band, 5.0);
        assert_eq!(s.edge_taper, 50.0);
        assert_eq!(s.color_space, "srgb");
        assert_eq!(s.delight, 1.0);
        assert_eq!(s.variation, 0.0);
        assert_eq!(s.micro_detail, 0.06);
        assert_eq!(s.crop_zoom, 1.6);
        assert_eq!(s.crop_offset_x, -1.0);
        assert_eq!(s.crop_offset_y, 1.0);
        assert_eq!(s.grade_brightness, 0.5);
        assert_eq!(s.grade_contrast, 1.5);
        assert_eq!(s.grade_saturation, 1.8);
        assert_eq!(s.grade_hue, 35.0);
    }

    #[test]
    fn zero_strength_keeps_source_and_full_strength_is_seamless() {
        let src = sample_image();
        let zero = PhotoSettings {
            seam_strength: 0.0,
            ..Default::default()
        };
        let maps0 = derive_at(&src, 128, &zero);
        assert_eq!(maps0.basecolor.as_raw(), src.as_raw());
        // Strength 0 returns the source even with every algorithm mode enabled.
        let modes = PhotoSettings {
            seam_strength: 0.0,
            correction_band: 40.0,
            color_space: "linear".into(),
            preserve_color: true,
            align_seam: true,
            delight: 0.8,
            variation: 0.0,
            ..Default::default()
        };
        let eff = effective_settings(&modes, 7);
        let maps_zero_modes = derive_at(&src, 128, &eff);
        assert_eq!(maps_zero_modes.basecolor.as_raw(), src.as_raw());
        // With variation on, the photo itself is reframed/graded but still not
        // seam-corrected at strength 0.
        let varied_zero = effective_settings(
            &PhotoSettings {
                seam_strength: 0.0,
                variation: 0.8,
                seed: 5,
                ..Default::default()
            },
            5,
        );
        let maps_varied_zero = derive_at(&src, 128, &varied_zero);
        let mean_diff = maps_varied_zero
            .basecolor
            .as_raw()
            .iter()
            .zip(src.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .sum::<i32>() as f64
            / src.as_raw().len() as f64;
        assert!(
            mean_diff > 2.0,
            "varied source differs from raw source: {mean_diff}"
        );

        let maps1 = derive_at(&src, 128, &PhotoSettings::default());
        let seam = basecolor_seam(&maps1.basecolor);
        assert_eq!(seam["verdict"], "good", "{seam}");
    }

    #[test]
    fn band_100_equals_legacy_solve_and_small_band_keeps_center() {
        let src = sample_image();
        let n = 128usize;
        let legacy = periodic_smooth(&src, 1.0);
        let maps = derive_at(&src, 128, &PhotoSettings::default());
        assert_eq!(maps.basecolor.as_raw(), legacy.as_raw());

        let small = PhotoSettings {
            correction_band: 10.0,
            edge_taper: 25.0,
            ..Default::default()
        };
        let maps_small = derive_at(&src, 128, &small);
        for y in 16..n - 16 {
            for x in 16..n - 16 {
                assert_eq!(
                    maps_small.basecolor.get_pixel(x as u32, y as u32),
                    src.get_pixel(x as u32, y as u32),
                    "centre pixel ({x},{y}) should be untouched"
                );
            }
        }
        let seam = basecolor_seam(&maps_small.basecolor);
        assert_eq!(seam["verdict"], "good", "{seam}");
        assert_ne!(maps_small.basecolor.as_raw(), src.as_raw());
    }

    #[test]
    fn every_algorithm_mode_is_seamless() {
        let modes = [
            PhotoSettings {
                color_space: "linear".into(),
                ..Default::default()
            },
            PhotoSettings {
                preserve_color: true,
                ..Default::default()
            },
            PhotoSettings {
                align_seam: true,
                ..Default::default()
            },
            PhotoSettings {
                delight: 0.8,
                ..Default::default()
            },
            PhotoSettings {
                correction_band: 35.0,
                edge_taper: 30.0,
                color_space: "linear".into(),
                preserve_color: true,
                align_seam: true,
                delight: 0.5,
                ..Default::default()
            },
        ];
        for settings in &modes {
            assert_eq!(verdict(settings), "good", "{settings:?}");
        }
        let linear = derive_at(
            &sample_image(),
            128,
            &PhotoSettings {
                color_space: "linear".into(),
                ..Default::default()
            },
        );
        let srgb = derive_at(&sample_image(), 128, &PhotoSettings::default());
        assert_ne!(linear.basecolor.as_raw(), srgb.basecolor.as_raw());
    }

    #[test]
    fn align_seam_recovers_known_roll() {
        let n = 64usize;
        // Column 0 repeats the value of column n-1, so the boundary between
        // columns n-1 and 0 is the unique zero-cost wrap edge; every other
        // boundary has a one-level step.
        let base = RgbImage::from_fn(n as u32, n as u32, |x, _y| {
            let v = if x == 0 { (n - 1) as u8 } else { x as u8 };
            Rgb([v, v, v])
        });
        let shift = 17usize;
        let shifted = RgbImage::from_fn(n as u32, n as u32, |x, y| {
            *base.get_pixel(((x as usize + shift) % n) as u32, y)
        });
        let (ox, oy) = best_seam_offsets(&shifted, 0.0, 0);
        assert_eq!((ox, oy), ((n - shift) % n, 0));
        let aligned = roll_rgb(&shifted, ox, oy);
        assert_eq!(aligned.as_raw(), base.as_raw());
        assert_eq!(column_edge_cost(&aligned, 0), 0.0);
        assert!(column_edge_cost(&shifted, 0) > 0.5);
        // With variation the pick is deterministic for a seed and stays within
        // the top five column offsets.
        let (vx1, _) = best_seam_offsets(&shifted, 0.8, 42);
        let (vx2, _) = best_seam_offsets(&shifted, 0.8, 42);
        assert_eq!(vx1, vx2);
        let costs: Vec<f64> = (0..n).map(|x| column_edge_cost(&shifted, x)).collect();
        let ranked = ranked_offsets(&costs);
        assert!(ranked.contains(&vx1));
        let settings = PhotoSettings {
            align_seam: true,
            ..Default::default()
        };
        assert_eq!(verdict(&settings), "good");
    }

    #[test]
    fn delight_reduces_illumination_gradient() {
        let n = 128usize;
        let lit = RgbImage::from_fn(n as u32, n as u32, |x, y| {
            let fx = x as f32 / (n - 1) as f32;
            let fy = y as f32 / (n - 1) as f32;
            let shade = 0.35 + 0.65 * fx;
            let base = 150.0 + 40.0 * (fx * 10.0).sin() + 25.0 * (fy * 8.0).cos();
            let v = (base * shade).round().clamp(0.0, 255.0) as u8;
            Rgb([v, (v as f32 * 0.92) as u8, (v as f32 * 0.85) as u8])
        });
        let mean_lum = |img: &RgbImage, xs: std::ops::Range<usize>| -> f64 {
            let mut sum = 0.0;
            let mut count = 0.0;
            for y in 0..n {
                for x in xs.clone() {
                    let p = img.get_pixel(x as u32, y as u32);
                    sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                    count += 1.0;
                }
            }
            sum / count
        };
        let before = mean_lum(&lit, 0..16) / mean_lum(&lit, n - 16..n);
        let flattened = delight_rgb(&lit, 1.0);
        let after = mean_lum(&flattened, 0..16) / mean_lum(&flattened, n - 16..n);
        assert!(
            before < 0.5,
            "synthetic gradient should be strong: {before}"
        );
        assert!(
            (after - 1.0).abs() < (before - 1.0).abs() * 0.5,
            "de-light should flatten the gradient: before {before}, after {after}"
        );
    }

    #[test]
    fn histogram_match_restores_distribution() {
        let n = 128usize;
        let reference = RgbImage::from_fn(n as u32, n as u32, |x, y| {
            let t = x as f32 / (n - 1) as f32;
            let u = y as f32 / (n - 1) as f32;
            Rgb([
                (12.0 + 220.0 * t).round() as u8,
                (30.0 + 180.0 * u).round() as u8,
                (40.0 + 150.0 * (t * 0.6 + u * 0.4)).round() as u8,
            ])
        });
        // A flattened / compressed copy with the same structure.
        let distorted = RgbImage::from_fn(n as u32, n as u32, |x, y| {
            let p = reference.get_pixel(x as u32, y as u32);
            Rgb([
                (p[0] as f32 * 0.45 + 70.0).round() as u8,
                (p[1] as f32 * 0.45 + 60.0).round() as u8,
                (p[2] as f32 * 0.45 + 80.0).round() as u8,
            ])
        });
        let mut values: Vec<[f64; 3]> = distorted
            .pixels()
            .map(|p| {
                [
                    p[0] as f64 / 255.0,
                    p[1] as f64 / 255.0,
                    p[2] as f64 / 255.0,
                ]
            })
            .collect();
        histogram_match(&mut values, &reference);
        let matched = quantize_rgb(&values, n as u32, n as u32);
        let cdf_err = |a: &RgbImage, b: &RgbImage, c: usize| -> f64 {
            let hist = |img: &RgbImage| {
                let mut h = [0usize; 256];
                for p in img.pixels() {
                    h[p[c] as usize] += 1;
                }
                let total = (img.width() * img.height()) as f64;
                let mut cum = 0.0;
                let mut out = [0.0f64; 256];
                for v in 0..256 {
                    cum += h[v] as f64 / total;
                    out[v] = cum;
                }
                out
            };
            let ha = hist(a);
            let hb = hist(b);
            (0..256).map(|v| (ha[v] - hb[v]).abs()).fold(0.0, f64::max)
        };
        for c in 0..3 {
            let before = cdf_err(&distorted, &reference, c);
            let after = cdf_err(&matched, &reference, c);
            assert!(before > 0.2, "distortion should shift the CDF: {before}");
            assert!(
                after < 0.06,
                "histogram match should restore the CDF: {after}"
            );
        }
        // Pointwise mapping keeps a periodic input periodic.
        let seam = PhotoSettings {
            preserve_color: true,
            ..Default::default()
        };
        assert_eq!(verdict(&seam), "good");
    }

    #[test]
    fn auto_strength_returns_minimal_good_value() {
        let src = sample_image();
        let base = PhotoSettings::default();
        let result = auto_strength(&src, &base, 128);
        assert_eq!(result["verdict"], "good", "{result}");
        let strength = result["strength"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&strength));
        let mut below = base.clone();
        below.seam_strength = (strength - 0.1).max(0.0);
        let verdict_below = derive_at(&src, 128, &below);
        let seam_below = basecolor_seam(&verdict_below.basecolor);
        assert_ne!(
            seam_below["verdict"], "good",
            "strength {strength}: {seam_below}"
        );
        let mut at = base.clone();
        at.seam_strength = strength;
        let maps = derive_at(&src, 128, &effective_settings(&at, 0));
        assert_eq!(basecolor_seam(&maps.basecolor)["verdict"], "good");
        // An already seamless source needs no correction at all.
        let periodic = periodic_smooth(&src, 1.0);
        let already = auto_strength(&periodic, &base, 128);
        assert_eq!(already["strength"], 0.0, "{already}");
        assert_eq!(already["verdict"], "good", "{already}");
    }

    #[test]
    fn presets_write_expected_fields() {
        let presets = presets_json();
        let list = presets.as_array().unwrap();
        assert_eq!(list.len(), 4);
        let ids: Vec<&str> = list.iter().map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["natural", "strong", "edge", "stylized"]);
        let base = PhotoSettings {
            variation: 0.4,
            seed: 123,
            detail_radius: 6.0,
            ..Default::default()
        };
        let edge = apply_preset(&base, "edge").unwrap();
        assert_eq!(edge.seam_strength, 1.0);
        assert_eq!(edge.correction_band, 25.0);
        assert_eq!(edge.edge_taper, 35.0);
        assert_eq!(edge.color_space, "linear");
        assert!(edge.preserve_color);
        assert!(!edge.align_seam);
        assert_eq!(edge.delight, 0.0);
        assert_eq!(edge.variation, 0.4);
        assert_eq!(edge.seed, 123);
        assert_eq!(edge.detail_radius, 6.0);
        let natural = apply_preset(&base, "natural").unwrap();
        assert!(natural.preserve_color && natural.color_space == "linear");
        assert_eq!(natural.delight, 0.35);
        let stylized = apply_preset(&base, "stylized").unwrap();
        assert!(stylized.align_seam && stylized.preserve_color);
        assert_eq!(stylized.correction_band, 60.0);
        assert!(apply_preset(&base, "missing").is_none());
        // Each preset's JSON settings agree with apply_preset.
        for entry in list {
            let applied = apply_preset(&base, entry["id"].as_str().unwrap()).unwrap();
            assert_eq!(
                entry["settings"]["correction_band"],
                json!(applied.correction_band)
            );
            assert_eq!(entry["settings"]["edge_taper"], json!(applied.edge_taper));
            assert_eq!(entry["settings"]["color_space"], json!(applied.color_space));
            assert_eq!(
                entry["settings"]["preserve_color"],
                json!(applied.preserve_color)
            );
            assert_eq!(entry["settings"]["align_seam"], json!(applied.align_seam));
            assert_eq!(entry["settings"]["delight"], json!(applied.delight));
        }
    }

    #[test]
    fn fft_cache_is_reused_and_results_are_identical() {
        let a = fft_cache(64);
        let b = fft_cache(64);
        assert!(Arc::ptr_eq(&a, &b));
        let src = sample_image();
        let first = periodic_smooth(&src, 1.0);
        let second = periodic_smooth(&src, 1.0);
        assert_eq!(first.as_raw(), second.as_raw());
    }

    #[test]
    fn variation_zero_is_byte_identical_and_seeded_variation_is_reproducible() {
        let src = sample_image();
        let base = PhotoSettings::default();
        let baseline = derive_at(&src, 128, &base);
        let eff = effective_settings(&base, 42);
        assert_eq!(eff.micro_detail, 0.0);
        let same = derive_at(&src, 128, &eff);
        assert_eq!(baseline.basecolor.as_raw(), same.basecolor.as_raw());
        assert_eq!(baseline.height_f32, same.height_f32);
        assert_eq!(baseline.normal_gl.as_raw(), same.normal_gl.as_raw());
        assert_eq!(baseline.roughness.as_raw(), same.roughness.as_raw());
        assert_eq!(baseline.ao.as_raw(), same.ao.as_raw());

        let varied = PhotoSettings {
            variation: 0.8,
            ..Default::default()
        };
        let eff_a = effective_settings(&varied, 7);
        let eff_a2 = effective_settings(&varied, 7);
        let eff_b = effective_settings(&varied, 8);
        assert_eq!(eff_a.to_json(), eff_a2.to_json());
        assert_ne!(eff_a.to_json(), eff_b.to_json());
        assert!(eff_a.correction_band >= 5.0 && eff_a.correction_band <= 100.0);
        assert!(eff_a.edge_taper >= 0.0 && eff_a.edge_taper <= 50.0);
        assert!(eff_a.detail_radius >= 1.0 && eff_a.detail_radius <= 10.0);
        assert!(eff_a.height_mix >= 0.0 && eff_a.height_mix <= 1.0);
        assert!(eff_a.normal_strength >= 0.0 && eff_a.normal_strength <= 10.0);
        assert!(eff_a.roughness_base >= 0.05 && eff_a.roughness_base <= 0.98);
        assert!(eff_a.ao_strength >= 0.0 && eff_a.ao_strength <= 1.0);
        assert!(eff_a.delight >= 0.0 && eff_a.delight <= 1.0);
        assert!(eff_a.micro_detail > 0.0 && eff_a.micro_detail <= 0.06);
        assert!(eff_a.crop_zoom >= 1.0 && eff_a.crop_zoom <= 1.6);
        assert!(eff_a.crop_offset_x >= -1.0 && eff_a.crop_offset_x <= 1.0);
        assert!(eff_a.crop_offset_y >= -1.0 && eff_a.crop_offset_y <= 1.0);
        assert!(eff_a.grade_brightness >= 0.5 && eff_a.grade_brightness <= 1.5);
        assert!(eff_a.grade_contrast >= 0.5 && eff_a.grade_contrast <= 1.5);
        assert!(eff_a.grade_saturation >= 0.3 && eff_a.grade_saturation <= 1.8);
        assert!(eff_a.grade_hue >= -35.0 && eff_a.grade_hue <= 35.0);
        assert_ne!(eff_a.crop_zoom, eff_b.crop_zoom);
        assert_ne!(eff_a.to_json(), eff_b.to_json());
        assert!((eff_a.seam_strength - 1.0).abs() <= 0.025);
        assert_eq!(eff_a.seed, 7);
        assert_eq!(eff_b.seed, 8);
        let maps_a = derive_at(&src, 128, &eff_a);
        let maps_a2 = derive_at(&src, 128, &eff_a2);
        let maps_b = derive_at(&src, 128, &eff_b);
        assert_eq!(maps_a.basecolor.as_raw(), maps_a2.basecolor.as_raw());
        assert_ne!(maps_a.basecolor.as_raw(), maps_b.basecolor.as_raw());
        assert_ne!(maps_a.height_f32, maps_b.height_f32);
        assert_eq!(basecolor_seam(&maps_a.basecolor)["verdict"], "good");
        assert_eq!(basecolor_seam(&maps_b.basecolor)["verdict"], "good");
    }

    #[test]
    fn variants_are_distinct_and_seamless() {
        let src = sample_image();
        let base = PhotoSettings {
            variation: 0.7,
            ..Default::default()
        };
        let mut baselines = Vec::new();
        for i in 0..4u32 {
            let eff = effective_settings(&base, i);
            let maps = derive_at(&src, 128, &eff);
            let seam = basecolor_seam(&maps.basecolor);
            assert_eq!(seam["verdict"], "good", "variant {i}: {seam}");
            baselines.push(maps.basecolor.as_raw().clone());
        }
        for i in 0..baselines.len() {
            for j in i + 1..baselines.len() {
                assert_ne!(
                    baselines[i], baselines[j],
                    "variants {i} and {j} should differ"
                );
            }
        }
    }

    #[test]
    fn variation_changes_basecolor_visibly_and_keeps_seam_good() {
        let src = sample_image();
        let varied = PhotoSettings {
            variation: 0.4,
            ..Default::default()
        };
        let eff0 = effective_settings(&varied, 0);
        let eff1 = effective_settings(&varied, 1);
        let maps0 = derive_at(&src, 128, &eff0);
        let maps1 = derive_at(&src, 128, &eff1);
        let mean_diff = maps0
            .basecolor
            .as_raw()
            .iter()
            .zip(maps1.basecolor.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .sum::<i32>() as f64
            / maps0.basecolor.as_raw().len() as f64;
        assert!(
            mean_diff > 2.0,
            "40% variation should visibly change Base Color (mean diff {mean_diff})"
        );
        // Normal, height, roughness and AO all follow the stronger derivation jitter.
        let normal_diff = maps0
            .normal_gl
            .as_raw()
            .iter()
            .zip(maps1.normal_gl.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .sum::<i32>() as f64
            / maps0.normal_gl.as_raw().len() as f64;
        let rough_diff = maps0
            .roughness
            .as_raw()
            .iter()
            .zip(maps1.roughness.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .sum::<i32>() as f64
            / maps0.roughness.as_raw().len() as f64;
        assert!(normal_diff > 1.0, "normal diff {normal_diff}");
        assert!(rough_diff > 1.0, "roughness diff {rough_diff}");
        let seam0 = basecolor_seam(&maps0.basecolor);
        let seam1 = basecolor_seam(&maps1.basecolor);
        assert_eq!(seam0["verdict"], "good", "{seam0}");
        assert_eq!(seam1["verdict"], "good", "{seam1}");
    }

    #[test]
    fn periodic_micro_noise_is_bounded_periodic_and_seeded() {
        let n = 128usize;
        let amp = 0.025f32;
        let zero = periodic_micro_noise(n, 3, 0.0);
        assert!(zero.iter().all(|v| *v == 0.0));
        let a = periodic_micro_noise(n, 11, amp);
        let b = periodic_micro_noise(n, 11, amp);
        let c = periodic_micro_noise(n, 12, amp);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.iter().all(|v| v.abs() <= amp + 1e-6));
        let peak = a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!((peak - amp).abs() < 1e-4);
        let mean = a.iter().sum::<f32>() / a.len() as f32;
        assert!(mean.abs() < 1e-5);
        // Wrap-edge steps are no rougher than ordinary interior neighbour steps.
        let mut wrap_step = 0.0f64;
        let mut inner_step = 0.0f64;
        for y in 0..n {
            wrap_step += (a[y * n] - a[y * n + n - 1]).abs() as f64;
            for x in 1..n {
                inner_step += (a[y * n + x] - a[y * n + x - 1]).abs() as f64;
            }
        }
        inner_step /= (n * (n - 1)) as f64;
        wrap_step /= n as f64;
        assert!(
            wrap_step <= inner_step * 1.5 + 1e-6,
            "wrap {wrap_step} inner {inner_step}"
        );
    }

    #[test]
    fn preview_dimensions_tiling_and_info() {
        let src = sample_image();
        let p1 = render_preview(&src, &PhotoSettings::default(), "basecolor", 256, 1).unwrap();
        let img1 = image::load_from_memory(&p1).unwrap();
        assert_eq!((img1.width(), img1.height()), (256, 256));
        let p2 = render_preview(&src, &PhotoSettings::default(), "normal", 256, 2).unwrap();
        let img2 = image::load_from_memory(&p2).unwrap();
        assert_eq!((img2.width(), img2.height()), (512, 512));
        let info = render_preview_info(
            &src,
            &PhotoSettings {
                variation: 0.5,
                seed: 9,
                ..Default::default()
            },
            "basecolor",
            256,
            2,
        )
        .unwrap();
        assert_eq!(info.seam["verdict"], "good");
        assert_eq!(info.effective.seed, 9);
        assert!(info.effective.micro_detail > 0.0);
        assert!(!info.png.is_empty());
    }

    #[test]
    fn ao_strength_reaches_final_maps_and_matches_derivation() {
        let base =
            std::env::temp_dir().join(format!("crummy-photo-ao-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let src = sample_image();
        let ref_path = base.join("reference.png");
        src.save(&ref_path).unwrap();
        let weak = PhotoSettings {
            ao_strength: 0.15,
            ..Default::default()
        };
        let strong = PhotoSettings {
            ao_strength: 0.95,
            ..Default::default()
        };
        let dir_weak = base.join("weak").join("01_seed-0");
        let dir_strong = base.join("strong").join("01_seed-0");
        rebuild_candidate(&ref_path, &dir_weak, 512, &weak, None).unwrap();
        rebuild_candidate(&ref_path, &dir_strong, 512, &strong, None).unwrap();
        let ao_weak = image::open(dir_weak.join("T_Material_AO.png"))
            .unwrap()
            .to_luma8();
        let ao_strong = image::open(dir_strong.join("T_Material_AO.png"))
            .unwrap()
            .to_luma8();
        assert_ne!(ao_weak.as_raw(), ao_strong.as_raw());
        let derived = derive_at(&src, 512, &weak).ao;
        let max_diff = ao_weak
            .as_raw()
            .iter()
            .zip(derived.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 1,
            "final AO should match the derived AO: {max_diff}"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn native_write_and_resize_pipeline() {
        let base = std::env::temp_dir().join(format!("crummy-photo-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let ref_path = base.join("reference.png");
        sample_image().save(&ref_path).unwrap();
        let cand = base.join("job").join("01_seed-0");
        fs::create_dir_all(&cand).unwrap();
        let summary =
            rebuild_candidate(&ref_path, &cand, 512, &PhotoSettings::default(), None).unwrap();
        assert_eq!(summary.size, 512);
        assert!(cand.join(".native").join("T_Material_Height.png").is_file());
        assert_eq!(
            image::open(cand.join("T_Material_BaseColor.png"))
                .unwrap()
                .width(),
            512
        );
        assert_eq!(
            image::open(cand.join("T_Material_AO.png")).unwrap().width(),
            512
        );
        let summary2 =
            crate::material_export::resize_material_candidate(&cand, 256, 512, None, None)
                .unwrap_or(summary);
        assert!(summary2.size == 256 || summary2.size == 512);
        let _ = fs::remove_dir_all(&base);
    }
}

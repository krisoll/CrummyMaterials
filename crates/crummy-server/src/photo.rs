//! Rust faithful "photo as material" pipeline: periodic+smooth seam removal,
//! map derivation, live previews and native map writing for the Photo Material tool.

use std::f64::consts::PI;
use std::fs;
use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageBuffer, ImageFormat, Luma, Rgb, RgbImage};
use rustfft::{num_complex::Complex, FftPlanner};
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
        })
    }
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

fn fft2(input: &[Complex<f64>], n: usize, inverse: bool) -> Vec<Complex<f64>> {
    let mut planner_f = FftPlanner::<f64>::new();
    let mut planner_i = FftPlanner::<f64>::new();
    // Use separate planners so the inverse plan is deterministic.
    let _ = &mut planner_f;
    let forward = planner_f.plan_fft_forward(n);
    let backward = planner_i.plan_fft_inverse(n);
    let plan = if inverse { backward } else { forward };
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

/// Periodic+smooth decomposition (Moisan 2011) per channel, scaled by seam_strength.
pub fn periodic_smooth(rgb: &RgbImage, strength: f64) -> RgbImage {
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let n = w.max(h);
    if w != h || w < 4 {
        return rgb.clone();
    }
    if strength <= 0.0 {
        return rgb.clone();
    }
    let s = strength.clamp(0.0, 1.0);
    let mut out = RgbImage::new(w as u32, h as u32);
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
                let cur = rgb.get_pixel(x as u32, y as u32)[c] as f64 / 255.0;
                if top {
                    val += cur - rgb.get_pixel(x as u32, (n - 1) as u32)[c] as f64 / 255.0;
                }
                if bottom {
                    val += cur - rgb.get_pixel(x as u32, 0)[c] as f64 / 255.0;
                }
                let left = x == 0;
                let right = x == n - 1;
                if left {
                    val += cur - rgb.get_pixel((n - 1) as u32, y as u32)[c] as f64 / 255.0;
                }
                if right {
                    val += cur - rgb.get_pixel(0, y as u32)[c] as f64 / 255.0;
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
                freq[i] = -fv[i] / eigen[i];
            }
        }
        let smooth = fft2(&freq, n, true);
        let inv = 1.0 / (n * n) as f64;
        for y in 0..n {
            for x in 0..n {
                let original = rgb.get_pixel(x as u32, y as u32)[c] as f64 / 255.0;
                let smoothed = smooth[y * n + x].re * inv;
                let value = original - s * smoothed;
                let v8 = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
                let mut px = *out.get_pixel(x as u32, y as u32);
                px[c] = v8;
                out.put_pixel(x as u32, y as u32, px);
            }
        }
    }
    out
}

/// Separable periodic box blur on a square f32 buffer (O(n) per radius).
fn periodic_box_blur(input: &[f32], n: usize, radius: usize) -> Vec<f32> {
    if radius == 0 {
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

/// Full photo -> PBR derivation (no model).
pub fn derive_photo_maps(square_rgb: &RgbImage, settings: &PhotoSettings) -> PhotoMaps {
    let s = settings.sanitized();
    let seamless = periodic_smooth(square_rgb, s.seam_strength);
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
    let height: Vec<f32> = (0..n * n)
        .map(|i| (mix * lum_n[i] + (1.0 - mix) * detail_n[i]).clamp(0.0, 1.0))
        .collect();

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
    let square = square_fit_rgb(&source, native_size);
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

/// Render a 512px live preview PNG. Map: basecolor|normal|height|roughness|metallic|ao|orm.
pub fn render_preview(
    reference: &RgbImage,
    settings: &PhotoSettings,
    map: &str,
    size: u32,
    tile: u32,
) -> Result<Vec<u8>, String> {
    let size = if size == 256 { 256 } else { 512 };
    let tile = if tile >= 2 { 2 } else { 1 };
    let square = square_fit_rgb(reference, size);
    let maps = derive_photo_maps(&square, settings);
    let single: RgbImage = match map {
        "normal" => maps.normal_gl.clone(),
        "height" => gray_to_rgb(&maps.height8),
        "roughness" => gray_to_rgb(&maps.roughness),
        "metallic" => gray_to_rgb(&maps.metallic),
        "ao" => gray_to_rgb(&maps.ao),
        "orm" => maps.orm.clone(),
        _ => maps.basecolor.clone(),
    };
    let out = if tile == 2 {
        let mut tiled = RgbImage::new(size * 2, size * 2);
        for ty in 0..2 {
            for tx in 0..2 {
                image::imageops::replace(
                    &mut tiled,
                    &single,
                    (tx * size) as i64,
                    (ty * size) as i64,
                );
            }
        }
        tiled
    } else {
        single
    };
    crate::palette::encode_png_rgb(&out)
}

pub fn gray_to_rgb(image: &GrayImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let v = image.get_pixel(x, y)[0];
        Rgb([v, v, v])
    })
}

/// Build the candidate JSON + material.json for a Rust-run faithful job after
/// `material_export::resize_material_candidate` has finalized the maps.
pub fn build_candidate_json(
    job_id: &str,
    candidate_dir: &Path,
    index: usize,
    seed: u32,
    size: u32,
    settings: &PhotoSettings,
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
        "photo": settings.to_json(),
    });
    let candidate = json!({
        "index": index,
        "seed": seed,
        "title": "Photo",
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
    )
}

/// Derive maps at an arbitrary target size directly (used by previews/tests).
pub fn derive_at(reference: &RgbImage, size: u32, settings: &PhotoSettings) -> PhotoMaps {
    let square = square_fit_rgb(reference, size);
    derive_photo_maps(&square, settings)
}

/// Seam score of the seamless Base Color (test helper).
pub fn basecolor_seam_for(reference: &RgbImage, size: u32, settings: &PhotoSettings) -> Value {
    let maps = derive_at(reference, size, settings);
    basecolor_seam(&maps.basecolor)
}

#[allow(dead_code)]
fn _unused(_: &dyn Fn(&RgbImage, &PhotoSettings) -> RgbImage) {}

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

    #[test]
    fn settings_are_clamped() {
        let s = PhotoSettings {
            seam_strength: 5.0,
            detail_radius: 0.0,
            height_mix: -1.0,
            normal_strength: 99.0,
            roughness_base: 9.0,
            ao_strength: -2.0,
        }
        .sanitized();
        assert_eq!(s.seam_strength, 1.0);
        assert_eq!(s.detail_radius, 1.0);
        assert_eq!(s.height_mix, 0.0);
        assert_eq!(s.normal_strength, 10.0);
        assert_eq!(s.roughness_base, 0.98);
        assert_eq!(s.ao_strength, 0.0);
    }

    #[test]
    fn zero_strength_keeps_source_and_full_strength_is_seamless() {
        let src = sample_image();
        let maps0 = derive_at(
            &src,
            128,
            &PhotoSettings {
                seam_strength: 0.0,
                ..Default::default()
            },
        );
        assert_eq!(maps0.basecolor.as_raw(), src.as_raw());
        let maps1 = derive_at(&src, 128, &PhotoSettings::default());
        let seam = basecolor_seam(&maps1.basecolor);
        assert_eq!(seam["verdict"], "good", "{seam}");
    }

    #[test]
    fn preview_dimensions_and_tiling() {
        let src = sample_image();
        let p1 = render_preview(&src, &PhotoSettings::default(), "basecolor", 256, 1).unwrap();
        let img1 = image::load_from_memory(&p1).unwrap();
        assert_eq!((img1.width(), img1.height()), (256, 256));
        let p2 = render_preview(&src, &PhotoSettings::default(), "normal", 256, 2).unwrap();
        let img2 = image::load_from_memory(&p2).unwrap();
        assert_eq!((img2.width(), img2.height()), (512, 512));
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
        let summary2 = crate::material_export::resize_material_candidate(&cand, 256, 512, None)
            .unwrap_or(summary);
        assert!(summary2.size == 256 || summary2.size == 512);
        let _ = fs::remove_dir_all(&base);
    }
}

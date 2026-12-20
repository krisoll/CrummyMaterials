//! Native map storage, tileable resampling, derived maps (AO/ORM/normals) and seam scoring for live resizing.

use std::fs;
use std::path::{Path, PathBuf};

use image::imageops::FilterType;
use image::{DynamicImage, GrayImage, ImageBuffer, ImageFormat, Luma, Rgb, RgbImage};
use serde_json::{json, Value};

use crate::palette::{apply_palette, RgbColor};

pub const NATIVE_DIR: &str = ".native";

pub fn basecolor_path(dir: &Path) -> PathBuf {
    dir.join("T_Material_BaseColor.png")
}

fn load_rgb(path: &Path) -> Result<RgbImage, String> {
    image::open(path)
        .map(|img| img.to_rgb8())
        .map_err(|e| format!("Could not read {}: {e}", path.display()))
}

fn load_gray8(path: &Path) -> Result<GrayImage, String> {
    image::open(path)
        .map(|img| img.to_luma8())
        .map_err(|e| format!("Could not read {}: {e}", path.display()))
}

fn load_gray16(path: &Path) -> Result<ImageBuffer<Luma<u16>, Vec<u16>>, String> {
    image::open(path)
        .map(|img| img.to_luma16())
        .map_err(|e| format!("Could not read {}: {e}", path.display()))
}

fn save16(path: &Path, image: &ImageBuffer<Luma<u16>, Vec<u16>>) -> Result<(), String> {
    DynamicImage::ImageLuma16(image.clone())
        .save_with_format(path, ImageFormat::Png)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

fn save8(path: &Path, image: &GrayImage) -> Result<(), String> {
    DynamicImage::ImageLuma8(image.clone())
        .save_with_format(path, ImageFormat::Png)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

fn save_rgb(path: &Path, image: &RgbImage) -> Result<(), String> {
    DynamicImage::ImageRgb8(image.clone())
        .save_with_format(path, ImageFormat::Png)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

fn tile3<P>(image: &ImageBuffer<P, Vec<P::Subpixel>>) -> ImageBuffer<P, Vec<P::Subpixel>>
where
    P: image::Pixel + 'static,
{
    let (w, h) = (image.width(), image.height());
    let mut out = ImageBuffer::new(w * 3, h * 3);
    for y in 0..h * 3 {
        for x in 0..w * 3 {
            out.put_pixel(x, y, *image.get_pixel(x % w, y % h));
        }
    }
    out
}

/// Resize one tileable square image (Lanczos3) using a 3x3 tiled copy so wrap seams stay intact.
pub fn resample_tileable_rgb(image: &RgbImage, target: u32) -> RgbImage {
    let w = image.width();
    if w == target && image.height() == target {
        return image.clone();
    }
    let tiled = tile3(image);
    let pad = ((w as f32 * 0.0625).round() as u32).max(8);
    let source =
        image::imageops::crop_imm(&tiled, w - pad, w - pad, w + 2 * pad, w + 2 * pad).to_image();
    let new_pad = (pad as f32 * target as f32 / w as f32).round() as u32;
    let side = target + 2 * new_pad;
    let resized = image::imageops::resize(&source, side, side, FilterType::Lanczos3);
    image::imageops::crop_imm(&resized, new_pad, new_pad, target, target).to_image()
}

pub fn resample_tileable_gray8(image: &GrayImage, target: u32) -> GrayImage {
    let w = image.width();
    if w == target && image.height() == target {
        return image.clone();
    }
    let tiled = tile3(image);
    let pad = ((w as f32 * 0.0625).round() as u32).max(8);
    let source =
        image::imageops::crop_imm(&tiled, w - pad, w - pad, w + 2 * pad, w + 2 * pad).to_image();
    let new_pad = (pad as f32 * target as f32 / w as f32).round() as u32;
    let side = target + 2 * new_pad;
    let resized = image::imageops::resize(&source, side, side, FilterType::Lanczos3);
    image::imageops::crop_imm(&resized, new_pad, new_pad, target, target).to_image()
}

pub fn resample_tileable_gray16(
    image: &ImageBuffer<Luma<u16>, Vec<u16>>,
    target: u32,
) -> ImageBuffer<Luma<u16>, Vec<u16>> {
    let w = image.width();
    if w == target && image.height() == target {
        return image.clone();
    }
    let tiled = tile3(image);
    let pad = ((w as f32 * 0.0625).round() as u32).max(8);
    let source =
        image::imageops::crop_imm(&tiled, w - pad, w - pad, w + 2 * pad, w + 2 * pad).to_image();
    let new_pad = (pad as f32 * target as f32 / w as f32).round() as u32;
    let side = target + 2 * new_pad;
    let resized = image::imageops::resize(&source, side, side, FilterType::Lanczos3);
    image::imageops::crop_imm(&resized, new_pad, new_pad, target, target).to_image()
}

/// Resize any RGBA/RGB image (used by Background Remover output resizing) with Lanczos3.
pub fn resize_rgb(image: &RgbImage, w: u32, h: u32) -> RgbImage {
    if image.width() == w && image.height() == h {
        return image.clone();
    }
    image::imageops::resize(image, w, h, FilterType::Lanczos3)
}

pub fn resize_gray8(image: &GrayImage, w: u32, h: u32) -> GrayImage {
    if image.width() == w && image.height() == h {
        return image.clone();
    }
    image::imageops::resize(image, w, h, FilterType::Lanczos3)
}

fn periodic_box_blur(input: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 {
        return input.to_vec();
    }
    let window = (2 * radius + 1) as f32;
    // Horizontal wrap pass
    let mut temp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = &input[y * w..(y + 1) * w];
        let mut sum = 0.0f32;
        for k in -(radius as isize)..=(radius as isize) {
            let idx = k.rem_euclid(w as isize) as usize;
            sum += row[idx];
        }
        for x in 0..w {
            temp[y * w + x] = sum / window;
            let out_idx = (x as isize - radius as isize).rem_euclid(w as isize) as usize;
            let in_idx = (x as isize + radius as isize + 1).rem_euclid(w as isize) as usize;
            sum += row[in_idx] - row[out_idx];
        }
    }
    // Vertical wrap pass
    let mut out = vec![0.0f32; w * h];
    for x in 0..w {
        let mut sum = 0.0f32;
        for k in -(radius as isize)..=(radius as isize) {
            let idx = k.rem_euclid(h as isize) as usize;
            sum += temp[idx * w + x];
        }
        for y in 0..h {
            out[y * w + x] = sum / window;
            let out_y = (y as isize - radius as isize).rem_euclid(h as isize) as usize;
            let in_y = (y as isize + radius as isize + 1).rem_euclid(h as isize) as usize;
            sum += temp[in_y * w + x] - temp[out_y * w + x];
        }
    }
    out
}

/// Derive tileable multi-scale AO from normalized height in [0,1] (same radii/weights as Python).
pub fn derive_ao(height: &[f32], w: usize, h: usize, strength: f32) -> Vec<f32> {
    let size = (w.max(h)) as f32;
    let scale_f = size / 512.0;
    let radii = [
        ((4.0 * scale_f).round() as usize).max(1),
        ((12.0 * scale_f).round() as usize).max(2),
        ((28.0 * scale_f).round() as usize).max(4),
    ];
    let weights = [0.5f32, 0.3, 0.2];
    let mut occ = vec![0.0f32; w * h];
    for (radius, weight) in radii.iter().zip(weights.iter()) {
        let blurred = periodic_box_blur(height, w, h, *radius);
        for i in 0..occ.len() {
            occ[i] += *weight * (blurred[i] - height[i]).max(0.0);
        }
    }
    let mut sorted = occ.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((sorted.len().saturating_sub(1)) as f32 * 0.995).round() as usize;
    let scale = sorted
        .get(idx.min(sorted.len().saturating_sub(1)))
        .copied()
        .unwrap_or(0.0);
    if scale > 1e-7 {
        for v in &mut occ {
            *v = (*v / scale).clamp(0.0, 1.0);
        }
    } else {
        occ.fill(0.0);
    }
    occ.into_iter()
        .map(|v| (1.0 - strength * v).clamp(0.0, 1.0))
        .collect()
}

fn renormalize_normal(normal: &RgbImage) -> RgbImage {
    RgbImage::from_fn(normal.width(), normal.height(), |x, y| {
        let p = normal.get_pixel(x, y);
        let mut nx = p[0] as f32 / 127.5 - 1.0;
        let mut ny = p[1] as f32 / 127.5 - 1.0;
        let mut nz = p[2] as f32 / 127.5 - 1.0;
        let len = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-6);
        nx /= len;
        ny /= len;
        nz /= len;
        Rgb([
            ((nx * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((ny * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((nz * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8,
        ])
    })
}

fn flip_green(normal: &RgbImage) -> RgbImage {
    RgbImage::from_fn(normal.width(), normal.height(), |x, y| {
        let p = normal.get_pixel(x, y);
        Rgb([p[0], 255u8.saturating_sub(p[1]), p[2]])
    })
}

fn gray_to_rgb(image: &GrayImage) -> RgbImage {
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let v = image.get_pixel(x, y)[0];
        Rgb([v, v, v])
    })
}

fn seam_json(image: &RgbImage) -> Value {
    let stats = crate::postprocess::basecolor_seam(image);
    stats
}

fn ensure_native_base(cand_dir: &Path) -> Result<(), String> {
    let native = cand_dir.join(NATIVE_DIR);
    fs::create_dir_all(&native).map_err(|e| e.to_string())?;
    let src_base = {
        let source = cand_dir.join(".source").join("T_Material_BaseColor.png");
        if source.is_file() {
            source
        } else {
            basecolor_path(cand_dir)
        }
    };
    let wanted: [(&str, PathBuf); 5] = [
        ("T_Material_BaseColor.png", src_base),
        (
            "T_Material_Normal_OpenGL.png",
            cand_dir.join("T_Material_Normal_OpenGL.png"),
        ),
        (
            "T_Material_Height.png",
            cand_dir.join("T_Material_Height.png"),
        ),
        (
            "T_Material_Roughness.png",
            cand_dir.join("T_Material_Roughness.png"),
        ),
        (
            "T_Material_Metallic.png",
            cand_dir.join("T_Material_Metallic.png"),
        ),
    ];
    for (name, src) in wanted {
        let dst = native.join(name);
        if !dst.is_file() {
            if !src.is_file() {
                return Err(format!("Native map {name} is missing."));
            }
            fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Copy the untouched native maps into `.native/` right after a candidate is generated.
pub fn ensure_native_backup(cand_dir: &Path) -> Result<(), String> {
    ensure_native_base(cand_dir)
}

pub struct ResizeSummary {
    pub seam: Value,
    pub normal: Value,
    pub size: u32,
    pub render_size: u32,
}

/// Resample untouched native maps to `target`, rebuild derived maps (normals/AO/ORM),
/// re-apply palette when supplied, and write `.source` + root map files.
pub fn resize_material_candidate(
    cand_dir: &Path,
    target: u32,
    native_size: u32,
    palette: Option<&(Vec<RgbColor>, String, i64, f64)>,
    ao_strength: Option<f32>,
) -> Result<ResizeSummary, String> {
    ensure_native_base(cand_dir)?;
    let native = cand_dir.join(NATIVE_DIR);
    let t = target;

    // Base color (palette always applied after resizing, never resized after dithering)
    let base_native = load_rgb(&native.join("T_Material_BaseColor.png"))?;
    let base_resized = resample_tileable_rgb(&base_native, t);
    let source_dir = cand_dir.join(".source");
    fs::create_dir_all(&source_dir).map_err(|e| e.to_string())?;
    save_rgb(&source_dir.join("T_Material_BaseColor.png"), &base_resized)?;
    let final_base = if let Some((colors, pattern, scale, strength)) = palette {
        let dithered = apply_palette(&base_resized, colors, pattern, *scale, *strength)?;
        dithered
    } else {
        base_resized.clone()
    };
    save_rgb(&basecolor_path(cand_dir), &final_base)?;

    // Height 16-bit + 8-bit preview
    let height16_native = load_gray16(&native.join("T_Material_Height.png"))?;
    let height16 = resample_tileable_gray16(&height16_native, t);
    save16(&cand_dir.join("T_Material_Height.png"), &height16)?;
    let height8: GrayImage = ImageBuffer::from_fn(height16.width(), height16.height(), |x, y| {
        let v = height16.get_pixel(x, y)[0] as f32 / 65535.0;
        Luma([(v * 255.0).round().clamp(0.0, 255.0) as u8])
    });
    save8(&cand_dir.join("T_Material_Height_8bit.png"), &height8)?;

    // Normals: resample canonical OpenGL, renormalize, derive DirectX
    let normal_native = load_rgb(&native.join("T_Material_Normal_OpenGL.png"))?;
    let normal_gl = renormalize_normal(&resample_tileable_rgb(&normal_native, t));
    let normal_dx = flip_green(&normal_gl);
    save_rgb(&cand_dir.join("T_Material_Normal_OpenGL.png"), &normal_gl)?;
    save_rgb(&cand_dir.join("T_Material_Normal_DirectX.png"), &normal_dx)?;

    // Roughness / metallic
    let rough = resample_tileable_gray8(&load_gray8(&native.join("T_Material_Roughness.png"))?, t);
    let metal = resample_tileable_gray8(&load_gray8(&native.join("T_Material_Metallic.png"))?, t);
    save8(&cand_dir.join("T_Material_Roughness.png"), &rough)?;
    save8(&cand_dir.join("T_Material_Metallic.png"), &metal)?;

    // AO from resampled normalized height + ORM
    let height_f32: Vec<f32> = height16.pixels().map(|p| p[0] as f32 / 65535.0).collect();
    let ao_f32 = derive_ao(
        &height_f32,
        t as usize,
        t as usize,
        ao_strength.unwrap_or(0.75).clamp(0.0, 1.0),
    );
    let ao: GrayImage = ImageBuffer::from_fn(t, t, |x, y| {
        Luma([(ao_f32[(y * t + x) as usize] * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8])
    });
    save8(&cand_dir.join("T_Material_AO.png"), &ao)?;
    let orm = RgbImage::from_fn(t, t, |x, y| {
        Rgb([
            ao.get_pixel(x, y)[0],
            rough.get_pixel(x, y)[0],
            metal.get_pixel(x, y)[0],
        ])
    });
    save_rgb(&cand_dir.join("T_Material_ORM.png"), &orm)?;

    let seam = json!({
        "basecolor": seam_json(&final_base),
        "normal": seam_json(&normal_dx),
        "height": seam_json(&gray_to_rgb(&height8)),
        "roughness": seam_json(&gray_to_rgb(&rough)),
        "metallic": seam_json(&gray_to_rgb(&metal)),
    });
    let normal = json!({
        "convention": "OpenGL",
        "confidence": 1.0,
        "corr_x": 0.0,
        "corr_gl": 1.0,
        "corr_dx": -1.0,
    });
    Ok(ResizeSummary {
        seam,
        normal,
        size: t,
        render_size: native_size,
        // Palette seconds are recomputed by the caller from the palette metadata;
        // store the measured seconds in a side channel via the closure above when needed.
    })
}

pub fn read_palette_seconds_hint() -> f64 {
    0.0
}

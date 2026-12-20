//! Palette parsing, CIELAB nearest-color lookup and tileable ordered dithering.
//!
//! This is a direct port of the Python reference engine in `app/palette.py`.
//! Base Color reduction finds the two nearest palette colors in CIELAB and
//! uses a periodic threshold pattern to choose between them. The pattern
//! repeats exactly across the image, so dithered output stays tileable.

use std::collections::HashSet;
use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;

use image::{DynamicImage, GrayImage, ImageFormat, Rgb, RgbImage, Rgba};

pub const MAX_PALETTE_COLORS: usize = 256;
pub const MAX_PALETTE_BYTES: usize = 1024 * 1024;
pub const MAX_PALETTE_PIXELS: usize = 65536;
pub const PATTERNS: [&str; 5] = ["none", "bayer4", "bayer8", "dots", "noise"];
const PALETTE_BIN_BITS: usize = 6;
const N_BINS: usize = 1 << (3 * PALETTE_BIN_BITS); // 262144

pub type RgbColor = (u8, u8, u8);

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const NOISE_TEXT: &str = include_str!("noise_pattern.txt");

fn noise_matrix() -> &'static [f32] {
    static NOISE: OnceLock<Vec<f32>> = OnceLock::new();
    NOISE.get_or_init(|| {
        NOISE_TEXT
            .split_whitespace()
            .map(|v| v.parse::<f32>().expect("noise pattern value"))
            .collect()
    })
}

// ---------------------------------------------------------------------------
// Palette validation and parsing
// ---------------------------------------------------------------------------

fn validate_colors_i64(colors: &[(i64, i64, i64)]) -> Result<Vec<RgbColor>, String> {
    let mut cleaned: Vec<RgbColor> = Vec::new();
    let mut seen: HashSet<RgbColor> = HashSet::new();
    for &(r, g, b) in colors {
        let rgb = (
            r.clamp(0, 255) as u8,
            g.clamp(0, 255) as u8,
            b.clamp(0, 255) as u8,
        );
        if seen.insert(rgb) {
            cleaned.push(rgb);
        }
    }
    if cleaned.is_empty() {
        return Err("The palette contains no visible colors.".to_string());
    }
    if cleaned.len() > MAX_PALETTE_COLORS {
        return Err(format!(
            "Palette has {} colors; the maximum is {}.",
            cleaned.len(),
            MAX_PALETTE_COLORS
        ));
    }
    Ok(cleaned)
}

pub fn normalize_palette(colors: &[RgbColor]) -> Result<Vec<RgbColor>, String> {
    let converted: Vec<(i64, i64, i64)> = colors
        .iter()
        .map(|&(r, g, b)| (r as i64, g as i64, b as i64))
        .collect();
    validate_colors_i64(&converted)
}

fn validate_colors(colors: &[RgbColor]) -> Result<Vec<RgbColor>, String> {
    let mut cleaned: Vec<RgbColor> = Vec::new();
    let mut seen: HashSet<RgbColor> = HashSet::new();
    for &rgb in colors {
        if seen.insert(rgb) {
            cleaned.push(rgb);
        }
    }
    if cleaned.is_empty() {
        return Err("The palette contains no visible colors.".to_string());
    }
    if cleaned.len() > MAX_PALETTE_COLORS {
        return Err(format!(
            "Palette has {} colors; the maximum is {}.",
            cleaned.len(),
            MAX_PALETTE_COLORS
        ));
    }
    Ok(cleaned)
}

fn png_magic(data: &[u8]) -> bool {
    data.starts_with(PNG_MAGIC)
}

pub fn parse_png_palette(data: &[u8]) -> Result<Vec<RgbColor>, String> {
    let image =
        image::load_from_memory(data).map_err(|_| "Could not read the palette PNG.".to_string())?;
    let (w, h) = (image.width() as usize, image.height() as usize);
    if w * h > MAX_PALETTE_PIXELS {
        return Err(
            "Palette PNG is too large; use one pixel per color (e.g. a 16 × 1 strip).".to_string(),
        );
    }
    let rgba = image.to_rgba8();
    let has_visible = rgba.pixels().any(|p| p[3] > 0);
    let mut colors: Vec<RgbColor> = Vec::new();
    let mut seen: HashSet<RgbColor> = HashSet::new();
    for Rgba([r, g, b, a]) in rgba.pixels() {
        if has_visible && *a == 0 {
            continue;
        }
        let rgb = (*r, *g, *b);
        if seen.insert(rgb) {
            colors.push(rgb);
        }
    }
    validate_colors(&colors)
}

pub fn parse_riff_palette(data: &[u8]) -> Result<Vec<RgbColor>, String> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"PAL " {
        return Err("Invalid RIFF PAL file.".to_string());
    }
    let mut pos = 12usize;
    while pos + 8 <= data.len() {
        let chunk_id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(data.len());
        let chunk = &data[start..end];
        pos = start.saturating_add(size).saturating_add(size & 1);
        if chunk_id == b"data" {
            if chunk.len() < 4 {
                return Err("Invalid RIFF PAL data chunk.".to_string());
            }
            let count = (chunk.len() - 4) / 4;
            if count < 1 {
                return Err("The palette contains no colors.".to_string());
            }
            if count > MAX_PALETTE_COLORS {
                return Err(format!(
                    "Palette has {count} colors; the maximum is {MAX_PALETTE_COLORS}."
                ));
            }
            let colors: Vec<RgbColor> = (0..count)
                .map(|i| {
                    let o = 4 + i * 4;
                    (chunk[o], chunk[o + 1], chunk[o + 2])
                })
                .collect();
            return validate_colors(&colors);
        }
    }
    Err("RIFF PAL file has no palette data chunk.".to_string())
}

fn is_uint_token(token: &str) -> bool {
    (1..=3).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_digit())
}

pub fn parse_text_palette(text: &str) -> Result<Vec<RgbColor>, String> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').map(|l| l.trim()).collect();
    let first = lines.first().copied().unwrap_or("");

    if first.to_ascii_uppercase().starts_with("JASC-PAL") {
        // JASC-PAL: "JASC-PAL", version, count, then R G B rows.
        if lines.len() < 3 {
            return Err("Invalid JASC-PAL file.".to_string());
        }
        let count: i64 = lines[2]
            .parse()
            .map_err(|_| "Invalid JASC-PAL color count.".to_string())?;
        if count < 1 {
            return Err("The palette contains no colors.".to_string());
        }
        if count as usize > MAX_PALETTE_COLORS {
            return Err(format!(
                "Palette has {count} colors; the maximum is {MAX_PALETTE_COLORS}."
            ));
        }
        let mut colors: Vec<(i64, i64, i64)> = Vec::new();
        for line in &lines[3..] {
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 3 {
                return Err("Invalid JASC-PAL color row.".to_string());
            }
            let r = parts[0]
                .parse::<i64>()
                .map_err(|_| "Invalid JASC-PAL color value.".to_string())?;
            let g = parts[1]
                .parse::<i64>()
                .map_err(|_| "Invalid JASC-PAL color value.".to_string())?;
            let b = parts[2]
                .parse::<i64>()
                .map_err(|_| "Invalid JASC-PAL color value.".to_string())?;
            colors.push((r, g, b));
            if colors.len() >= count as usize {
                break;
            }
        }
        if colors.len() < count as usize {
            return Err("JASC-PAL file ended before all colors were read.".to_string());
        }
        return validate_colors_i64(&colors);
    }

    if first.to_ascii_uppercase().starts_with("GIMP PALETTE") {
        let mut colors: Vec<(i64, i64, i64)> = Vec::new();
        for line in &lines[1..] {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 3 {
                continue;
            }
            let (Ok(r), Ok(g), Ok(b)) = (
                parts[0].parse::<i64>(),
                parts[1].parse::<i64>(),
                parts[2].parse::<i64>(),
            ) else {
                continue;
            };
            colors.push((r, g, b));
        }
        if colors.is_empty() {
            return Err("The GIMP palette contains no colors.".to_string());
        }
        return validate_colors_i64(&colors);
    }

    // Generic text fallback: lines that start with three integers.
    let mut colors: Vec<(i64, i64, i64)> = Vec::new();
    for line in &lines {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() >= 3
            && is_uint_token(parts[0])
            && is_uint_token(parts[1])
            && is_uint_token(parts[2])
        {
            let r = parts[0].parse::<i64>().unwrap();
            let g = parts[1].parse::<i64>().unwrap();
            let b = parts[2].parse::<i64>().unwrap();
            colors.push((r, g, b));
        }
    }
    if colors.is_empty() {
        return Err("Unsupported .pal format. Use JASC-PAL, GIMP palette or RIFF PAL.".to_string());
    }
    validate_colors_i64(&colors)
}

fn decode_text(data: &[u8]) -> String {
    match std::str::from_utf8(data) {
        Ok(text) => text.strip_prefix('\u{feff}').unwrap_or(text).to_string(),
        Err(_) => data.iter().map(|&b| b as char).collect(),
    }
}

pub fn parse_palette_bytes(data: &[u8], _filename: &str) -> Result<Vec<RgbColor>, String> {
    if data.is_empty() {
        return Err("The palette file is empty.".to_string());
    }
    if data.len() > MAX_PALETTE_BYTES {
        return Err("Palette file is too large (max 1 MB).".to_string());
    }
    if png_magic(data) {
        return parse_png_palette(data);
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"PAL " {
        return parse_riff_palette(data);
    }
    parse_text_palette(&decode_text(data))
}

pub fn palette_png_bytes(colors: &[RgbColor]) -> Result<Vec<u8>, String> {
    let cleaned = validate_colors(colors)?;
    let mut image = RgbImage::new(cleaned.len() as u32, 1);
    for (x, &(r, g, b)) in cleaned.iter().enumerate() {
        image.put_pixel(x as u32, 0, Rgb([r, g, b]));
    }
    encode_png_rgb(&image)
}

pub fn read_palette_png(path: &Path) -> Result<Vec<RgbColor>, String> {
    let data = std::fs::read(path).map_err(|_| "Could not read the palette PNG.".to_string())?;
    parse_png_palette(&data)
}

pub fn encode_png_rgb(image: &RgbImage) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    DynamicImage::ImageRgb8(image.clone())
        .write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| format!("Could not encode PNG: {e}"))?;
    Ok(buf.into_inner())
}

pub fn encode_png_rgba(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(image.clone())
        .write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| format!("Could not encode PNG: {e}"))?;
    Ok(buf.into_inner())
}

pub fn encode_png_gray(image: &GrayImage) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    DynamicImage::ImageLuma8(image.clone())
        .write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| format!("Could not encode PNG: {e}"))?;
    Ok(buf.into_inner())
}

// ---------------------------------------------------------------------------
// Color science helpers
// ---------------------------------------------------------------------------

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_lab(lin: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (lin[0], lin[1], lin[2]);
    let mut x = 0.4124564 * r + 0.3575761 * g + 0.1804375 * b;
    let y = 0.2126729 * r + 0.7151522 * g + 0.0721750 * b;
    let mut z = 0.0193339 * r + 0.1191920 * g + 0.9503041 * b;
    x /= 0.95047;
    z /= 1.08883;

    #[inline]
    fn f(t: f32) -> f32 {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    }
    let fx = f(x);
    let fy = f(y);
    let fz = f(z);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

// ---------------------------------------------------------------------------
// Dither threshold patterns
// ---------------------------------------------------------------------------

/// Returns (matrix, n) where matrix is row-major n×n in [0, 1).
pub fn pattern_matrix(pattern: &str) -> Result<(Vec<f32>, usize), String> {
    match pattern {
        "bayer4" => Ok((bayer_matrix(4), 4)),
        "bayer8" => Ok((bayer_matrix(8), 8)),
        "dots" => Ok((dots_matrix(8), 8)),
        "noise" => Ok((noise_matrix().to_vec(), 64)),
        "none" => Ok((vec![0.0], 1)),
        _ => Err(format!("Unsupported dither pattern: {pattern}")),
    }
}

fn bayer_matrix(n: usize) -> Vec<f32> {
    let mut matrix = vec![0.0f32];
    let mut size = 1usize;
    while size < n {
        let next_size = size * 2;
        let mut next = vec![0.0f32; next_size * next_size];
        for r in 0..size {
            for c in 0..size {
                let m = matrix[r * size + c];
                next[r * next_size + c] = 4.0 * m;
                next[r * next_size + (c + size)] = 4.0 * m + 2.0;
                next[(r + size) * next_size + c] = 4.0 * m + 3.0;
                next[(r + size) * next_size + (c + size)] = 4.0 * m + 1.0;
            }
        }
        matrix = next;
        size = next_size;
    }
    let denom = (n * n) as f32;
    matrix.into_iter().map(|m| (m + 0.5) / denom).collect()
}

fn dots_matrix(n: usize) -> Vec<f32> {
    let center = (n - 1) as f64 / 2.0;
    let mut entries: Vec<(f64, usize, usize, usize)> = Vec::with_capacity(n * n);
    for yy in 0..n {
        for xx in 0..n {
            let dist = ((yy as f64 - center).powi(2) + (xx as f64 - center).powi(2)).sqrt();
            entries.push((dist, yy, xx, yy * n + xx));
        }
    }
    // NumPy lexsort((xx, yy, dist)): primary key dist, then yy, then xx.
    entries.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
            .then(a.2.cmp(&b.2))
    });
    let mut ranks = vec![0.0f32; n * n];
    let total = (n * n) as f32;
    for (rank, entry) in entries.into_iter().enumerate() {
        ranks[entry.3] = (rank as f32 + 0.5) / total;
    }
    ranks
}

struct PatternGrid {
    matrix: Vec<f32>,
    n: usize,
    iy: Vec<usize>,
    ix: Vec<usize>,
}

fn pattern_grid(
    pattern: &str,
    height: usize,
    width: usize,
    scale: usize,
) -> Result<PatternGrid, String> {
    let (matrix, n) = pattern_matrix(pattern)?;
    let scale_f = scale as f64;
    let ry = ((height as f64 / (n as f64 * scale_f)).round() as i64).max(1) as usize;
    let rx = ((width as f64 / (n as f64 * scale_f)).round() as i64).max(1) as usize;
    let mut iy = Vec::with_capacity(height);
    for i in 0..height {
        let v = ((i as f64 + 0.5) * ry as f64 * n as f64 / height as f64).trunc() as usize;
        iy.push(v % n);
    }
    let mut ix = Vec::with_capacity(width);
    for i in 0..width {
        let v = ((i as f64 + 0.5) * rx as f64 * n as f64 / width as f64).trunc() as usize;
        ix.push(v % n);
    }
    Ok(PatternGrid { matrix, n, iy, ix })
}

/// Periodic threshold map scaled so one pattern cell is about `scale` px.
pub fn threshold_map(
    pattern: &str,
    height: usize,
    width: usize,
    scale: usize,
    phase_y: usize,
    phase_x: usize,
) -> Result<Vec<f32>, String> {
    let grid = pattern_grid(pattern, height, width, scale)?;
    let mut out = vec![0.0f32; height * width];
    for y in 0..height {
        let row = ((grid.iy[y] + phase_y) % grid.n) * grid.n;
        for x in 0..width {
            out[y * width + x] = grid.matrix[row + (grid.ix[x] + phase_x) % grid.n];
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Palette reduction
// ---------------------------------------------------------------------------

struct PaletteLut {
    /// Indexed by 6-bit RGB bin (0..262144).
    near: Vec<u8>,
    second: Vec<u8>,
    mix: Vec<f32>,
}

fn nearest_lut(pixels: &[[u8; 3]], palette: &[RgbColor]) -> PaletteLut {
    let mut counts = vec![0u32; N_BINS];
    let mut sums = vec![[0.0f64; 3]; N_BINS];
    for p in pixels {
        let bin = bin_index(p[0], p[1], p[2]);
        counts[bin] += 1;
        sums[bin][0] += p[0] as f64;
        sums[bin][1] += p[1] as f64;
        sums[bin][2] += p[2] as f64;
    }

    let pal_lin: Vec<[f32; 3]> = palette
        .iter()
        .map(|&(r, g, b)| {
            [
                srgb_to_linear(r as f32 / 255.0),
                srgb_to_linear(g as f32 / 255.0),
                srgb_to_linear(b as f32 / 255.0),
            ]
        })
        .collect();
    let pal_lab: Vec<[f32; 3]> = pal_lin.iter().map(|&lin| linear_to_lab(lin)).collect();
    let n_pal = palette.len();

    let mut lut_near = vec![0u8; N_BINS];
    let mut lut_second = vec![0u8; N_BINS];
    let mut lut_mix = vec![0.0f32; N_BINS];

    for bin in 0..N_BINS {
        let count = counts[bin];
        if count == 0 {
            continue;
        }
        // Mean bin color in [0,1], matching the float32 pipeline of the reference.
        let inv = count as f64;
        let mean = [
            (sums[bin][0] / inv) as f32 / 255.0,
            (sums[bin][1] / inv) as f32 / 255.0,
            (sums[bin][2] / inv) as f32 / 255.0,
        ];
        let bin_lin = [
            srgb_to_linear(mean[0]),
            srgb_to_linear(mean[1]),
            srgb_to_linear(mean[2]),
        ];
        let bin_lab = linear_to_lab(bin_lin);

        if n_pal == 1 {
            continue;
        }
        let (c1, c2) = if n_pal == 2 {
            let d0 = lab_dist2(bin_lab, pal_lab[0]);
            let d1 = lab_dist2(bin_lab, pal_lab[1]);
            if d0 <= d1 {
                (0usize, 1usize)
            } else {
                (1usize, 0usize)
            }
        } else {
            let mut best1 = (f32::INFINITY, 0usize);
            let mut best2 = (f32::INFINITY, 0usize);
            for (i, &plab) in pal_lab.iter().enumerate() {
                let d = lab_dist2(bin_lab, plab);
                if d < best1.0 {
                    best2 = best1;
                    best1 = (d, i);
                } else if d < best2.0 {
                    best2 = (d, i);
                }
            }
            (best1.1, best2.1)
        };

        let v = [
            pal_lin[c2][0] - pal_lin[c1][0],
            pal_lin[c2][1] - pal_lin[c1][1],
            pal_lin[c2][2] - pal_lin[c1][2],
        ];
        let denom = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).max(1e-12);
        let proj = ((bin_lin[0] - pal_lin[c1][0]) * v[0]
            + (bin_lin[1] - pal_lin[c1][1]) * v[1]
            + (bin_lin[2] - pal_lin[c1][2]) * v[2])
            / denom;
        lut_near[bin] = c1 as u8;
        lut_second[bin] = c2 as u8;
        lut_mix[bin] = proj.clamp(0.0, 1.0);
    }

    PaletteLut {
        near: lut_near,
        second: lut_second,
        mix: lut_mix,
    }
}

#[inline]
fn bin_index(r: u8, g: u8, b: u8) -> usize {
    let shift = 8 - PALETTE_BIN_BITS;
    let mask = (1usize << PALETTE_BIN_BITS) - 1;
    (((r as usize >> shift) & mask) << (2 * PALETTE_BIN_BITS))
        | (((g as usize >> shift) & mask) << PALETTE_BIN_BITS)
        | ((b as usize >> shift) & mask)
}

#[inline]
fn lab_dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d0 = a[0] - b[0];
    let d1 = a[1] - b[1];
    let d2 = a[2] - b[2];
    d0 * d0 + d1 * d1 + d2 * d2
}

/// Reduce an RGB image to a palette with optional tileable dithering.
pub fn apply_palette(
    image: &RgbImage,
    colors: &[RgbColor],
    pattern: &str,
    scale: i64,
    strength: f64,
) -> Result<RgbImage, String> {
    let palette = validate_colors(colors)?;
    if !PATTERNS.contains(&pattern) {
        return Err(format!("Unsupported dither pattern: {pattern}"));
    }
    if !(1..=16).contains(&scale) {
        return Err("Dither scale must be between 1 and 16.".to_string());
    }
    if !(0.0..=1.0).contains(&strength) {
        return Err("Dither strength must be between 0 and 1.".to_string());
    }
    let (width, height) = (image.width() as usize, image.height() as usize);
    if width == 0 || height == 0 {
        return Ok(RgbImage::new(image.width(), image.height()));
    }
    let pal: Vec<[u8; 3]> = palette.iter().map(|&(r, g, b)| [r, g, b]).collect();
    if pal.len() == 1 {
        let c = pal[0];
        let out = vec![c; width * height];
        let flat: Vec<u8> = out.iter().flat_map(|p| p.iter().copied()).collect();
        return Ok(RgbImage::from_raw(width as u32, height as u32, flat).unwrap());
    }

    let pixels: Vec<[u8; 3]> = image.pixels().map(|p| [p[0], p[1], p[2]]).collect();
    let lut = nearest_lut(&pixels, &palette);
    let mut near = Vec::with_capacity(pixels.len());
    let mut second = Vec::with_capacity(pixels.len());
    let mut mix = Vec::with_capacity(pixels.len());
    for p in &pixels {
        let bin = bin_index(p[0], p[1], p[2]);
        near.push(lut.near[bin]);
        second.push(lut.second[bin]);
        mix.push(lut.mix[bin]);
    }

    let mut indices = vec![0u8; pixels.len()];
    if pattern != "none" && strength > 0.0 {
        let grid = pattern_grid(pattern, height, width, scale as usize)?;
        let n = grid.n;
        let mat = &grid.matrix;
        let cond: Vec<f32> = mix.iter().map(|&m| (m * strength as f32) as f32).collect();

        // Pick the periodic phase whose wrap boundary is calmest.
        let phases: Vec<(usize, usize)> = if n <= 8 {
            (0..n)
                .flat_map(|oy| (0..n).map(move |ox| (oy, ox)))
                .collect()
        } else {
            vec![
                (0, 0),
                (3, 7),
                (5, 11),
                (7, 19),
                (11, 5),
                (13, 29),
                (17, 3),
                (19, 17),
                (23, 31),
                (29, 13),
                (31, 43),
                (37, 7),
                (41, 19),
                (43, 47),
                (47, 11),
                (53, 53),
            ]
        };
        let ix_left = grid.ix[0];
        let ix_right = grid.ix[width - 1];
        let iy_top = grid.iy[0];
        let iy_bottom = grid.iy[height - 1];

        let mut best_phase = (0usize, 0usize);
        let mut best_cost: Option<f64> = None;
        for &(oy, ox) in &phases {
            let mut cost_x = 0.0f64;
            for y in 0..height {
                let row = ((grid.iy[y] + oy) % n) * n;
                let t_left = mat[row + (ix_left + ox) % n];
                let t_right = mat[row + (ix_right + ox) % n];
                let row_idx = y * width;
                let il = if cond[row_idx] > t_left {
                    second[row_idx]
                } else {
                    near[row_idx]
                };
                let ir = if cond[row_idx + width - 1] > t_right {
                    second[row_idx + width - 1]
                } else {
                    near[row_idx + width - 1]
                };
                let (cl, cr) = (pal[il as usize], pal[ir as usize]);
                cost_x += (cl[0] as f64 - cr[0] as f64).abs()
                    + (cl[1] as f64 - cr[1] as f64).abs()
                    + (cl[2] as f64 - cr[2] as f64).abs();
            }
            let top_row = ((iy_top + oy) % n) * n;
            let bottom_row = ((iy_bottom + oy) % n) * n;
            let last_row = (height - 1) * width;
            let mut cost_y = 0.0f64;
            for x in 0..width {
                let cx = (grid.ix[x] + ox) % n;
                let t_top = mat[top_row + cx];
                let t_bottom = mat[bottom_row + cx];
                let it = if cond[x] > t_top { second[x] } else { near[x] };
                let ib = if cond[last_row + x] > t_bottom {
                    second[last_row + x]
                } else {
                    near[last_row + x]
                };
                let (ct, cb) = (pal[it as usize], pal[ib as usize]);
                cost_y += (ct[0] as f64 - cb[0] as f64).abs()
                    + (ct[1] as f64 - cb[1] as f64).abs()
                    + (ct[2] as f64 - cb[2] as f64).abs();
            }
            let norm = (3 * height) as f64;
            let cost = cost_x / norm + cost_y / (3 * width) as f64;
            if best_cost.map_or(true, |b| cost < b) {
                best_cost = Some(cost);
                best_phase = (oy, ox);
            }
        }

        let (oy, ox) = best_phase;
        for y in 0..height {
            let row = ((grid.iy[y] + oy) % n) * n;
            let base = y * width;
            for x in 0..width {
                let threshold = mat[row + (grid.ix[x] + ox) % n];
                indices[base + x] = if cond[base + x] > threshold {
                    second[base + x]
                } else {
                    near[base + x]
                };
            }
        }
    } else {
        indices.copy_from_slice(&near);
    }

    let mut flat = Vec::with_capacity(width * height * 3);
    for &i in &indices {
        let c = pal[i as usize];
        flat.extend_from_slice(&c);
    }
    Ok(RgbImage::from_raw(width as u32, height as u32, flat).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn fixtures_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
    }

    #[test]
    fn palette_parity_with_python_reference() {
        let dir = fixtures_dir();
        let dims = fs::read_to_string(dir.join("palette_input.dim")).unwrap();
        let mut parts = dims.split_whitespace();
        let w: u32 = parts.next().unwrap().parse().unwrap();
        let h: u32 = parts.next().unwrap().parse().unwrap();
        let raw = fs::read(dir.join("palette_input.rgb")).unwrap();
        assert_eq!(raw.len(), (w * h * 3) as usize);
        let input = RgbImage::from_raw(w, h, raw).unwrap();

        for name in ["six", "two", "one", "many"] {
            let colors = read_palette_png(&dir.join(format!("palette_{name}.png"))).unwrap();
            assert!(!colors.is_empty());
            let cases = [
                ("none", 1i64, 1.0f64),
                ("bayer4", 1, 1.0),
                ("bayer8", 1, 1.0),
                ("dots", 2, 1.0),
                ("noise", 1, 1.0),
                ("bayer8", 1, 0.35),
                ("bayer8", 3, 1.0),
            ];
            for (pattern, scale, strength) in cases {
                let out = apply_palette(&input, &colors, pattern, scale, strength).unwrap();
                let expected_path = dir.join(format!(
                    "palette_{name}_{pattern}_s{scale}_t{:03}.rgb",
                    (strength * 100.0).round() as i64
                ));
                let expected = fs::read(&expected_path).unwrap();
                if out.as_raw() != &expected {
                    let mismatches = out
                        .as_raw()
                        .chunks_exact(3)
                        .zip(expected.chunks_exact(3))
                        .filter(|(a, b)| a != b)
                        .count();
                    let total = expected.len() / 3;
                    panic!(
                        "palette mismatch for {name}/{pattern}/s{scale}/t{strength}: {mismatches}/{total} pixels differ ({})",
                        expected_path.display()
                    );
                }
            }
        }
    }

    #[test]
    fn parses_pal_text_formats() {
        let jasc = "JASC-PAL\r\n0100\r\n3\r\n10 20 30\r\n40 50 60\r\n70 80 90\r\n";
        assert_eq!(
            parse_palette_bytes(jasc.as_bytes(), "x.pal").unwrap(),
            vec![(10, 20, 30), (40, 50, 60), (70, 80, 90)]
        );
        let gimp = "GIMP Palette\nName: Test\n# comment\n255 0 0 Red\n0 255 0 Green\n";
        assert_eq!(
            parse_palette_bytes(gimp.as_bytes(), "x.gpl").unwrap(),
            vec![(255, 0, 0), (0, 255, 0)]
        );
        let mut riff = Vec::new();
        let mut pal = Vec::new();
        pal.extend_from_slice(b"PAL ");
        let mut data = vec![0x00, 0x03, 0x00, 0x00];
        data.extend_from_slice(&[1, 2, 3, 0]);
        data.extend_from_slice(&[4, 5, 6, 0]);
        data.extend_from_slice(&[7, 8, 9, 0]);
        riff.extend_from_slice(b"RIFF");
        riff.extend_from_slice(&((4 + 8 + data.len()) as u32).to_le_bytes());
        riff.extend_from_slice(&pal);
        riff.extend_from_slice(b"data");
        riff.extend_from_slice(&(data.len() as u32).to_le_bytes());
        riff.extend_from_slice(&data);
        assert_eq!(
            parse_palette_bytes(&riff, "x.pal").unwrap(),
            vec![(1, 2, 3), (4, 5, 6), (7, 8, 9)]
        );
    }

    #[test]
    fn validates_palette_errors() {
        assert_eq!(
            normalize_palette(&[]).unwrap_err(),
            "The palette contains no visible colors."
        );
        let empty: &[u8] = b"";
        assert_eq!(
            parse_palette_bytes(empty, "x").unwrap_err(),
            "The palette file is empty."
        );
        assert_eq!(
            apply_palette(&RgbImage::new(2, 2), &[(1, 2, 3)], "bogus", 1, 1.0).unwrap_err(),
            "Unsupported dither pattern: bogus"
        );
    }

    #[test]
    fn pattern_roundtrip_is_tileable() {
        let input = RgbImage::from_fn(64, 64, |x, y| {
            Rgb([
                ((x * 4 + y * 3) % 256) as u8,
                ((y * 5 + x) % 256) as u8,
                ((x * y) % 256) as u8,
            ])
        });
        let pal = [(10u8, 20u8, 30u8), (230, 200, 170), (120, 40, 190)];
        let out = apply_palette(&input, &pal, "bayer8", 1, 1.0).unwrap();
        assert_eq!(out.dimensions(), (64, 64));
        for p in out.pixels() {
            assert!(pal
                .iter()
                .any(|c| c.0 == p[0] && c.1 == p[1] && c.2 == p[2]));
        }
    }
}

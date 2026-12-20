//! Seam scoring used by palette edits (same thresholds as `app/postprocess.py`).

use image::RgbImage;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy)]
pub struct EdgeStats {
    pub dx_seam: f64,
    pub dx_inner: f64,
    pub dy_seam: f64,
    pub dy_inner: f64,
}

/// Mean absolute differences on the wrap seam vs. ordinary interior neighbours.
pub fn edge_stats_gray(a: &[f32], w: usize, h: usize) -> EdgeStats {
    if w < 2 || h < 2 {
        return EdgeStats {
            dx_seam: 0.0,
            dx_inner: 0.0,
            dy_seam: 0.0,
            dy_inner: 0.0,
        };
    }
    let mut dx_seam = 0.0f64;
    let mut dx_inner = 0.0f64;
    let mut dy_seam = 0.0f64;
    let mut dy_inner = 0.0f64;
    for y in 0..h {
        let row = y * w;
        dx_seam += (a[row] as f64 - a[row + w - 1] as f64).abs();
        for x in 1..w {
            dx_inner += (a[row + x] as f64 - a[row + x - 1] as f64).abs();
        }
    }
    for x in 0..w {
        dy_seam += (a[x] as f64 - a[(h - 1) * w + x] as f64).abs();
        for y in 1..h {
            dy_inner += (a[y * w + x] as f64 - a[(y - 1) * w + x] as f64).abs();
        }
    }
    EdgeStats {
        dx_seam: dx_seam / h as f64,
        dx_inner: dx_inner / (h * (w - 1)) as f64,
        dy_seam: dy_seam / w as f64,
        dy_inner: dy_inner / (w * (h - 1)) as f64,
    }
}

/// Crop to multiples of `factor` and average each block (per channel).
fn block_mean_rgb(a: &[f32], w: usize, h: usize, factor: usize) -> (Vec<f32>, usize, usize) {
    let w2 = (w / factor) * factor;
    let h2 = (h / factor) * factor;
    let bw = w2 / factor;
    let bh = h2 / factor;
    let mut out = vec![0.0f32; bw * bh * 3];
    let inv = 1.0 / (factor * factor) as f32;
    for by in 0..bh {
        for bx in 0..bw {
            let mut sum = [0.0f32; 3];
            for dy in 0..factor {
                for dx in 0..factor {
                    let idx = ((by * factor + dy) * w + (bx * factor + dx)) * 3;
                    sum[0] += a[idx];
                    sum[1] += a[idx + 1];
                    sum[2] += a[idx + 2];
                }
            }
            let o = (by * bw + bx) * 3;
            out[o] = sum[0] * inv;
            out[o + 1] = sum[1] * inv;
            out[o + 2] = sum[2] * inv;
        }
    }
    (out, bw, bh)
}

/// Compare wrap-seam differences with ordinary interior neighbour differences.
pub fn seam_stats_rgb(image: &RgbImage, low_factor: usize) -> Value {
    let w = image.width() as usize;
    let h = image.height() as usize;
    if w < 2 || h < 2 {
        return json!({
            "seam_ratio": 1.0,
            "seam_ratio_low": 1.0,
            "seam_x": 0.0,
            "seam_y": 0.0,
        });
    }
    let a: Vec<f32> = image
        .pixels()
        .flat_map(|p| [p[0], p[1], p[2]])
        .map(|v| v as f32 / 255.0)
        .collect();
    let s = edge_stats_rgb(&a, w, h);
    let ratio = (s.dx_seam + s.dy_seam) / (s.dx_inner + s.dy_inner + 1e-8);

    let (low, bw, bh) = block_mean_rgb(&a, w, h, low_factor);
    let ls = edge_stats_rgb(&low, bw, bh);
    let ratio_low = (ls.dx_seam + ls.dy_seam) / (ls.dx_inner + ls.dy_inner + 1e-8);

    json!({
        "seam_ratio": round3(ratio),
        "seam_ratio_low": round3(ratio_low),
        "seam_x": round5(s.dx_seam),
        "seam_y": round5(s.dy_seam),
    })
}

fn edge_stats_rgb(a: &[f32], w: usize, h: usize) -> EdgeStats {
    if w < 2 || h < 2 {
        return EdgeStats {
            dx_seam: 0.0,
            dx_inner: 0.0,
            dy_seam: 0.0,
            dy_inner: 0.0,
        };
    }
    let mut dx_seam = 0.0f64;
    let mut dx_inner = 0.0f64;
    let mut dy_seam = 0.0f64;
    let mut dy_inner = 0.0f64;
    for y in 0..h {
        for c in 0..3 {
            let at = |x: usize| a[(y * w + x) * 3 + c] as f64;
            dx_seam += (at(0) - at(w - 1)).abs();
            for x in 1..w {
                dx_inner += (at(x) - at(x - 1)).abs();
            }
        }
    }
    for x in 0..w {
        for c in 0..3 {
            let at = |y: usize| a[(y * w + x) * 3 + c] as f64;
            dy_seam += (at(0) - at(h - 1)).abs();
            for y in 1..h {
                dy_inner += (at(y) - at(y - 1)).abs();
            }
        }
    }
    EdgeStats {
        dx_seam: dx_seam / (h * 3) as f64,
        dx_inner: dx_inner / (h * (w - 1) * 3) as f64,
        dy_seam: dy_seam / (w * 3) as f64,
        dy_inner: dy_inner / (w * (h - 1) * 3) as f64,
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round5(v: f64) -> f64 {
    (v * 100000.0).round() / 100000.0
}

pub fn seam_verdict(ratio: f64, ratio_low: f64) -> &'static str {
    if ratio <= 1.25 && ratio_low <= 1.35 {
        "good"
    } else if ratio <= 1.8 && ratio_low <= 2.0 {
        "check"
    } else {
        "bad"
    }
}

/// Return the seam stats object including the `verdict` field used by the UI.
pub fn basecolor_seam(image: &RgbImage) -> Value {
    let mut stats = seam_stats_rgb(image, 8);
    let ratio = stats["seam_ratio"].as_f64().unwrap_or(1.0);
    let ratio_low = stats["seam_ratio_low"].as_f64().unwrap_or(1.0);
    let sx = stats["seam_x"].as_f64().unwrap_or(1.0);
    let sy = stats["seam_y"].as_f64().unwrap_or(1.0);
    // A relative ratio can look bad on an almost perfectly smooth tile where
    // the interior neighbour difference is tiny. Treat an absolute wrap-edge
    // difference below ~3/255 as good: it is not visible even when tiled.
    let verdict = if sx <= 0.012 && sy <= 0.012 {
        "good"
    } else {
        seam_verdict(ratio, ratio_low)
    };
    stats["verdict"] = json!(verdict);
    stats
}

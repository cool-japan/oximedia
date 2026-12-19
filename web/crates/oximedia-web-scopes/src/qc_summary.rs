// Copyright COOLJAPAN OU (Team Kitasan). Licensed under Apache-2.0.

//! Lightweight colorist QC summary for the wasm scopes module.
//!
//! Uses 256-bin histograms (no per-pixel sort, no JSON, `f32` only) so the
//! module stays inside the size budget in `web/README.md`. Metrics match the
//! native `oximedia-scopes` `ColoristQcSummary` fields that a browser HUD
//! needs: luma distribution, zone RGB balance, chroma, and skin-tone I-line.

use crate::vectorscope::{hue, is_skin_tone};
use oximedia_web_core::{rgb_to_ycbcr, validate_rgba8, FrameDims, YcbcrMatrix};

/// Skin-tone / +I reference hue in degrees.
const SKIN_HUE: f32 = 123.0;

/// Structured QC telemetry for one RGBA8 frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QcSummary {
    /// Matrix selector (`0=BT.601`, `1=BT.709`, `2=BT.2020`).
    pub matrix: u32,
    /// `true` when legal-range thresholds were used.
    pub legal_range: bool,
    /// Minimum luma.
    pub luma_min: f32,
    /// 1st-percentile luma.
    pub luma_p01: f32,
    /// 5th-percentile luma.
    pub luma_p05: f32,
    /// Median luma.
    pub luma_median: f32,
    /// Mean luma.
    pub luma_mean: f32,
    /// 95th-percentile luma.
    pub luma_p95: f32,
    /// 99th-percentile luma.
    pub luma_p99: f32,
    /// Maximum luma.
    pub luma_max: f32,
    /// Percentage of pixels at or below the black limit.
    pub crushed_blacks_pct: f32,
    /// Percentage of pixels at or above the white limit.
    pub clipped_highlights_pct: f32,
    /// Shadow mean R/G/B.
    pub shadow_rgb: [f32; 3],
    /// Midtone mean R/G/B.
    pub midtone_rgb: [f32; 3],
    /// Highlight mean R/G/B.
    pub highlight_rgb: [f32; 3],
    /// Mean chroma magnitude.
    pub chroma_mean: f32,
    /// 95th-percentile chroma magnitude.
    pub chroma_p95: f32,
    /// Maximum chroma magnitude.
    pub chroma_max: f32,
    /// Percentage of pixels outside legal luma/chroma (or full-range codes).
    pub excursion_pct: f32,
    /// Fraction of mid-luma pixels classified as skin hue.
    pub skin_fraction: f32,
    /// Mean hue deviation from the 123° I-line among skin pixels.
    pub skin_hue_deviation: f32,
}

/// Computes [`QcSummary`] for a tightly packed RGBA8 frame.
///
/// # Errors
/// [`oximedia_web_core::CoreError`] for zero dimensions or a wrong-length frame.
#[allow(clippy::cast_precision_loss)]
pub fn analyze(
    frame: &[u8],
    fw: u32,
    fh: u32,
    matrix: YcbcrMatrix,
    legal_range: bool,
) -> Result<QcSummary, oximedia_web_core::CoreError> {
    FrameDims::new(fw as usize, fh as usize)?;
    validate_rgba8(frame, fw as usize, fh as usize)?;

    let (black, white) = if legal_range { (16u8, 235u8) } else { (0, 255) };
    let (cmin, cmax) = if legal_range { (16u8, 240u8) } else { (0, 255) };

    let mut luma_hist = [0u32; 256];
    let mut chroma_hist = [0u32; 256];
    let mut luma_sum = 0u64;
    let mut chroma_sum = 0.0f32;
    let mut chroma_max = 0.0f32;
    let mut crushed = 0u64;
    let mut clipped = 0u64;
    let mut excursion = 0u64;

    let mut shadow = [0u64; 3];
    let mut mid = [0u64; 3];
    let mut high = [0u64; 3];
    let mut shadow_n = 0u64;
    let mut mid_n = 0u64;
    let mut high_n = 0u64;

    let mut mid_luma_n = 0u64;
    let mut skin_n = 0u64;
    let mut skin_dev = 0.0f32;

    let mut n = 0u64;
    for px in frame.chunks_exact(4) {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let [y, cb, cr] = rgb_to_ycbcr(matrix, r, g, b);
        n += 1;
        luma_hist[y as usize] += 1;
        luma_sum += u64::from(y);
        if y <= black {
            crushed += 1;
        }
        if y >= white {
            clipped += 1;
        }

        let cb_c = f32::from(cb) - 128.0;
        let cr_c = f32::from(cr) - 128.0;
        let chroma = (cb_c * cb_c + cr_c * cr_c).sqrt();
        chroma_sum += chroma;
        chroma_max = chroma_max.max(chroma);
        let bin = chroma.round().clamp(0.0, 255.0) as usize;
        chroma_hist[bin] += 1;

        if y < black || y > white || cb < cmin || cb > cmax || cr < cmin || cr > cmax {
            excursion += 1;
        }

        if y <= 63 {
            shadow[0] += u64::from(r);
            shadow[1] += u64::from(g);
            shadow[2] += u64::from(b);
            shadow_n += 1;
        } else if y >= 192 {
            high[0] += u64::from(r);
            high[1] += u64::from(g);
            high[2] += u64::from(b);
            high_n += 1;
        } else {
            mid[0] += u64::from(r);
            mid[1] += u64::from(g);
            mid[2] += u64::from(b);
            mid_n += 1;
        }

        if (64..=191).contains(&y) {
            mid_luma_n += 1;
            if is_skin_tone(cb, cr) {
                skin_n += 1;
                let d = (hue(cb, cr) - SKIN_HUE).abs();
                skin_dev += d.min(360.0 - d);
            }
        }
    }

    let count = n.max(1) as f32;
    Ok(QcSummary {
        matrix: match matrix {
            YcbcrMatrix::Bt601 => 0,
            YcbcrMatrix::Bt709 => 1,
            YcbcrMatrix::Bt2020 => 2,
        },
        legal_range,
        luma_min: f32::from(hist_min(&luma_hist)),
        luma_p01: percentile(&luma_hist, n, 1.0),
        luma_p05: percentile(&luma_hist, n, 5.0),
        luma_median: percentile(&luma_hist, n, 50.0),
        luma_mean: luma_sum as f32 / count,
        luma_p95: percentile(&luma_hist, n, 95.0),
        luma_p99: percentile(&luma_hist, n, 99.0),
        luma_max: f32::from(hist_max(&luma_hist)),
        crushed_blacks_pct: crushed as f32 / count * 100.0,
        clipped_highlights_pct: clipped as f32 / count * 100.0,
        shadow_rgb: means(shadow, shadow_n),
        midtone_rgb: means(mid, mid_n),
        highlight_rgb: means(high, high_n),
        chroma_mean: chroma_sum / count,
        chroma_p95: percentile(&chroma_hist, n, 95.0),
        chroma_max,
        excursion_pct: excursion as f32 / count * 100.0,
        skin_fraction: if mid_luma_n == 0 {
            0.0
        } else {
            skin_n as f32 / mid_luma_n as f32
        },
        skin_hue_deviation: if skin_n == 0 {
            0.0
        } else {
            skin_dev / skin_n as f32
        },
    })
}

fn means(sum: [u64; 3], n: u64) -> [f32; 3] {
    if n == 0 {
        return [0.0; 3];
    }
    let d = n as f32;
    [sum[0] as f32 / d, sum[1] as f32 / d, sum[2] as f32 / d]
}

fn hist_min(hist: &[u32; 256]) -> u8 {
    hist.iter().position(|&c| c > 0).map_or(0, |i| i as u8)
}

fn hist_max(hist: &[u32; 256]) -> u8 {
    hist.iter().rposition(|&c| c > 0).map_or(0, |i| i as u8)
}

#[allow(clippy::cast_precision_loss)]
fn percentile(hist: &[u32; 256], total: u64, pct: f32) -> f32 {
    if total == 0 {
        return 0.0;
    }
    let target = (pct / 100.0) * (total.saturating_sub(1) as f32);
    let mut seen = 0u64;
    for (value, &count) in hist.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let next = seen + u64::from(count);
        if next as f32 > target {
            return value as f32;
        }
        seen = next;
    }
    255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..16 {
            v.extend_from_slice(&[r, g, b, 255]);
        }
        v
    }

    #[test]
    fn crushed_black_frame() {
        let q = analyze(&solid(0, 0, 0), 4, 4, YcbcrMatrix::Bt601, true).expect("qc");
        assert_eq!(q.luma_min, 0.0);
        assert!((q.crushed_blacks_pct - 100.0).abs() < 1e-3);
    }

    #[test]
    fn clipped_white_frame() {
        let q = analyze(&solid(255, 255, 255), 4, 4, YcbcrMatrix::Bt601, true).expect("qc");
        assert_eq!(q.luma_max, 255.0);
        assert!((q.clipped_highlights_pct - 100.0).abs() < 1e-3);
    }

    #[test]
    fn mid_gray_is_neutral() {
        let q = analyze(&solid(128, 128, 128), 4, 4, YcbcrMatrix::Bt709, true).expect("qc");
        assert!((q.luma_mean - 128.0).abs() < 1.0);
        assert!(q.chroma_mean < 1.0);
        assert_eq!(q.matrix, 1);
    }
}

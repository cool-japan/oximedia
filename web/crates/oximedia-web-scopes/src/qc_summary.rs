// Copyright COOLJAPAN OU (Team Kitasan). Licensed under Apache-2.0.

//! Lightweight colorist QC summary for the wasm scopes module.
//!
//! Uses 256-bin `u64` histograms (no per-pixel sort, no JSON). Running chroma
//! and skin-hue sums accumulate in `f64` and are reported as `f32`. Hue uses
//! the vectorscope plot convention `atan2(Cr-128, Cb-128)`. The NTSC +I axis
//! is 123° in U/V and approximately 132.5° in BT.601 Cb/Cr.

use oximedia_web_core::{rgb_to_ycbcr, validate_rgba8, FrameDims, YcbcrMatrix};

/// Canonical warm skin RGB used to place the I-line in each matrix.
const SKIN_REFERENCE_RGB: (u8, u8, u8) = (224, 172, 138);
const SKIN_HUE_TOLERANCE_DEG: f32 = 15.0;

/// Structured QC telemetry for one RGBA8 frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QcSummary {
    /// Matrix selector (`0=BT.601`, `1=BT.709`, `2=BT.2020`).
    pub matrix: u32,
    /// `true` when legal-range studio mapping was used.
    pub legal_range: bool,
    /// Minimum full-range luma.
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
    /// Maximum full-range luma.
    pub luma_max: f32,
    /// Crushed-black endpoint occupancy for the selected range.
    pub crushed_blacks_pct: f32,
    /// Clipped-highlight endpoint occupancy for the selected range.
    pub clipped_highlights_pct: f32,
    /// Shadow mean R/G/B.
    pub shadow_rgb: [f32; 3],
    /// Midtone mean R/G/B.
    pub midtone_rgb: [f32; 3],
    /// Highlight mean R/G/B.
    pub highlight_rgb: [f32; 3],
    /// Shadow sample count.
    pub shadow_count: u32,
    /// Midtone sample count.
    pub midtone_count: u32,
    /// Highlight sample count.
    pub highlight_count: u32,
    /// Mean chroma magnitude.
    pub chroma_mean: f32,
    /// 95th-percentile chroma magnitude, capped at [`Self::chroma_max`].
    pub chroma_p95: f32,
    /// Maximum chroma magnitude.
    pub chroma_max: f32,
    /// Code-range excursion percentage (not a CIE gamut measurement).
    pub code_range_excursion_pct: f32,
    /// Fraction of mid-luma pixels classified as skin hue.
    pub skin_fraction: f32,
    /// Mean hue deviation from the matrix I-line among skin pixels.
    pub skin_hue_deviation: f32,
    /// Mid-luma skin sample count.
    pub skin_sample_count: u32,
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
    let reference_hue = skin_iline_hue(matrix);

    let mut luma_hist = [0u64; 256];
    let mut chroma_hist = [0u64; 256];
    let mut luma_sum = 0u64;
    let mut chroma_sum = 0.0f64;
    let mut chroma_max = 0.0f64;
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
    let mut skin_dev = 0.0f64;

    let mut n = 0u64;
    for px in frame.as_chunks::<4>().0 {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let [y, cb, cr] = rgb_to_ycbcr(matrix, r, g, b);
        n += 1;
        luma_hist[y as usize] += 1;
        luma_sum += u64::from(y);

        let y_enc = map_luma(y, legal_range);
        let cb_enc = map_chroma(cb, legal_range);
        let cr_enc = map_chroma(cr, legal_range);
        if legal_range {
            if y_enc < black {
                crushed += 1;
            }
            if y_enc > white {
                clipped += 1;
            }
        } else {
            if y == 0 {
                crushed += 1;
            }
            if y == 255 {
                clipped += 1;
            }
        }

        let cb_c = f64::from(cb) - 128.0;
        let cr_c = f64::from(cr) - 128.0;
        let chroma = (cb_c * cb_c + cr_c * cr_c).sqrt();
        chroma_sum += chroma;
        chroma_max = chroma_max.max(chroma);
        let bin = chroma.round().clamp(0.0, 255.0) as usize;
        chroma_hist[bin] += 1;

        if y_enc < black
            || y_enc > white
            || cb_enc < cmin
            || cb_enc > cmax
            || cr_enc < cmin
            || cr_enc > cmax
        {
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
            if is_qc_skin(cb, cr, reference_hue) {
                skin_n += 1;
                let d = (cbcr_hue(cb, cr) - reference_hue).abs();
                skin_dev += f64::from(d.min(360.0 - d));
            }
        }
    }

    let count = n.max(1) as f64;
    let chroma_p95 = f64::from(percentile(&chroma_hist, n, 95)).min(chroma_max);
    Ok(QcSummary {
        matrix: matrix.as_u32(),
        legal_range,
        luma_min: f32::from(hist_min(&luma_hist)),
        luma_p01: percentile(&luma_hist, n, 1),
        luma_p05: percentile(&luma_hist, n, 5),
        luma_median: percentile(&luma_hist, n, 50),
        luma_mean: (luma_sum as f64 / count) as f32,
        luma_p95: percentile(&luma_hist, n, 95),
        luma_p99: percentile(&luma_hist, n, 99),
        luma_max: f32::from(hist_max(&luma_hist)),
        crushed_blacks_pct: (crushed as f64 / count * 100.0) as f32,
        clipped_highlights_pct: (clipped as f64 / count * 100.0) as f32,
        shadow_rgb: means(shadow, shadow_n),
        midtone_rgb: means(mid, mid_n),
        highlight_rgb: means(high, high_n),
        shadow_count: shadow_n as u32,
        midtone_count: mid_n as u32,
        highlight_count: high_n as u32,
        chroma_mean: (chroma_sum / count) as f32,
        chroma_p95: chroma_p95 as f32,
        chroma_max: chroma_max as f32,
        code_range_excursion_pct: (excursion as f64 / count * 100.0) as f32,
        skin_fraction: if mid_luma_n == 0 {
            0.0
        } else {
            (skin_n as f64 / mid_luma_n as f64) as f32
        },
        skin_hue_deviation: if skin_n == 0 {
            0.0
        } else {
            (skin_dev / skin_n as f64) as f32
        },
        skin_sample_count: skin_n as u32,
    })
}

fn map_luma(y: u8, legal: bool) -> u8 {
    if legal {
        16 + ((u16::from(y) * 219 + 127) / 255) as u8
    } else {
        y
    }
}

fn map_chroma(c: u8, legal: bool) -> u8 {
    if !legal {
        return c;
    }
    let delta = i32::from(c) - 128;
    let scaled = if delta >= 0 {
        (delta * 224 + 127) / 255
    } else {
        -(((-delta) * 224 + 127) / 255)
    };
    (128 + scaled).clamp(0, 255) as u8
}

fn cbcr_hue(cb: u8, cr: u8) -> f32 {
    let deg = (f32::from(cr) - 128.0)
        .atan2(f32::from(cb) - 128.0)
        .to_degrees();
    if deg < 0.0 {
        deg + 360.0
    } else {
        deg
    }
}

fn skin_iline_hue(matrix: YcbcrMatrix) -> f32 {
    let (r, g, b) = SKIN_REFERENCE_RGB;
    let [_, cb, cr] = rgb_to_ycbcr(matrix, r, g, b);
    cbcr_hue(cb, cr)
}

fn is_qc_skin(cb: u8, cr: u8, reference: f32) -> bool {
    let hue = cbcr_hue(cb, cr);
    let cb_c = f32::from(cb) - 128.0;
    let cr_c = f32::from(cr) - 128.0;
    let sat = ((cb_c * cb_c + cr_c * cr_c).sqrt() / 181.019_34).min(1.0);
    let d = (hue - reference).abs();
    d.min(360.0 - d) <= SKIN_HUE_TOLERANCE_DEG && (0.1..=0.6).contains(&sat)
}

fn means(sum: [u64; 3], n: u64) -> [f32; 3] {
    if n == 0 {
        return [0.0; 3];
    }
    let d = n as f32;
    [sum[0] as f32 / d, sum[1] as f32 / d, sum[2] as f32 / d]
}

fn hist_min(hist: &[u64; 256]) -> u8 {
    hist.iter().position(|&c| c > 0).map_or(0, |i| i as u8)
}

fn hist_max(hist: &[u64; 256]) -> u8 {
    hist.iter().rposition(|&c| c > 0).map_or(0, |i| i as u8)
}

/// Lower order-statistic percentile: `x[floor(pct/100 * (N-1))]`.
fn percentile(hist: &[u64; 256], total: u64, pct: u8) -> f32 {
    if total == 0 {
        return 0.0;
    }
    let rank = (total - 1).saturating_mul(u64::from(pct)) / 100;
    let mut seen = 0u64;
    for (value, &count) in hist.iter().enumerate() {
        seen += count;
        if seen > rank {
            return value as f32;
        }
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
    fn full_range_black_is_crushed() {
        let q = analyze(&solid(0, 0, 0), 4, 4, YcbcrMatrix::Bt601, false).expect("qc");
        assert_eq!(q.luma_min, 0.0);
        assert!((q.crushed_blacks_pct - 100.0).abs() < 1e-3);
    }

    #[test]
    fn legal_white_is_not_clipped_after_studio_map() {
        let q = analyze(&solid(255, 255, 255), 4, 4, YcbcrMatrix::Bt601, true).expect("qc");
        assert_eq!(q.luma_max, 255.0);
        assert_eq!(q.clipped_highlights_pct, 0.0);
        assert_eq!(q.code_range_excursion_pct, 0.0);
    }

    #[test]
    fn mid_gray_is_neutral() {
        let q = analyze(&solid(128, 128, 128), 4, 4, YcbcrMatrix::Bt709, true).expect("qc");
        assert!((q.luma_mean - 128.0).abs() < 1.0);
        assert!(q.chroma_mean < 1.0);
        assert_eq!(q.matrix, 1);
        assert_eq!(q.midtone_count, 16);
    }

    #[test]
    fn warm_skin_is_accepted_and_slate_blue_is_rejected() {
        let skin = analyze(&solid(224, 172, 138), 4, 4, YcbcrMatrix::Bt601, true).expect("qc");
        assert!(skin.skin_sample_count > 0);
        assert!(skin.skin_hue_deviation < 5.0);

        let slate = analyze(&solid(80, 92, 128), 4, 4, YcbcrMatrix::Bt601, true).expect("qc");
        assert_eq!(slate.skin_sample_count, 0);
    }
}

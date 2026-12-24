//! Machine-readable colorist QC and scope telemetry.
//!
//! Produces numeric frame metrics for automated broadcast QC, shot matching,
//! and rule-based grading without requiring callers to parse rendered RGBA
//! scope bitmaps. Conversion reuses [`crate::simd_convert::rgb_to_ycbcr_matrix`].
//!
//! Skin-tone hue uses the vectorscope plot convention `atan2(Cr-128, Cb-128)`
//! (Cb on +x, Cr upward). The public [`crate::vectorscope::calculate_hue`]
//! helper keeps its historical `atan2(Cb, Cr)` signature.
//!
//! The NTSC +I axis is 123° in the U/V plane. Mapped into the Cb/Cr plane used
//! by these scopes, that axis is approximately **132.5°** for BT.601. QC
//! measures deviation from the selected matrix's I-line, derived from a
//! canonical skin chromaticity converted with that matrix.

use crate::simd_convert::rgb_to_ycbcr_matrix;
use crate::vectorscope::calculate_saturation;
use crate::{ColorMatrix, SignalRange};
use oximedia_core::OxiResult;

/// NTSC +I axis angle in the U/V plane, in degrees.
pub const NTSC_I_AXIS_UV_DEG: f32 = 123.0;

/// BT.601 Cb/Cr mapping of the NTSC +I / skin-tone axis, in degrees.
///
/// Hue is `atan2(Cr-128, Cb-128)`. This is the reference used when a
/// matrix-specific skin chromaticity is not required.
pub const SKIN_TONE_HUE_DEG: f32 = 132.5;

/// Canonical warm skin RGB used to place the I-line in each matrix.
pub const SKIN_REFERENCE_RGB: (u8, u8, u8) = (224, 172, 138);

/// Shadow / midtone / highlight zone boundaries on 8-bit full-range luma.
const SHADOW_MAX: u8 = 63;
const HIGHLIGHT_MIN: u8 = 192;
const SKIN_HUE_TOLERANCE_DEG: f32 = 15.0;

/// Configuration for [`analyze_colorist_qc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QcConfig {
    /// RGB→YCbCr matrix. Default [`ColorMatrix::Bt601`].
    pub matrix: ColorMatrix,
    /// Full or legal range policy. Default [`SignalRange::Legal`].
    pub range: SignalRange,
}

impl Default for QcConfig {
    fn default() -> Self {
        Self {
            matrix: ColorMatrix::Bt601,
            range: SignalRange::Legal,
        }
    }
}

impl QcConfig {
    /// Build a QC config from a [`crate::ScopeConfig`], defaulting to legal range.
    #[must_use]
    pub fn from_scope_config(config: &crate::ScopeConfig) -> Self {
        Self {
            matrix: config.color_matrix,
            range: SignalRange::Legal,
        }
    }
}

/// Luma distribution statistics (full-range 8-bit conversion codes).
///
/// Percentiles use the lower order statistic `x[floor(p/100 * (N-1))]`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LumaDistribution {
    /// Minimum full-range luma.
    pub min: f64,
    /// 1st percentile.
    pub p01: f64,
    /// 5th percentile.
    pub p05: f64,
    /// Median (50th percentile).
    pub median: f64,
    /// Arithmetic mean.
    pub mean: f64,
    /// 95th percentile.
    pub p95: f64,
    /// 99th percentile.
    pub p99: f64,
    /// Maximum full-range luma.
    pub max: f64,
    /// Percentage of pixels at the selected range's black endpoint or beyond.
    ///
    /// Full range: full-range `Y == 0`. Legal: studio-mapped `Y < 16`.
    /// This is endpoint occupancy, not proof that shadow detail was lost.
    pub crushed_blacks_pct: f64,
    /// Percentage of pixels at the selected range's white endpoint or beyond.
    ///
    /// Full range: full-range `Y == 255`. Legal: studio-mapped `Y > 235`.
    pub clipped_highlights_pct: f64,
}

/// Mean RGB in one luma zone.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RgbMeans {
    /// Mean red (0–255).
    pub r: f64,
    /// Mean green (0–255).
    pub g: f64,
    /// Mean blue (0–255).
    pub b: f64,
    /// Pixel count in the zone.
    pub count: u64,
}

/// Shadow / midtone / highlight RGB channel balance.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RgbZoneBalance {
    /// Pixels with full-range luma `<= 63`.
    pub shadows: RgbMeans,
    /// Pixels with full-range luma in `64..=191`.
    pub midtones: RgbMeans,
    /// Pixels with full-range luma `>= 192`.
    pub highlights: RgbMeans,
}

/// Chroma / saturation summary.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChromaSummary {
    /// Mean chroma magnitude (`sqrt(Cb'^2 + Cr'^2)`), full-range codes.
    pub mean: f64,
    /// 95th-percentile chroma magnitude, capped at [`Self::max`].
    pub p95: f64,
    /// Maximum chroma magnitude.
    pub max: f64,
    /// Mean saturation in `0..=1` (vectorscope normalisation).
    pub mean_saturation: f64,
    /// Percentage of pixels whose range-mapped Y/Cb/Cr codes fall outside the
    /// selected encoding limits.
    ///
    /// This is a **code-range** check, not a CIE gamut measurement. Legal mode
    /// first maps full-range codes into studio swing, so in-range RGB
    /// (including 100% bars) reports 0.
    pub code_range_excursion_pct: f64,
}

/// Skin-tone I-line alignment summary.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkinToneSummary {
    /// Fraction of mid-luma pixels classified as skin hue (`0..=1`).
    pub mid_luma_skin_fraction: f64,
    /// Mean absolute hue deviation from the matrix I-line among those pixels.
    pub mean_hue_deviation_deg: f64,
    /// Number of mid-luma skin-hue pixels.
    pub sample_count: u64,
    /// I-line reference hue used for this summary, in Cb/Cr degrees.
    pub reference_hue_deg: f64,
}

/// Structured colorist QC / scope telemetry for one RGB24 frame.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ColoristQcSummary {
    /// Selected conversion matrix.
    pub matrix: ColorMatrix,
    /// Selected signal range.
    pub range: SignalRange,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Luma distribution.
    pub luma: LumaDistribution,
    /// RGB balance by luma zone.
    pub rgb_balance: RgbZoneBalance,
    /// Chroma / saturation summary.
    pub chroma: ChromaSummary,
    /// Skin-tone I-line summary.
    pub skin_tone: SkinToneSummary,
}

/// Analyse an RGB24 frame and return a structured QC summary.
///
/// # Errors
///
/// Returns an error if either dimension is zero, the RGB24 size overflows, or
/// the frame buffer is smaller than `width * height * 3`.
#[allow(clippy::cast_precision_loss)]
pub fn analyze_colorist_qc(
    frame: &[u8],
    width: u32,
    height: u32,
    config: &QcConfig,
) -> OxiResult<ColoristQcSummary> {
    let expected = crate::checked_rgb24_len(width, height)?;
    if frame.len() < expected {
        return Err(oximedia_core::OxiError::InvalidData(format!(
            "Frame data too small: expected {expected}, got {}",
            frame.len()
        )));
    }
    let pixel_count = expected / 3;
    let (black_limit, white_limit) = config.range.luma_limits();
    let (chroma_min, chroma_max) = config.range.chroma_limits();
    let reference_hue = skin_iline_hue_deg(config.matrix);

    let mut luma_hist = [0u64; 256];
    let mut chroma_hist = [0u64; 256];
    let mut luma_sum = 0u64;
    let mut chroma_sum = 0.0f64;
    let mut sat_sum = 0.0f64;
    let mut chroma_max_obs = 0.0f64;
    let mut crushed = 0u64;
    let mut clipped = 0u64;
    let mut excursion = 0u64;

    let mut shadows = ZoneAccum::default();
    let mut midtones = ZoneAccum::default();
    let mut highlights = ZoneAccum::default();

    let mut mid_luma_count = 0u64;
    let mut skin_count = 0u64;
    let mut skin_dev_sum = 0.0f64;

    for px in frame[..expected].chunks_exact(3) {
        let r = px[0];
        let g = px[1];
        let b = px[2];
        let [y, cb, cr] = rgb_to_ycbcr_matrix(r, g, b, config.matrix);

        luma_hist[y as usize] += 1;
        luma_sum += u64::from(y);

        let y_enc = config.range.map_luma(y);
        let cb_enc = config.range.map_chroma(cb);
        let cr_enc = config.range.map_chroma(cr);

        match config.range {
            SignalRange::Full => {
                if y == 0 {
                    crushed += 1;
                }
                if y == 255 {
                    clipped += 1;
                }
            }
            SignalRange::Legal => {
                if y_enc < black_limit {
                    crushed += 1;
                }
                if y_enc > white_limit {
                    clipped += 1;
                }
            }
        }

        let cb_c = f64::from(cb) - 128.0;
        let cr_c = f64::from(cr) - 128.0;
        let chroma = (cb_c * cb_c + cr_c * cr_c).sqrt();
        chroma_sum += chroma;
        sat_sum += f64::from(calculate_saturation(cb, cr));
        chroma_max_obs = chroma_max_obs.max(chroma);
        let chroma_bin = chroma.round().clamp(0.0, 255.0) as usize;
        chroma_hist[chroma_bin] += 1;

        let luma_illegal = y_enc < black_limit || y_enc > white_limit;
        let chroma_illegal = cb_enc < chroma_min
            || cb_enc > chroma_max
            || cr_enc < chroma_min
            || cr_enc > chroma_max;
        if luma_illegal || chroma_illegal {
            excursion += 1;
        }

        if y <= SHADOW_MAX {
            shadows.add(r, g, b);
        } else if y >= HIGHLIGHT_MIN {
            highlights.add(r, g, b);
        } else {
            midtones.add(r, g, b);
        }

        if (64..=191).contains(&y) {
            mid_luma_count += 1;
            if is_qc_skin_tone(cb, cr, reference_hue) {
                skin_count += 1;
                skin_dev_sum += f64::from(hue_deviation(cbcr_hue_deg(cb, cr), reference_hue));
            }
        }
    }

    let n = pixel_count as f64;
    let total = pixel_count as u64;
    let chroma_p95 = percentile_from_hist(&chroma_hist, total, 95).min(chroma_max_obs);

    Ok(ColoristQcSummary {
        matrix: config.matrix,
        range: config.range,
        width,
        height,
        luma: LumaDistribution {
            min: f64::from(hist_min(&luma_hist)),
            p01: percentile_from_hist(&luma_hist, total, 1),
            p05: percentile_from_hist(&luma_hist, total, 5),
            median: percentile_from_hist(&luma_hist, total, 50),
            mean: luma_sum as f64 / n,
            p95: percentile_from_hist(&luma_hist, total, 95),
            p99: percentile_from_hist(&luma_hist, total, 99),
            max: f64::from(hist_max(&luma_hist)),
            crushed_blacks_pct: crushed as f64 / n * 100.0,
            clipped_highlights_pct: clipped as f64 / n * 100.0,
        },
        rgb_balance: RgbZoneBalance {
            shadows: shadows.means(),
            midtones: midtones.means(),
            highlights: highlights.means(),
        },
        chroma: ChromaSummary {
            mean: chroma_sum / n,
            p95: chroma_p95,
            max: chroma_max_obs,
            mean_saturation: sat_sum / n,
            code_range_excursion_pct: excursion as f64 / n * 100.0,
        },
        skin_tone: SkinToneSummary {
            mid_luma_skin_fraction: if mid_luma_count == 0 {
                0.0
            } else {
                skin_count as f64 / mid_luma_count as f64
            },
            mean_hue_deviation_deg: if skin_count == 0 {
                0.0
            } else {
                skin_dev_sum / skin_count as f64
            },
            sample_count: skin_count,
            reference_hue_deg: f64::from(reference_hue),
        },
    })
}

/// Cb/Cr plot hue in degrees: `atan2(Cr-128, Cb-128)`, range `[0, 360)`.
#[must_use]
pub fn cbcr_hue_deg(cb: u8, cr: u8) -> f32 {
    let cb_c = f32::from(cb) - 128.0;
    let cr_c = f32::from(cr) - 128.0;
    let deg = cr_c.atan2(cb_c).to_degrees();
    if deg < 0.0 {
        deg + 360.0
    } else {
        deg
    }
}

/// I-line hue for `matrix`, from [`SKIN_REFERENCE_RGB`] converted with that matrix.
#[must_use]
pub fn skin_iline_hue_deg(matrix: ColorMatrix) -> f32 {
    let (r, g, b) = SKIN_REFERENCE_RGB;
    let [_, cb, cr] = rgb_to_ycbcr_matrix(r, g, b, matrix);
    cbcr_hue_deg(cb, cr)
}

fn is_qc_skin_tone(cb: u8, cr: u8, reference_hue: f32) -> bool {
    let hue = cbcr_hue_deg(cb, cr);
    let sat = calculate_saturation(cb, cr);
    hue_deviation(hue, reference_hue) <= SKIN_HUE_TOLERANCE_DEG && (0.1..=0.6).contains(&sat)
}

#[derive(Default)]
struct ZoneAccum {
    r: u64,
    g: u64,
    b: u64,
    count: u64,
}

impl ZoneAccum {
    fn add(&mut self, r: u8, g: u8, b: u8) {
        self.r += u64::from(r);
        self.g += u64::from(g);
        self.b += u64::from(b);
        self.count += 1;
    }

    #[allow(clippy::cast_precision_loss)]
    fn means(self) -> RgbMeans {
        if self.count == 0 {
            return RgbMeans::default();
        }
        let n = self.count as f64;
        RgbMeans {
            r: self.r as f64 / n,
            g: self.g as f64 / n,
            b: self.b as f64 / n,
            count: self.count,
        }
    }
}

fn hist_min(hist: &[u64; 256]) -> u8 {
    hist.iter().position(|&c| c > 0).map_or(0, |i| i as u8)
}

fn hist_max(hist: &[u64; 256]) -> u8 {
    hist.iter().rposition(|&c| c > 0).map_or(0, |i| i as u8)
}

/// Lower order-statistic percentile: `x[floor(pct/100 * (N-1))]`.
fn percentile_from_hist(hist: &[u64; 256], total: u64, pct: u8) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let rank = (total - 1).saturating_mul(u64::from(pct)) / 100;
    let mut seen = 0u64;
    for (value, &count) in hist.iter().enumerate() {
        seen += count;
        if seen > rank {
            return value as f64;
        }
    }
    255.0
}

fn hue_deviation(hue: f32, reference: f32) -> f32 {
    let diff = (hue - reference).abs();
    diff.min(360.0 - diff)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8, w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..(w * h) {
            v.extend_from_slice(&[r, g, b]);
        }
        v
    }

    fn full_cfg() -> QcConfig {
        QcConfig {
            matrix: ColorMatrix::Bt601,
            range: SignalRange::Full,
        }
    }

    #[test]
    fn full_range_black_is_crushed() {
        let frame = solid(0, 0, 0, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &full_cfg()).expect("qc");
        assert_eq!(summary.luma.min, 0.0);
        assert!((summary.luma.crushed_blacks_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn full_range_white_is_clipped() {
        let frame = solid(255, 255, 255, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &full_cfg()).expect("qc");
        assert_eq!(summary.luma.max, 255.0);
        assert!((summary.luma.clipped_highlights_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn legal_black_and_white_are_in_range_after_studio_map() {
        let black =
            analyze_colorist_qc(&solid(0, 0, 0, 8, 8), 8, 8, &QcConfig::default()).expect("qc");
        assert_eq!(black.luma.crushed_blacks_pct, 0.0);
        assert_eq!(black.chroma.code_range_excursion_pct, 0.0);

        let white = analyze_colorist_qc(&solid(255, 255, 255, 8, 8), 8, 8, &QcConfig::default())
            .expect("qc");
        assert_eq!(white.luma.clipped_highlights_pct, 0.0);
        assert_eq!(white.chroma.code_range_excursion_pct, 0.0);
    }

    #[test]
    fn legal_mid_gray_is_neutral() {
        let frame = solid(128, 128, 128, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!((summary.luma.mean - 128.0).abs() < 1.0);
        assert!(summary.chroma.mean < 1.0);
        assert_eq!(summary.luma.crushed_blacks_pct, 0.0);
        assert_eq!(summary.luma.clipped_highlights_pct, 0.0);
        assert_eq!(summary.chroma.code_range_excursion_pct, 0.0);
    }

    #[test]
    fn shadow_and_highlight_color_cast() {
        let w = 8u32;
        let h = 4u32;
        let mut frame = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                if x < w / 2 {
                    frame[i] = 8;
                    frame[i + 1] = 8;
                    frame[i + 2] = 40;
                } else {
                    frame[i] = 250;
                    frame[i + 1] = 220;
                    frame[i + 2] = 200;
                }
            }
        }
        let summary = analyze_colorist_qc(&frame, w, h, &QcConfig::default()).expect("qc");
        assert!(summary.rgb_balance.shadows.count > 0);
        assert!(summary.rgb_balance.highlights.count > 0);
        assert!(summary.rgb_balance.shadows.b > summary.rgb_balance.shadows.r);
        assert!(summary.rgb_balance.highlights.r > summary.rgb_balance.highlights.b);
    }

    #[test]
    fn legal_100_percent_red_is_not_a_code_range_excursion() {
        let frame = solid(255, 0, 0, 8, 8);
        let legal = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!(legal.chroma.max > 100.0);
        assert_eq!(legal.chroma.code_range_excursion_pct, 0.0);

        let full = analyze_colorist_qc(&frame, 8, 8, &full_cfg()).expect("qc");
        assert!(full.chroma.max > 100.0);
        assert_eq!(full.chroma.code_range_excursion_pct, 0.0);
    }

    #[test]
    fn warm_skin_patch_aligns_with_cbcr_i_line() {
        let frame = solid(224, 172, 138, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!(
            summary.skin_tone.mid_luma_skin_fraction > 0.9,
            "skin fraction {}",
            summary.skin_tone.mid_luma_skin_fraction
        );
        assert!(
            summary.skin_tone.mean_hue_deviation_deg < 5.0,
            "hue deviation {}",
            summary.skin_tone.mean_hue_deviation_deg
        );
        assert!(summary.skin_tone.sample_count > 0);
        assert!((summary.skin_tone.reference_hue_deg - f64::from(SKIN_TONE_HUE_DEG)).abs() < 2.0);
    }

    #[test]
    fn slate_blue_is_not_skin() {
        let frame = solid(80, 92, 128, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert_eq!(summary.skin_tone.sample_count, 0);
        assert_eq!(summary.skin_tone.mid_luma_skin_fraction, 0.0);
    }

    #[test]
    fn rejects_short_and_overflowing_frames() {
        assert!(analyze_colorist_qc(&[0, 0, 0], 8, 8, &QcConfig::default()).is_err());
        assert!(analyze_colorist_qc(&[], 0, 1, &QcConfig::default()).is_err());
        assert!(analyze_colorist_qc(&[], u32::MAX, u32::MAX, &QcConfig::default()).is_err());
        assert!(analyze_colorist_qc(&[], 65_536, 65_536, &QcConfig::default()).is_err());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn summary_round_trips_through_json() {
        let frame = solid(128, 128, 128, 4, 4);
        let summary = analyze_colorist_qc(&frame, 4, 4, &QcConfig::default()).expect("qc");
        let json = serde_json::to_string(&summary).expect("serialize");
        let back: ColoristQcSummary = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.matrix, summary.matrix);
        assert_eq!(back.range, summary.range);
        assert!((back.luma.mean - summary.luma.mean).abs() < 1e-9);
    }

    #[test]
    fn matrix_selection_is_recorded() {
        let frame = solid(180, 40, 40, 4, 4);
        for matrix in [ColorMatrix::Bt601, ColorMatrix::Bt709, ColorMatrix::Bt2020] {
            let summary = analyze_colorist_qc(
                &frame,
                4,
                4,
                &QcConfig {
                    matrix,
                    range: SignalRange::Full,
                },
            )
            .expect("qc");
            assert_eq!(summary.matrix, matrix);
            assert_eq!(summary.range, SignalRange::Full);
        }
    }

    #[test]
    fn percentile_rank_matches_lower_order_statistic() {
        let mut hist = [0u64; 256];
        hist[0] = 1;
        hist[255] = 1;
        assert_eq!(percentile_from_hist(&hist, 2, 50), 0.0);
        assert_eq!(percentile_from_hist(&hist, 2, 100), 255.0);
    }
}

//! Machine-readable colorist QC and scope telemetry.
//!
//! Produces numeric frame metrics for automated broadcast QC, shot matching,
//! and rule-based grading without requiring callers to parse rendered RGBA
//! scope bitmaps. Conversion reuses [`crate::simd_convert::rgb_to_ycbcr_matrix`];
//! skin-tone classification reuses [`crate::vectorscope::is_skin_tone`] and
//! [`crate::vectorscope::calculate_hue`].

use crate::clipping_detector::{detect_clipping, ClippingConfig};
use crate::simd_convert::rgb_to_ycbcr_matrix;
use crate::vectorscope::{calculate_hue, calculate_saturation, is_skin_tone};
use crate::{ColorMatrix, SignalRange};
use oximedia_core::OxiResult;

/// Broadcast skin-tone / +I reference hue in degrees.
pub const SKIN_TONE_HUE_DEG: f32 = 123.0;

/// Shadow / midtone / highlight zone boundaries on 8-bit luma.
const SHADOW_MAX: u8 = 63;
const HIGHLIGHT_MIN: u8 = 192;

/// Configuration for [`analyze_colorist_qc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct QcConfig {
    /// RGB→YCbCr matrix. Default [`ColorMatrix::Bt601`].
    pub matrix: ColorMatrix,
    /// Full or legal range for crush / clip / excursion thresholds.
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

/// Luma distribution statistics (8-bit code values).
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LumaDistribution {
    /// Minimum luma.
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
    /// Maximum luma.
    pub max: f64,
    /// Percentage of pixels at or below the range black limit.
    pub crushed_blacks_pct: f64,
    /// Percentage of pixels at or above the range white limit.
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
    /// Pixels with luma `<= 63`.
    pub shadows: RgbMeans,
    /// Pixels with luma in `64..=191`.
    pub midtones: RgbMeans,
    /// Pixels with luma `>= 192`.
    pub highlights: RgbMeans,
}

/// Chroma / saturation summary.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChromaSummary {
    /// Mean chroma magnitude (`sqrt(Cb'^2 + Cr'^2)`).
    pub mean: f64,
    /// 95th-percentile chroma magnitude.
    pub p95: f64,
    /// Maximum chroma magnitude.
    pub max: f64,
    /// Mean saturation in `0..=1` (vectorscope normalisation).
    pub mean_saturation: f64,
    /// Percentage of pixels outside the selected range's legal luma or chroma.
    pub excursion_pct: f64,
}

/// Skin-tone I-line alignment summary.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SkinToneSummary {
    /// Fraction of mid-luma pixels classified as skin hue (`0..=1`).
    pub mid_luma_skin_fraction: f64,
    /// Mean absolute hue deviation from [`SKIN_TONE_HUE_DEG`] among those pixels.
    pub mean_hue_deviation_deg: f64,
    /// Number of mid-luma skin-hue pixels.
    pub sample_count: u64,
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
/// Returns an error if the frame buffer is smaller than `width * height * 3`
/// or if either dimension is zero.
#[allow(clippy::cast_precision_loss)]
pub fn analyze_colorist_qc(
    frame: &[u8],
    width: u32,
    height: u32,
    config: &QcConfig,
) -> OxiResult<ColoristQcSummary> {
    if width == 0 || height == 0 {
        return Err(oximedia_core::OxiError::InvalidData(
            "Frame dimensions must be non-zero".into(),
        ));
    }
    let pixel_count = (width as usize) * (height as usize);
    let expected = pixel_count * 3;
    if frame.len() < expected {
        return Err(oximedia_core::OxiError::InvalidData(format!(
            "Frame data too small: expected {expected}, got {}",
            frame.len()
        )));
    }

    let (black_limit, white_limit) = config.range.luma_limits();
    let (chroma_min, chroma_max) = config.range.chroma_limits();

    let mut luma_hist = [0u32; 256];
    let mut chroma_hist = [0u32; 256];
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

    for i in 0..pixel_count {
        let r = frame[i * 3];
        let g = frame[i * 3 + 1];
        let b = frame[i * 3 + 2];
        let [y, cb, cr] = rgb_to_ycbcr_matrix(r, g, b, config.matrix);

        luma_hist[y as usize] = luma_hist[y as usize].saturating_add(1);
        luma_sum += u64::from(y);

        if y <= black_limit {
            crushed += 1;
        }
        if y >= white_limit {
            clipped += 1;
        }

        let cb_c = f64::from(cb) - 128.0;
        let cr_c = f64::from(cr) - 128.0;
        let chroma = (cb_c * cb_c + cr_c * cr_c).sqrt();
        chroma_sum += chroma;
        sat_sum += f64::from(calculate_saturation(cb, cr));
        chroma_max_obs = chroma_max_obs.max(chroma);
        let chroma_bin = chroma.round().clamp(0.0, 255.0) as usize;
        chroma_hist[chroma_bin] = chroma_hist[chroma_bin].saturating_add(1);

        let luma_illegal = y < black_limit || y > white_limit;
        let chroma_illegal =
            cb < chroma_min || cb > chroma_max || cr < chroma_min || cr > chroma_max;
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
            if is_skin_tone(cb, cr) {
                skin_count += 1;
                skin_dev_sum += f64::from(hue_deviation(calculate_hue(cb, cr), SKIN_TONE_HUE_DEG));
            }
        }
    }

    let n = pixel_count as f64;
    let clip_cfg = match config.range {
        SignalRange::Legal => ClippingConfig::broadcast(),
        SignalRange::Full => ClippingConfig::default(),
    };
    // Reuse the existing RGB clipping detector; luma crush/clip percentages
    // above remain the headline QC figures.
    if detect_clipping(frame, width, height, &clip_cfg).is_none() {
        return Err(oximedia_core::OxiError::InvalidData(
            "clipping detector rejected frame".into(),
        ));
    }

    Ok(ColoristQcSummary {
        matrix: config.matrix,
        range: config.range,
        width,
        height,
        luma: LumaDistribution {
            min: f64::from(hist_min(&luma_hist)),
            p01: percentile_from_hist(&luma_hist, pixel_count as u64, 1.0),
            p05: percentile_from_hist(&luma_hist, pixel_count as u64, 5.0),
            median: percentile_from_hist(&luma_hist, pixel_count as u64, 50.0),
            mean: luma_sum as f64 / n,
            p95: percentile_from_hist(&luma_hist, pixel_count as u64, 95.0),
            p99: percentile_from_hist(&luma_hist, pixel_count as u64, 99.0),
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
            p95: percentile_from_hist(&chroma_hist, pixel_count as u64, 95.0),
            max: chroma_max_obs,
            mean_saturation: sat_sum / n,
            excursion_pct: excursion as f64 / n * 100.0,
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
        },
    })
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

fn hist_min(hist: &[u32; 256]) -> u8 {
    hist.iter().position(|&c| c > 0).map_or(0, |i| i as u8)
}

fn hist_max(hist: &[u32; 256]) -> u8 {
    hist.iter().rposition(|&c| c > 0).map_or(0, |i| i as u8)
}

#[allow(clippy::cast_precision_loss)]
fn percentile_from_hist(hist: &[u32; 256], total: u64, pct: f64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let pct = pct.clamp(0.0, 100.0);
    let target = (pct / 100.0) * (total.saturating_sub(1) as f64);
    let mut seen = 0u64;
    for (value, &count) in hist.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let next = seen + u64::from(count);
        if (next as f64) > target {
            return value as f64;
        }
        seen = next;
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

    #[test]
    fn crushed_blacks_are_reported() {
        let frame = solid(0, 0, 0, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert_eq!(summary.luma.min, 0.0);
        assert_eq!(summary.luma.max, 0.0);
        assert!((summary.luma.crushed_blacks_pct - 100.0).abs() < 1e-9);
        assert_eq!(summary.matrix, ColorMatrix::Bt601);
        assert_eq!(summary.range, SignalRange::Legal);
    }

    #[test]
    fn clipped_whites_are_reported() {
        let frame = solid(255, 255, 255, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert_eq!(summary.luma.max, 255.0);
        assert!((summary.luma.clipped_highlights_pct - 100.0).abs() < 1e-9);
    }

    #[test]
    fn legal_mid_gray_is_neutral() {
        let frame = solid(128, 128, 128, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!((summary.luma.mean - 128.0).abs() < 1.0);
        assert!(summary.chroma.mean < 1.0);
        assert!((summary.rgb_balance.midtones.r - 128.0).abs() < 1e-9);
        assert!((summary.rgb_balance.midtones.g - 128.0).abs() < 1e-9);
        assert!((summary.rgb_balance.midtones.b - 128.0).abs() < 1e-9);
        assert_eq!(summary.luma.crushed_blacks_pct, 0.0);
        assert_eq!(summary.luma.clipped_highlights_pct, 0.0);
    }

    #[test]
    fn shadow_and_highlight_color_cast() {
        // Left half crushed blue shadows, right half clipped warm highlights.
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
        assert!(
            summary.rgb_balance.shadows.b > summary.rgb_balance.shadows.r,
            "shadows should show a blue cast"
        );
        assert!(
            summary.rgb_balance.highlights.r > summary.rgb_balance.highlights.b,
            "highlights should show a warm cast"
        );
    }

    #[test]
    fn high_chroma_out_of_legal_range() {
        let frame = solid(255, 0, 0, 8, 8);
        let legal = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!(legal.chroma.max > 100.0);
        assert!(legal.chroma.excursion_pct > 99.0);

        let full = analyze_colorist_qc(
            &frame,
            8,
            8,
            &QcConfig {
                matrix: ColorMatrix::Bt601,
                range: SignalRange::Full,
            },
        )
        .expect("qc full");
        // Full-range RGB 255/0 is in 0..=255, so excursion is about range, not code values.
        assert!(full.chroma.max > 100.0);
    }

    #[test]
    fn skin_tone_patch_aligns_with_i_line() {
        // Patch whose BT.601 Cb/Cr falls inside the existing vectorscope
        // skin-tone classifier (`is_skin_tone`: hue 108–138°, sat 0.1–0.6).
        let frame = solid(80, 92, 128, 8, 8);
        let summary = analyze_colorist_qc(&frame, 8, 8, &QcConfig::default()).expect("qc");
        assert!(
            summary.skin_tone.mid_luma_skin_fraction > 0.9,
            "skin fraction {}",
            summary.skin_tone.mid_luma_skin_fraction
        );
        assert!(
            summary.skin_tone.mean_hue_deviation_deg < 20.0,
            "hue deviation {}",
            summary.skin_tone.mean_hue_deviation_deg
        );
        assert!(summary.skin_tone.sample_count > 0);
    }

    #[test]
    fn rejects_short_frame() {
        let err = analyze_colorist_qc(&[0, 0, 0], 8, 8, &QcConfig::default());
        assert!(err.is_err());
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
}

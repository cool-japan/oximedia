// Copyright COOLJAPAN OU (Team Kitasan). Licensed under Apache-2.0.

//! Per-pixel RGB -> YCbCr helpers for the scopes module (waveform, vectorscope,
//! histogram).
//!
//! These are **bit-exact** ports of the fixed-point kernels the native
//! `oximedia-scopes` crate uses for its analysis scopes
//! (`crates/oximedia-scopes/src/simd_convert.rs`): full-range (0..255) Y with a
//! `+128` bias on Cb/Cr, coefficients scaled by `2^15` with a `2^14` rounding
//! bias. Keeping them bit-for-bit identical means a scope rendered in the
//! browser lines up with one rendered natively.
//!
//! Each helper is `#[inline]` and returns a packed `[Y, Cb, Cr]` so the scopes
//! crate can call it in a tight per-pixel loop without allocation.

/// `2^15` fixed-point scale used by all three coefficient sets.
const FIX_ONE: i32 = 1 << 15;
/// Rounding bias (`2^14`) added before the `>> 15` shift.
const FIX_ROUND: i32 = 1 << 14;

#[inline]
fn dot_shift(r: i32, g: i32, b: i32, kr: i32, kg: i32, kb: i32) -> i32 {
    (kr * r + kg * g + kb * b + FIX_ROUND) >> 15
}

/// Converts one RGB pixel to BT.601 full-range YCbCr (`+128` chroma bias).
///
/// This is the coefficient set the native vectorscope/waveform analysis path
/// uses (`convert_batch_bt601_simd`). Neutral grey maps to `Cb = Cr = 128`.
///
/// ```text
/// Y  =  0.299   R + 0.587   G + 0.114   B
/// Cb = -0.16874 R - 0.33126 G + 0.5     B  (+128)
/// Cr =  0.5     R - 0.41869 G - 0.08131 B  (+128)
/// ```
#[inline]
#[must_use]
pub fn rgb_to_ycbcr_bt601(r: u8, g: u8, b: u8) -> [u8; 3] {
    let (ri, gi, bi) = (i32::from(r), i32::from(g), i32::from(b));
    let y = dot_shift(ri, gi, bi, 9798, 19235, 3736);
    let cb = dot_shift(ri, gi, bi, -5529, -10855, FIX_ONE / 2);
    let cr = dot_shift(ri, gi, bi, FIX_ONE / 2, -13717, -2664);
    [
        y.clamp(0, 255) as u8,
        (cb + 128).clamp(0, 255) as u8,
        (cr + 128).clamp(0, 255) as u8,
    ]
}

/// Converts one RGB pixel to BT.709 full-range YCbCr (`+128` chroma bias).
///
/// ```text
/// Y  =  0.2126 R + 0.7152 G + 0.0722 B
/// Cb = -0.1146 R - 0.3854 G + 0.5    B  (+128)
/// Cr =  0.5    R - 0.4542 G - 0.0458 B  (+128)
/// ```
#[inline]
#[must_use]
pub fn rgb_to_ycbcr_bt709(r: u8, g: u8, b: u8) -> [u8; 3] {
    let (ri, gi, bi) = (i32::from(r), i32::from(g), i32::from(b));
    let y = dot_shift(ri, gi, bi, 6967, 23434, 2367);
    let cb = dot_shift(ri, gi, bi, -3755, -12629, FIX_ONE / 2);
    let cr = dot_shift(ri, gi, bi, FIX_ONE / 2, -14882, -1502);
    [
        y.clamp(0, 255) as u8,
        (cb + 128).clamp(0, 255) as u8,
        (cr + 128).clamp(0, 255) as u8,
    ]
}

/// Selects the RGB→YCbCr kernel for [`rgb_to_ycbcr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum YcbcrMatrix {
    /// ITU-R BT.601 (default, matches historical vectorscope math).
    #[default]
    Bt601,
    /// ITU-R BT.709.
    Bt709,
    /// ITU-R BT.2020.
    Bt2020,
}

impl YcbcrMatrix {
    /// Maps a wasm-boundary selector: `0=BT.601`, `1=BT.709`, `2=BT.2020`.
    #[must_use]
    pub const fn from_u32(v: u32) -> Option<Self> {
        match v {
            0 => Some(Self::Bt601),
            1 => Some(Self::Bt709),
            2 => Some(Self::Bt2020),
            _ => None,
        }
    }

    /// Wasm-boundary selector for this matrix.
    #[must_use]
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Bt601 => 0,
            Self::Bt709 => 1,
            Self::Bt2020 => 2,
        }
    }
}

/// Converts one RGB pixel with the selected matrix.
#[inline]
#[must_use]
pub fn rgb_to_ycbcr(matrix: YcbcrMatrix, r: u8, g: u8, b: u8) -> [u8; 3] {
    match matrix {
        YcbcrMatrix::Bt601 => rgb_to_ycbcr_bt601(r, g, b),
        YcbcrMatrix::Bt709 => rgb_to_ycbcr_bt709(r, g, b),
        YcbcrMatrix::Bt2020 => rgb_to_ycbcr_bt2020(r, g, b),
    }
}

/// Converts one RGB pixel to BT.2020 full-range YCbCr (`+128` chroma bias).
///
/// Used by the HDR / wide-gamut scopes.
#[inline]
#[must_use]
pub fn rgb_to_ycbcr_bt2020(r: u8, g: u8, b: u8) -> [u8; 3] {
    let (ri, gi, bi) = (i32::from(r), i32::from(g), i32::from(b));
    let y = dot_shift(ri, gi, bi, 8610, 22216, 1943);
    let cb = dot_shift(ri, gi, bi, -4574, -11810, FIX_ONE / 2);
    let cr = dot_shift(ri, gi, bi, FIX_ONE / 2, -15066, -1317);
    [
        y.clamp(0, 255) as u8,
        (cb + 128).clamp(0, 255) as u8,
        (cr + 128).clamp(0, 255) as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_is_max_luma_neutral_chroma() {
        for f in [rgb_to_ycbcr_bt601, rgb_to_ycbcr_bt709, rgb_to_ycbcr_bt2020] {
            let [y, cb, cr] = f(255, 255, 255);
            assert_eq!(y, 255);
            assert!((i32::from(cb) - 128).abs() <= 1);
            assert!((i32::from(cr) - 128).abs() <= 1);
        }
    }

    #[test]
    fn black_is_zero_luma_neutral_chroma() {
        for f in [rgb_to_ycbcr_bt601, rgb_to_ycbcr_bt709, rgb_to_ycbcr_bt2020] {
            let [y, cb, cr] = f(0, 0, 0);
            assert_eq!(y, 0);
            assert!((i32::from(cb) - 128).abs() <= 1);
            assert!((i32::from(cr) - 128).abs() <= 1);
        }
    }

    #[test]
    fn neutral_grey_maps_to_128_chroma() {
        let [_, cb, cr] = rgb_to_ycbcr_bt601(128, 128, 128);
        assert_eq!(cb, 128);
        assert_eq!(cr, 128);
    }

    #[test]
    fn primary_red_pushes_cr_high() {
        // Pure red should push Cr well above neutral in every matrix.
        for f in [rgb_to_ycbcr_bt601, rgb_to_ycbcr_bt709, rgb_to_ycbcr_bt2020] {
            let [_, _, cr] = f(255, 0, 0);
            assert!(cr > 200, "cr={cr}");
        }
    }

    #[test]
    fn bt601_matches_reference_constants() {
        // Exact values from the upstream rgb_to_ycbcr_bt601_pixel path.
        assert_eq!(rgb_to_ycbcr_bt601(255, 0, 0), [76, 85, 255]);
    }

    #[test]
    fn all_matrices_map_neutrals() {
        for matrix in [YcbcrMatrix::Bt601, YcbcrMatrix::Bt709, YcbcrMatrix::Bt2020] {
            assert_eq!(rgb_to_ycbcr(matrix, 0, 0, 0), [0, 128, 128]);
            let [y, cb, cr] = rgb_to_ycbcr(matrix, 255, 255, 255);
            assert_eq!(y, 255);
            assert!((i32::from(cb) - 128).abs() <= 1);
            assert!((i32::from(cr) - 128).abs() <= 1);
            let [_, cb, cr] = rgb_to_ycbcr(matrix, 128, 128, 128);
            assert_eq!(cb, 128);
            assert_eq!(cr, 128);
        }
    }

    #[test]
    fn matrix_selector_round_trip() {
        assert_eq!(YcbcrMatrix::from_u32(0), Some(YcbcrMatrix::Bt601));
        assert_eq!(YcbcrMatrix::from_u32(1), Some(YcbcrMatrix::Bt709));
        assert_eq!(YcbcrMatrix::from_u32(2), Some(YcbcrMatrix::Bt2020));
        assert_eq!(YcbcrMatrix::from_u32(9), None);
        assert_eq!(YcbcrMatrix::default(), YcbcrMatrix::Bt601);
    }

    #[test]
    fn bit_exact_primary_constants() {
        assert_eq!(rgb_to_ycbcr_bt601(255, 0, 0), [76, 85, 255]);
        assert_eq!(rgb_to_ycbcr_bt601(0, 255, 0), [150, 44, 21]);
        assert_eq!(rgb_to_ycbcr_bt601(0, 0, 255), [29, 255, 107]);
        assert_eq!(rgb_to_ycbcr_bt709(255, 0, 0), [54, 99, 255]);
        assert_eq!(rgb_to_ycbcr_bt709(0, 255, 0), [182, 30, 12]);
        assert_eq!(rgb_to_ycbcr_bt709(0, 0, 255), [18, 255, 116]);
        assert_eq!(rgb_to_ycbcr_bt2020(255, 0, 0), [67, 92, 255]);
        assert_eq!(rgb_to_ycbcr_bt2020(0, 255, 0), [173, 36, 11]);
        assert_eq!(rgb_to_ycbcr_bt2020(0, 0, 255), [15, 255, 118]);
        for matrix in [YcbcrMatrix::Bt601, YcbcrMatrix::Bt709, YcbcrMatrix::Bt2020] {
            assert_eq!(rgb_to_ycbcr(matrix, 128, 128, 128), [128, 128, 128]);
            assert_eq!(rgb_to_ycbcr(matrix, 255, 255, 255), [255, 128, 128]);
            for v in 0..=255u8 {
                assert_eq!(rgb_to_ycbcr(matrix, v, v, v), [v, 128, 128]);
            }
        }
    }

    #[test]
    fn native_web_parity_golden_corpus() {
        let samples: &[([u8; 3], [[u8; 3]; 3])] = &[
            ([255, 0, 0], [[76, 85, 255], [54, 99, 255], [67, 92, 255]]),
            ([0, 255, 0], [[150, 44, 21], [182, 30, 12], [173, 36, 11]]),
            (
                [0, 0, 255],
                [[29, 255, 107], [18, 255, 116], [15, 255, 118]],
            ),
            (
                [191, 191, 0],
                [[169, 33, 144], [177, 33, 137], [180, 33, 136]],
            ),
            (
                [224, 172, 138],
                [[184, 102, 157], [181, 105, 156], [184, 104, 155]],
            ),
            (
                [16, 16, 16],
                [[16, 128, 128], [16, 128, 128], [16, 128, 128]],
            ),
            (
                [235, 235, 235],
                [[235, 128, 128], [235, 128, 128], [235, 128, 128]],
            ),
        ];
        let matrices = [YcbcrMatrix::Bt601, YcbcrMatrix::Bt709, YcbcrMatrix::Bt2020];
        for (rgb, expected) in samples {
            for (i, matrix) in matrices.iter().enumerate() {
                assert_eq!(
                    rgb_to_ycbcr(*matrix, rgb[0], rgb[1], rgb[2]),
                    expected[i],
                    "{matrix:?} {rgb:?}"
                );
            }
        }
    }
}

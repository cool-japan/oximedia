//! ITU-R colour-matrix selection for RGB→YCbCr scope analysis.
//!
//! [`ColorMatrix::Bt601`] is the historical default for vectorscope and YCbCr
//! waveform paths, preserving existing renders. Callers that need HD or UHD
//! primaries select [`ColorMatrix::Bt709`] or [`ColorMatrix::Bt2020`].

/// ITU-R colour matrix used for RGB→YCbCr conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ColorMatrix {
    /// ITU-R BT.601 (SD). Default for backward compatibility.
    #[default]
    Bt601,
    /// ITU-R BT.709 (HD).
    Bt709,
    /// ITU-R BT.2020 (UHD / wide gamut).
    Bt2020,
}

impl ColorMatrix {
    /// Human-readable standard name (`"BT.601"`, `"BT.709"`, `"BT.2020"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bt601 => "BT.601",
            Self::Bt709 => "BT.709",
            Self::Bt2020 => "BT.2020",
        }
    }

    /// SMPTE 75% colour-bar RGB values (white, yellow, cyan, green, magenta, red, blue).
    #[must_use]
    pub const fn smpte_75_rgb() -> [(u8, u8, u8); 7] {
        [
            (191, 191, 191),
            (191, 191, 0),
            (0, 191, 191),
            (0, 191, 0),
            (191, 0, 191),
            (191, 0, 0),
            (0, 0, 191),
        ]
    }

    /// SMPTE 100% colour-bar RGB values (white, yellow, cyan, green, magenta, red, blue).
    #[must_use]
    pub const fn smpte_100_rgb() -> [(u8, u8, u8); 7] {
        [
            (255, 255, 255),
            (255, 255, 0),
            (0, 255, 255),
            (0, 255, 0),
            (255, 0, 255),
            (255, 0, 0),
            (0, 0, 255),
        ]
    }
}

/// Signal-range policy applied to full-range RGB-derived Y′CbCr codes.
///
/// Scope conversion kernels emit full-range codes (`Y=0` black, `Y=255` white).
/// [`Self::Legal`] maps those codes into studio swing before comparing against
/// broadcast limits, so in-range RGB (including black, white, and 100% bars)
/// is not falsely reported as crushed, clipped, or out of range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SignalRange {
    /// Full range: compare converted codes against `0..=255`.
    #[default]
    Full,
    /// Broadcast legal / studio swing after mapping full-range codes:
    /// luma `16..=235`, chroma `16..=240`.
    Legal,
}

impl SignalRange {
    /// Inclusive luma limits `(black, white)` in the selected encoding.
    #[must_use]
    pub const fn luma_limits(self) -> (u8, u8) {
        match self {
            Self::Full => (0, 255),
            Self::Legal => (16, 235),
        }
    }

    /// Inclusive chroma limits `(min, max)` in the selected encoding.
    #[must_use]
    pub const fn chroma_limits(self) -> (u8, u8) {
        match self {
            Self::Full => (0, 255),
            Self::Legal => (16, 240),
        }
    }

    /// Maps a full-range luma code into this range's encoding.
    #[must_use]
    pub fn map_luma(self, y: u8) -> u8 {
        match self {
            Self::Full => y,
            Self::Legal => 16 + ((u16::from(y) * 219 + 127) / 255) as u8,
        }
    }

    /// Maps a full-range chroma code into this range's encoding.
    #[must_use]
    pub fn map_chroma(self, c: u8) -> u8 {
        match self {
            Self::Full => c,
            Self::Legal => {
                let delta = i32::from(c) - 128;
                let scaled = if delta >= 0 {
                    (delta * 224 + 127) / 255
                } else {
                    -(((-delta) * 224 + 127) / 255)
                };
                (128 + scaled).clamp(0, 255) as u8
            }
        }
    }

    /// Human-readable range name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Legal => "legal",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matrix_is_bt601() {
        assert_eq!(ColorMatrix::default(), ColorMatrix::Bt601);
        assert_eq!(ColorMatrix::Bt601.as_str(), "BT.601");
        assert_eq!(ColorMatrix::Bt709.as_str(), "BT.709");
        assert_eq!(ColorMatrix::Bt2020.as_str(), "BT.2020");
    }

    #[test]
    fn legal_range_limits_match_broadcast() {
        assert_eq!(SignalRange::Legal.luma_limits(), (16, 235));
        assert_eq!(SignalRange::Legal.chroma_limits(), (16, 240));
        assert_eq!(SignalRange::Full.luma_limits(), (0, 255));
    }
}

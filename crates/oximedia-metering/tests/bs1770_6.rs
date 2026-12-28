//! Checks of the crate-root meter against numbers printed in ITU-R BS.1770-6 (12/2026), EBU Tech 3341
//! (11/2023) and EBU Tech 3342 (11/2023). The expected values are the documents', not this crate's.

use oximedia_metering::EbuR128Meter;
use std::f64::consts::PI;

/// Tones of a frequency one after the other, the same in every channel: `(seconds, dBFS of the peak)`.
/// The phase runs on; a level of negative infinity is silence.
fn tones(rate: u32, channels: usize, frequency: f64, parts: &[(f64, f64)]) -> Vec<f32> {
    let mut out = Vec::new();
    let mut n = 0u64;
    for &(seconds, level) in parts {
        let amplitude = 10f64.powf(level / 20.0);
        for _ in 0..(seconds * f64::from(rate)).round() as usize {
            let v = amplitude * (2.0 * PI * frequency * n as f64 / f64::from(rate)).sin();
            out.extend(std::iter::repeat_n(v as f32, channels));
            n += 1;
        }
    }
    out
}

fn near(got: f64, want: f64, tolerance: f64, what: &str) {
    assert!(
        (got - want).abs() <= tolerance,
        "{what}: {got} instead of {want} ± {tolerance}"
    );
}

/// BS.1770-6 Annex 1: a 997 Hz sine at 0 dBFS in one front channel reads −3.01 LKFS, at every sampling rate.
#[test]
fn calibration_holds_at_every_rate() {
    for rate in [32_000, 44_100, 48_000, 88_200, 96_000, 192_000] {
        let mut meter = EbuR128Meter::new(rate, 1);
        meter.process(&tones(rate, 1, 997.0, &[(5.0, 0.0)]));
        near(meter.integrated_lufs(), -3.01, 0.01, &format!("{rate} Hz"));
    }
}

/// Tech 3342 §3.1 measures the distribution of 3 s windows. Half a second loud, half a second soft gives
/// the same loudness in every such window, so there is no range, however different the 400 ms blocks are.
#[test]
fn loudness_range_looks_at_three_seconds() {
    let mut parts = Vec::new();
    for _ in 0..60 {
        parts.push((0.5, -20.0));
        parts.push((0.5, -40.0));
    }
    let mut meter = EbuR128Meter::new(48_000, 2);
    meter.process(&tones(48_000, 2, 1000.0, &parts));
    // Up to 0.8 LU: a 3 s window can hold 2.5 or 3 of the loud halves.
    assert!(
        meter.loudness_range_lu() < 1.0,
        "{}",
        meter.loudness_range_lu()
    );
}

/// BS.1770-6 Table 8, system J (4+7+0): the side channels M±090 weigh 1.41, the rear channels M±135 weigh 1.00.
/// The channels follow the usual order of files: L R C LFE, rear left and right, side left and right.
#[test]
fn seven_one_weights_follow_table_8() {
    for (channel, weight) in [
        (0, 1.0),
        (2, 1.0),
        (3, 0.0),
        (4, 1.0),
        (5, 1.0),
        (6, 1.41),
        (7, 1.41),
    ] {
        let mono = tones(48_000, 1, 997.0, &[(3.0, -20.0)]);
        let mut all = vec![0f32; mono.len() * 8];
        for (n, v) in mono.iter().enumerate() {
            all[n * 8 + channel] = *v;
        }
        let mut meter = EbuR128Meter::new(48_000, 8);
        meter.process(&all);
        if weight == 0.0 {
            assert_eq!(meter.integrated_lufs(), f64::NEG_INFINITY);
        } else {
            let want = -23.01 + 10.0 * f64::log10(weight);
            near(
                meter.integrated_lufs(),
                want,
                0.02,
                &format!("channel {channel}"),
            );
        }
    }
}

/// Tech 3341 Table 1, cases 15–19: sines whose samples miss the peak.
#[test]
fn true_peak_of_missed_peaks() {
    for (case, divisor, phase, amplitude, want) in [
        (15, 4.0, 0.0, 0.5, -6.0),
        (16, 4.0, 45.0, 0.5, -6.0),
        (17, 6.0, 60.0, 0.5, -6.0),
        (18, 8.0, 67.5, 0.5, -6.0),
        (19, 4.0, 45.0, 1.41, 3.0),
    ] {
        let fade = 480.0;
        let total = 48_000usize;
        let mut meter = EbuR128Meter::new(48_000, 2);
        let samples: Vec<f32> = (0..total)
            .flat_map(|n| {
                let gain = (n as f64 / fade)
                    .min((total - 1 - n) as f64 / fade)
                    .min(1.0);
                let v = gain
                    * amplitude
                    * (2.0 * PI * n as f64 / divisor + f64::to_radians(phase)).sin();
                [v as f32; 2]
            })
            .collect();
        meter.process(&samples);
        let got = meter.true_peak_dbtp();
        assert!(
            got >= want - 0.4 && got <= want + 0.2,
            "case {case}: {got} instead of {want} +0.2/−0.4"
        );
    }
}

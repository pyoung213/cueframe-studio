pub mod compressor;
pub mod delay;
pub mod drums;
pub mod dynamics;
pub mod echo;
pub mod epiano;
pub mod equalizer;
pub(crate) mod fft;
pub mod filter;
pub mod fm;
pub mod limiter;
pub mod modal;
pub mod modulation;
pub mod modulator;
pub mod multiband;
pub mod oscillator;
pub mod oversample;
pub mod pitch;
pub mod ramp;
pub mod resonator;
pub mod reverb;
pub mod saturator;
pub mod scope;
pub mod shaper;
pub mod strings;
pub mod subnormal;
pub mod synth;
pub mod taper;
pub mod transient;
pub mod utility;
pub mod voice;
pub mod wavetable;

pub fn apply_width_balance_gain(
    [left, right]: [f32; 2],
    gain_linear: f32,
    balance: f32,
    width: f32,
) -> [f32; 2] {
    let (left, right) = if width == 1.0 {
        (left, right)
    } else {
        let mid = left * 0.5 + right * 0.5;
        let side = (left * 0.5 - right * 0.5) * width;
        (mid + side, mid - side)
    };
    [
        left * gain_linear * (1.0 - balance.max(0.0)),
        right * gain_linear * (1.0 + balance.min(0.0)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_controls_match_the_mid_side_matrix_within_one_micro_unit() {
        let [left, right] = apply_width_balance_gain([0.8, 0.2], 0.7, -0.25, 0.6);
        assert!((left - 0.476).abs() <= 1e-6);
        assert!((right - 0.168).abs() <= 1e-6);
    }

    #[test]
    fn neutral_controls_preserve_bits_even_for_an_unbalanced_pair() {
        for input in [[1.0, f32::EPSILON / 4.0], [-0.0, 0.0], [-0.75, 0.25]] {
            assert_eq!(
                apply_width_balance_gain(input, 1.0, 0.0, 1.0).map(f32::to_bits),
                input.map(f32::to_bits)
            );
        }
    }

    #[test]
    fn half_gain_halves_each_channel_and_balance_attenuates_only_the_opposite_side() {
        assert_eq!(
            apply_width_balance_gain([1.0, -0.5], 0.5, -0.5, 1.0),
            [0.5, -0.125]
        );
        assert_eq!(
            apply_width_balance_gain([1.0, -0.5], 0.5, 1.0, 1.0),
            [0.0, -0.25]
        );
    }

    #[test]
    fn width_scales_only_the_side_signal() {
        assert_eq!(
            apply_width_balance_gain([1.0, 0.0], 1.0, 0.0, 0.0),
            [0.5, 0.5]
        );
        assert_eq!(
            apply_width_balance_gain([1.0, 0.0], 1.0, 0.0, 2.0),
            [1.5, -0.5]
        );
        assert_eq!(apply_width_balance_gain([0.5; 2], 1.0, 0.0, 2.0), [0.5; 2]);
    }
}

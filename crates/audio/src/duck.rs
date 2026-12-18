//! Ducking: a smooth gain that dips music while dialogue is audible.
//!
//! Built offline from per-hop dialogue levels, so playback and export read the same curve and
//! the audio callback only looks values up.

/// Dialogue louder than this (RMS, dBFS) counts as audible.
pub const SPEECH_DBFS: f32 = -45.0;
/// How long music stays down after dialogue stops, so short gaps between words do not pump.
pub const HOLD_S: f32 = 0.3;
/// Time constant of the dip.
pub const ATTACK_S: f32 = 0.05;
/// Time constant of the recovery.
pub const RELEASE_S: f32 = 0.25;

/// Whether a hop with this mean square level holds audible dialogue.
pub fn audible(mean_square: f32) -> bool {
    mean_square > 10f32.powf(SPEECH_DBFS / 10.0)
}

/// One linear gain per hop: `depth_db` while any dialogue is audible (or was within the hold),
/// 1 otherwise, smoothed with separate attack and release. Speakers that overlap are one
/// `speaking` flag, so their attenuation never adds up.
pub fn gains(speaking: &[bool], depth_db: f32, hop_s: f32) -> Vec<f32> {
    let low = 10f32.powf(depth_db.min(0.0) / 20.0);
    let attack = 1.0 - (-hop_s / ATTACK_S).exp();
    let release = 1.0 - (-hop_s / RELEASE_S).exp();
    let hold = (HOLD_S / hop_s).round() as usize;
    let mut since = usize::MAX;
    let mut gain = 1.0f32;
    speaking
        .iter()
        .map(|&now| {
            since = if now { 0 } else { since.saturating_add(1) };
            let target = if since <= hold { low } else { 1.0 };
            let rate = if target < gain { attack } else { release };
            gain += (target - gain) * rate;
            gain
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_dips_while_speaking_holds_briefly_and_recovers_smoothly() {
        let hop = 0.01;
        // 1 s of speech, 1.5 s pause, 1 s of speech.
        let mut speaking = vec![true; 100];
        speaking.extend(vec![false; 150]);
        speaking.extend(vec![true; 100]);
        let g = gains(&speaking, -12.0, hop);
        let low = 10f32.powf(-12.0 / 20.0);
        assert!(
            (g[99] - low).abs() < 1e-3,
            "settles at the depth: {}",
            g[99]
        );
        assert!((g[125] - low).abs() < 1e-3, "held through a short gap");
        assert!(g[245] > 0.95, "recovers in the pause: {}", g[245]);
        let steepest = g
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(steepest < 0.2, "no clicks: {steepest}");
        assert!(g.iter().all(|&v| v >= low - 1e-6 && v <= 1.0));
        assert!(
            gains(&[false; 50], -12.0, hop)
                .iter()
                .all(|&v| (v - 1.0).abs() < 1e-6)
        );
        assert!(audible(0.01) && !audible(1e-6));
    }
}

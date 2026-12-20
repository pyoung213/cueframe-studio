//! Changing a running chain's settings. The devices keep their filters, envelopes and delays; the
//! numbers move to their new place over a few milliseconds, with nothing allocated.

use crate::{Balance, Chain, ChainError, Stage};
use cueframe_core::Effects;
use dsp::{compressor, echo, equalizer, limiter, reverb};

/// Frames between steps towards new settings, and how much of the way each step goes.
pub(crate) const STEP: usize = 32;
const REACH: f32 = 0.2;

/// Every device's settings for one rack, small enough to hand to the audio thread by value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    equalizer: ([equalizer::Band; equalizer::BANDS], f32),
    compressor: compressor::Controls,
    limiter: limiter::Controls,
    utility: Balance,
    reverb: reverb::Controls,
    delay: echo::Controls,
}

impl Tuning {
    pub fn new(effects: &Effects) -> Result<Self, ChainError> {
        // Built from the same chain that plays, with every device present. The room and echo have
        // long buffers, so their settings are read without building them.
        let mut all = effects.clone();
        all.order = cueframe_core::Stage::ALL.to_vec();
        all.order.retain(|stage| !stage.rings());
        all.bypassed.clear();
        let spec = crate::tone::preset_chain(&all)?;
        let chain = Chain::new(&spec, 48_000.0)?;
        let mut tuning = Self {
            equalizer: ([equalizer::Band::OFF; equalizer::BANDS], 1.0),
            compressor: compressor::Controls::NEUTRAL,
            limiter: limiter::Controls::NEUTRAL,
            utility: Balance {
                gain: 1.0,
                pan: 0.0,
                width: 1.0,
            },
            reverb: crate::room(effects.reverb()),
            delay: crate::echoes(effects.delay()),
        };
        for stage in &chain.stages {
            match stage {
                Stage::Cleanup(..) | Stage::Reverb(..) | Stage::Delay(..) => {}
                Stage::Equalizer(_, bands, gain) => tuning.equalizer = (*bands, *gain),
                Stage::Compressor(_, controls) => tuning.compressor = *controls,
                Stage::Limiter(_, controls) => tuning.limiter = *controls,
                Stage::Utility(balance) => tuning.utility = *balance,
            }
        }
        Ok(tuning)
    }
}

/// Moves a value towards its target. True while it has further to go.
fn toward(now: &mut f32, target: f32) -> bool {
    let gap = target - *now;
    if gap.abs() <= 1e-3 * target.abs().max(1.0) {
        *now = target;
        return false;
    }
    *now += gap * REACH;
    true
}

impl Chain {
    /// Moves the devices to new settings while playing. Order and bypass need a new chain.
    pub fn tune(&mut self, target: Tuning) {
        self.target = Some(target);
    }

    pub(crate) fn glide(&mut self) {
        let Some(target) = self.target else {
            return;
        };
        let mut moving = false;
        for stage in &mut self.stages {
            match stage {
                Stage::Cleanup(..) => {}
                Stage::Equalizer(_, bands, gain) => {
                    moving |= toward(gain, target.equalizer.1);
                    for (band, to) in bands.iter_mut().zip(target.equalizer.0) {
                        // A band of another shape, or a new one, fades in by itself.
                        let same = band.enabled == to.enabled
                            && band.shape == to.shape
                            && band.stages == to.stages;
                        if !same {
                            *band = to;
                            continue;
                        }
                        let mut octave = band.frequency_hz.log2();
                        moving |= toward(&mut octave, to.frequency_hz.log2());
                        band.frequency_hz = octave.exp2();
                        moving |= toward(&mut band.gain_db, to.gain_db);
                        moving |= toward(&mut band.q, to.q);
                    }
                }
                Stage::Compressor(_, now) => {
                    let to = target.compressor;
                    for (now, to) in [
                        (&mut now.threshold_db, to.threshold_db),
                        (&mut now.ratio, to.ratio),
                        (&mut now.knee_db, to.knee_db),
                        (&mut now.attack_ms, to.attack_ms),
                        (&mut now.release_ms, to.release_ms),
                        (&mut now.makeup_db, to.makeup_db),
                    ] {
                        moving |= toward(now, to);
                    }
                }
                Stage::Limiter(_, now) => {
                    moving |= toward(&mut now.ceiling_db, target.limiter.ceiling_db);
                    moving |= toward(&mut now.input_db, target.limiter.input_db);
                    moving |= toward(&mut now.release_ms, target.limiter.release_ms);
                }
                Stage::Utility(now) => {
                    moving |= toward(&mut now.gain, target.utility.gain);
                    moving |= toward(&mut now.pan, target.utility.pan);
                    moving |= toward(&mut now.width, target.utility.width);
                }
                Stage::Reverb(_, now) => {
                    moving |= toward(&mut now.decay_s, target.reverb.decay_s);
                    moving |= toward(&mut now.damping_hz, target.reverb.damping_hz);
                    moving |= toward(&mut now.mix, target.reverb.mix);
                }
                Stage::Delay(_, now) => {
                    // The echo glides to a new time by itself.
                    (now.time_ms, now.ping_pong) = (target.delay.time_ms, target.delay.ping_pong);
                    moving |= toward(&mut now.feedback, target.delay.feedback);
                    moving |= toward(&mut now.high_cut_hz, target.delay.high_cut_hz);
                    moving |= toward(&mut now.mix, target.delay.mix);
                }
            }
        }
        if !moving {
            // Land exactly on the settings a new chain would start with.
            self.target = None;
            for stage in &mut self.stages {
                match stage {
                    Stage::Cleanup(..) => {}
                    Stage::Equalizer(_, bands, gain) => (*bands, *gain) = target.equalizer,
                    Stage::Compressor(_, controls) => *controls = target.compressor,
                    Stage::Limiter(_, controls) => *controls = target.limiter,
                    Stage::Utility(balance) => *balance = target.utility,
                    Stage::Reverb(_, controls) => *controls = target.reverb,
                    Stage::Delay(_, controls) => *controls = target.delay,
                }
            }
        }
    }

    /// How far the compressor and the limiter are turning the sound down now, in dB.
    pub fn reduction_db(&self) -> [f32; 2] {
        let mut reduction = [0.0; 2];
        for stage in &self.stages {
            match stage {
                Stage::Compressor(dsp, _) => reduction[0] = dsp.gain_reduction_db().abs(),
                Stage::Limiter(dsp, _) => reduction[1] = dsp.gain_reduction_db().abs(),
                _ => {}
            }
        }
        reduction
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tone::{preset_chain, response};
    use cueframe_core::devices::{Band, Compressor, Delay, Limiter, Reverb, Shape, Utility};
    use cueframe_core::{Preset, Stage as Device};
    const RATE: f32 = 48_000.0;

    fn chain(effects: &Effects) -> Chain {
        Chain::new(&preset_chain(effects).unwrap(), RATE).unwrap()
    }

    fn only(device: Device) -> Effects {
        Effects {
            order: vec![device],
            ..Effects::new(Preset::Podcast)
        }
    }

    fn tone(hz: f32, level: f32, frames: usize) -> Vec<[f32; 2]> {
        let step = std::f32::consts::TAU * hz / RATE;
        (0..frames)
            .map(|i| [level * (i as f32 * step).sin(); 2])
            .collect()
    }

    fn level_db(frames: &[[f32; 2]]) -> f32 {
        let power = frames.iter().map(|f| f[0] * f[0]).sum::<f32>() / frames.len() as f32;
        10.0 * (power * 2.0).log10()
    }

    #[test]
    fn the_drawn_eq_curve_is_what_a_sweep_measures() {
        let mut effects = only(Device::Equalizer);
        let mut equalizer = effects.equalizer();
        equalizer.bands = vec![
            Band::new(Shape::LowCut, 90.0, 0.0, 0.8),
            Band::new(Shape::LowShelf, 200.0, 5.0, 0.7),
            Band::new(Shape::Bell, 1_000.0, -9.0, 3.0),
            Band::new(Shape::Notch, 2_500.0, 0.0, 4.0),
            Band::new(Shape::HighShelf, 8_000.0, 6.0, 0.7),
            Band::new(Shape::HighCut, 15_000.0, 0.0, 0.7),
        ];
        equalizer.output_db = -2.0;
        effects.devices.equalizer = Some(equalizer.clone());
        let steps = 60;
        for step in 0..=steps {
            let hz = 30.0 * (18_000.0_f32 / 30.0).powf(step as f32 / steps as f32);
            let drawn = response(&equalizer, &[hz], RATE)[0];
            let mut frames = tone(hz, 0.1, RATE as usize);
            chain(&effects).process(&mut frames);
            // Whole cycles once it has settled.
            let cycles = (hz / 2.0).floor().max(1.0);
            let length = (cycles * RATE / hz) as usize;
            let measured = level_db(&frames[frames.len() - length..]) + 20.0;
            if drawn > -40.0 {
                assert!(
                    (measured - drawn).abs() < 0.2,
                    "{hz} Hz: {measured} {drawn}"
                );
            }
        }
    }

    #[test]
    fn dynamics_reduce_and_hold_by_the_set_amount() {
        let mut effects = only(Device::Compressor);
        effects.devices.compressor = Some(Compressor {
            threshold_db: -30.0,
            ratio: 4.0,
            knee_db: 0.0,
            attack_ms: 5.0,
            release_ms: 100.0,
            makeup_db: 0.0,
        });
        let mut chain = self::chain(&effects);
        // A steady level of −10 dB is 20 dB over: 4:1 takes 15 dB of it.
        let mut frames = vec![[10f32.powf(-0.5); 2]; RATE as usize];
        chain.process(&mut frames);
        let [compressed, _] = chain.reduction_db();
        assert!((compressed - 15.0).abs() < 0.3, "{compressed}");

        let mut effects = only(Device::Limiter);
        effects.devices.limiter = Some(Limiter {
            ceiling_db: -6.0,
            input_db: 12.0,
            release_ms: 80.0,
        });
        let mut chain = self::chain(&effects);
        let mut frames = tone(997.0, 0.9, RATE as usize);
        chain.process(&mut frames);
        let peak = frames.iter().flatten().fold(0.0_f32, |p, v| p.max(v.abs()));
        assert!(peak <= 10f32.powf(-6.0 / 20.0) + 1e-3, "{peak}");
        assert!(chain.reduction_db()[1] > 10.0);
    }

    #[test]
    fn utility_sets_width_balance_and_gain_once() {
        let mut effects = only(Device::Utility);
        effects.devices.utility = Some(Utility {
            gain_db: 20.0 * 2f32.log10(),
            pan: 0.5,
            width: 0.0,
        });
        let mut frames = vec![[0.3, 0.1]; 64];
        chain(&effects).process(&mut frames);
        assert!((frames[9][0] - 0.2).abs() < 1e-6 && (frames[9][1] - 0.4).abs() < 1e-6);
        effects.reset(Device::Utility);
        let mut frames = vec![[0.3, 0.1]; 64];
        chain(&effects).process(&mut frames);
        assert!((frames[9][0] - 0.3).abs() < 1e-6 && (frames[9][1] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn a_live_change_is_smooth_and_ends_where_a_new_chain_starts() {
        let mut effects = Effects::new(Preset::Podcast);
        effects.toggle(Device::Utility);
        let mut live = chain(&effects);
        let mut frames = tone(220.0, 0.2, 48_000);
        live.process(&mut frames[..20_000]);
        let mut equalizer = effects.equalizer();
        equalizer.bands[1].gain_db = 12.0;
        equalizer.bands[3].frequency_hz = 900.0;
        effects.devices.equalizer = Some(equalizer);
        effects.devices.utility = Some(Utility {
            gain_db: -12.0,
            ..Utility::NEUTRAL
        });
        live.tune(Tuning::new(&effects).unwrap());
        live.process(&mut frames[20_000..]);
        // 220 Hz at this level moves at most about 0.006 a frame; a click would jump further.
        let jump = frames[10_000..]
            .windows(2)
            .map(|pair| (pair[1][0] - pair[0][0]).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.03, "{jump}");
        assert!(live.target.is_none());
        let mut fresh = chain(&effects);
        let mut again = tone(220.0, 0.2, 48_000);
        fresh.process(&mut again);
        let (live, fresh) = (level_db(&frames[40_000..]), level_db(&again[40_000..]));
        assert!((live - fresh).abs() < 0.1, "{live} {fresh}");
    }

    #[test]
    fn echoes_arrive_on_time_quieter_and_on_alternate_sides() {
        let mut effects = only(Device::Delay);
        let delay = Delay {
            time_ms: 100.0,
            feedback: 0.5,
            damping_hz: 20_000.0,
            mix: 0.5,
            ping_pong: true,
        };
        effects.devices.delay = Some(delay);
        let mut frames = vec![[0.0; 2]; RATE as usize];
        frames[0] = [0.8, 0.8];
        chain(&effects).process(&mut frames);
        assert!((frames[0][0] - 0.4).abs() < 1e-3, "the sound itself");
        let gap = (RATE * 0.1) as usize;
        let peak = |from: usize, channel: usize| {
            let near = &frames[from - 40..from + 40];
            let loudest = near.iter().enumerate().max_by(|a, b| {
                let size = |f: &[f32; 2]| f[channel].abs();
                size(a.1).total_cmp(&size(b.1))
            });
            let (at, frame) = loudest.unwrap();
            (at.abs_diff(40), frame[channel].abs())
        };
        let mut last = f32::MAX;
        for echo in 1..=4 {
            let (side, other) = (usize::from(echo % 2 == 0), usize::from(echo % 2 == 1));
            let (off, loud) = peak(echo * gap, side);
            assert!(off <= 4, "echo {echo} is {off} frames off");
            assert!(
                loud > 0.01 && loud < last,
                "echo {echo}: {loud} after {last}"
            );
            assert!(peak(echo * gap, other).1 < loud / 10.0);
            last = loud;
        }
        // Dry, it changes nothing.
        effects.devices.delay = Some(Delay { mix: 0.0, ..delay });
        effects.toggle(Device::Reverb);
        effects.devices.reverb = Some(Reverb {
            mix: 0.0,
            ..Reverb::USUAL
        });
        let sound = tone(330.0, 0.5, 9_600);
        let mut frames = sound.clone();
        chain(&effects).process(&mut frames);
        let moved = frames.iter().flatten().zip(sound.iter().flatten());
        assert!(moved.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max) < 1e-6);
    }

    #[test]
    fn a_room_decays_over_its_set_time_in_stereo() {
        let mut effects = only(Device::Reverb);
        effects.devices.reverb = Some(Reverb {
            decay_s: 1.0,
            damping_hz: 20_000.0,
            mix: 1.0,
        });
        let mut frames = vec![[0.0; 2]; 2 * RATE as usize];
        frames[0] = [1.0, 1.0];
        chain(&effects).process(&mut frames);
        let level = |from: f32| level_db(&frames[(from * RATE) as usize..][..4_800]);
        let fell = level(0.2) - level(0.7);
        assert!((24.0..36.0).contains(&fell), "30 dB in half of it: {fell}");
        let wide = frames.iter().any(|f| (f[0] - f[1]).abs() > 1e-3);
        assert!(wide);
        assert!(frames.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn the_longest_tails_stay_bounded_and_a_turned_knob_does_not_click() {
        let mut effects = only(Device::Delay);
        effects.toggle(Device::Reverb);
        effects.devices.delay = Some(Delay {
            feedback: 0.9,
            mix: 1.0,
            ..Delay::USUAL
        });
        effects.devices.reverb = Some(Reverb {
            decay_s: 10.0,
            damping_hz: 20_000.0,
            mix: 1.0,
        });
        let mut loud = chain(&effects);
        let mut frames = tone(220.0, 1.0, 20 * RATE as usize);
        loud.process(&mut frames);
        let peak = frames.iter().flatten().fold(0.0_f32, |p, v| p.max(v.abs()));
        assert!(peak < 60.0, "{peak}");
        let mut silence = vec![[0.0; 2]; 60 * RATE as usize];
        loud.process(&mut silence);
        let rest = &silence[silence.len() - 4_800..];
        assert!(rest.iter().flatten().all(|v| v.abs() < 1e-2), "dies away");

        let mut effects = only(Device::Reverb);
        effects.toggle(Device::Delay);
        let mut live = chain(&effects);
        let mut frames = tone(220.0, 0.2, 48_000);
        live.process(&mut frames[..24_000]);
        effects.devices.reverb = Some(Reverb {
            decay_s: 4.0,
            damping_hz: 2_000.0,
            mix: 0.6,
        });
        effects.devices.delay = Some(Delay {
            feedback: 0.7,
            mix: 0.5,
            ..Delay::USUAL
        });
        live.tune(Tuning::new(&effects).unwrap());
        live.process(&mut frames[24_000..]);
        let after = frames[20_000..].windows(2);
        let jump = after.map(|p| (p[1][0] - p[0][0]).abs()).fold(0.0, f32::max);
        assert!(jump < 0.04, "{jump}");
        assert!(live.target.is_none());
    }

    #[test]
    fn no_allowed_setting_makes_bad_samples() {
        let edge = |range: std::ops::RangeInclusive<f32>, high: bool| {
            if high { *range.end() } else { *range.start() }
        };
        for high in [false, true] {
            let mut effects = Effects::new(Preset::Broadcast);
            effects.toggle(Device::Utility);
            let mut equalizer = effects.equalizer();
            equalizer.bands = Shape::ALL
                .map(|shape| {
                    let mut band = Band::new(
                        shape,
                        edge(Band::FREQUENCY_HZ, high),
                        edge(Band::GAIN_DB, high),
                        edge(Band::Q, high),
                    );
                    band.stages = 4;
                    band
                })
                .to_vec();
            effects.devices.equalizer = Some(equalizer);
            effects.devices.compressor = Some(Compressor {
                threshold_db: edge(Compressor::THRESHOLD_DB, high),
                ratio: edge(Compressor::RATIO, high),
                knee_db: edge(Compressor::KNEE_DB, high),
                attack_ms: edge(Compressor::ATTACK_MS, high),
                release_ms: edge(Compressor::RELEASE_MS, high),
                makeup_db: edge(Compressor::MAKEUP_DB, high),
            });
            effects.devices.utility = Some(Utility {
                gain_db: edge(Utility::GAIN_DB, high),
                pan: edge(Utility::PAN, high),
                width: edge(Utility::WIDTH, high),
            });
            let mut frames = tone(440.0, 1.0, 24_000);
            frames[500] = [1.0, -1.0];
            chain(&effects).process(&mut frames);
            assert!(frames.iter().flatten().all(|v| v.is_finite()));
        }
    }
}

mod chorus;
mod compressor;
mod distortion;
mod echo;
mod phaser;
mod room;
mod tilt;

#[cfg(test)]
use chorus::{CHORUS_CENTRE_OFFSET_MS, CHORUS_SWING_MS, chorus_tap_ms};
pub use chorus::{
    CHORUS_DEPTH_POWER, CHORUS_DUAL_RATIO, CHORUS_MAX_DELAY_MS, CHORUS_MAX_RATE_HZ,
    CHORUS_MIN_DELAY_MS, CHORUS_PHASES, ChorusControls,
};
pub use compressor::{
    COMPRESSOR_DETECTOR_LAG_MS, COMPRESSOR_KNEE_OFFSET_DB, COMPRESSOR_MAKEUP, COMPRESSOR_MAX_RATIO,
    COMPRESSOR_MAX_TIME_MS, COMPRESSOR_RMS_MS, CompressorControls, compressor_makeup_db,
};
pub use distortion::{
    BITCRUSH_STEP_LOG2, CLIP_CEILING, DECIMATE_HZ, DISTORTION_OVERSAMPLING, DistortionControls,
    DistortionKind, FOLD_GAIN, OVERDRIVE_GAIN, OVERDRIVE_LEVEL,
};
#[cfg(test)]
use echo::ping_pong_inputs;
pub use echo::{
    DELAY_FEEDBACK_SCALE, DELAY_WET_POWER, DIFFUSER_GAIN, DIFFUSER_MS, DelayControls, MAX_DELAY_MS,
    PING_PONG_INPUT,
};
pub use phaser::{
    PHASER_LFO_DEPTH, PHASER_MAX_FEEDBACK, PHASER_MAX_LFO_GAIN, PHASER_MAX_RATE_HZ, PHASER_STAGES,
    PhaserControls,
};
#[cfg(test)]
use phaser::{PHASER_PITCH_HZ, PHASER_PITCH_OCTAVES};
pub use room::REVERB_MAX_PREDELAY_MS;
#[cfg(test)]
use room::{
    REVERB_ALLPASS_STRETCH, REVERB_ALLPASSES, REVERB_COMB_STRETCH, REVERB_COMBS,
    REVERB_DRY_UNITY_MIX, first_prime_from, reverb_damping, reverb_dry_gain, reverb_feedback,
    reverb_lengths, reverb_predelay_samples,
};
pub use tilt::{TILT_MAX_DB, TILT_MIDPOINT_RATIO, TILT_ONE_POLE_TRIM, TiltControls, TiltSlope};

use crate::ramp::LinearRamp;
use chorus::Chorus;
use compressor::Compressor;
use distortion::Distortion;
use echo::Delay;
use phaser::Phaser;
use room::Room;
use tilt::Tilt;

pub const SWITCH_MS: f32 = 10.0;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReverbControls {
    pub on: bool,
    pub size: f32,
    pub damping: f32,
    pub width: f32,
    pub predelay_ms: f32,
    pub mix: f32,
}

impl ReverbControls {
    pub const OFF: Self = Self {
        on: false,
        size: 0.5,
        damping: 0.0,
        width: 1.0,
        predelay_ms: 0.0,
        mix: 0.25,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub distortion: DistortionControls,
    pub phaser: PhaserControls,
    pub chorus: ChorusControls,
    pub equalizer: TiltControls,
    pub reverb: ReverbControls,
    pub delay: DelayControls,
    pub compressor: CompressorControls,
    pub main_volume: f32,
}

impl Controls {
    pub const OFF: Self = Self {
        distortion: DistortionControls::OFF,
        phaser: PhaserControls::OFF,
        chorus: ChorusControls::OFF,
        equalizer: TiltControls::OFF,
        reverb: ReverbControls::OFF,
        delay: DelayControls::OFF,
        compressor: CompressorControls::OFF,
        main_volume: 1.0,
    };
}

pub(crate) fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

pub(crate) fn log_knots(table: &[f64], position: f64) -> f64 {
    let last = (table.len() - 1) as f64;
    let scaled = position.clamp(0.0, 1.0) * last;
    let index = (scaled.floor() as usize).min(table.len() - 2);
    let fraction = scaled - index as f64;
    let (low, high) = (table[index].ln(), table[index + 1].ln());
    (low + fraction * (high - low)).exp()
}

pub(crate) fn widen([left, right]: [f64; 2], width: f32) -> [f64; 2] {
    let width = f64::from(finite_or(width, 1.0).clamp(0.0, 1.0));
    let mid = 0.5 * (left + right);
    let side = 0.5 * (left - right) * width;
    [mid + side, mid - side]
}

fn blend(dry: [f32; 2], wet: [f32; 2], level: f32) -> [f32; 2] {
    if level == 1.0 {
        return wet;
    }
    let level = f64::from(level);
    [0, 1].map(|c| {
        let d = f64::from(dry[c]);
        (d + level * (f64::from(wet[c]) - d)) as f32
    })
}

struct Switch {
    ramp: LinearRamp,
    on: bool,
    running: bool,
    steps: u32,
}

impl Switch {
    fn new(on: bool, steps: u32) -> Self {
        Self {
            ramp: LinearRamp::new(if on { 1.0 } else { 0.0 }),
            on,
            running: on,
            steps,
        }
    }

    fn advance(&mut self, on: bool) -> f32 {
        if on != self.on {
            self.on = on;
            self.ramp.set_target(if on { 1.0 } else { 0.0 }, self.steps);
        }
        self.ramp.next_value()
    }

    fn settle(&mut self) {
        self.ramp.finish();
    }
}

fn switches_on(controls: &Controls) -> [bool; 7] {
    [
        controls.distortion.on,
        controls.phaser.on,
        controls.chorus.on,
        controls.equalizer.on,
        controls.reverb.on,
        controls.delay.on,
        controls.compressor.on,
    ]
}

pub struct Effects {
    distortion: Distortion,
    phaser: Phaser,
    chorus: Chorus,
    tilt: Tilt,
    reverb: Room,
    delay: Delay,
    compressor: Compressor,
    switches: [Switch; 7],
}

impl Effects {
    pub fn new(controls: &Controls, sample_rate_hz: f32) -> Option<Self> {
        if !(sample_rate_hz.is_finite() && sample_rate_hz >= 8000.0) {
            return None;
        }
        let steps = (SWITCH_MS * 1e-3 * sample_rate_hz).round().max(1.0) as u32;
        let ons = switches_on(controls);
        Some(Self {
            distortion: Distortion::new(sample_rate_hz)?,
            phaser: Phaser::new(sample_rate_hz)?,
            chorus: Chorus::new(sample_rate_hz)?,
            tilt: Tilt::new(sample_rate_hz)?,
            reverb: Room::new(sample_rate_hz)?,
            delay: Delay::new(sample_rate_hz)?,
            compressor: Compressor::new(sample_rate_hz)?,
            switches: ons.map(|on| Switch::new(on, steps)),
        })
    }

    pub fn latency(&self) -> usize {
        self.distortion.latency()
    }

    pub fn restart(&mut self, controls: &Controls) {
        for (switch, on) in self.switches.iter_mut().zip(switches_on(controls)) {
            *switch = Switch::new(on, switch.steps);
        }
        self.reset();
    }

    pub fn reset(&mut self) {
        self.distortion.reset();
        self.phaser.reset();
        self.chorus.reset();
        self.tilt.reset();
        self.reverb.reset();
        self.delay.reset();
        self.compressor.reset();
        self.switches.iter_mut().for_each(Switch::settle);
    }

    fn stage(
        &mut self,
        index: usize,
        on: bool,
        frame: [f32; 2],
        process: impl FnOnce(&mut Self, [f32; 2]) -> [f32; 2],
        reset: impl FnOnce(&mut Self),
    ) -> [f32; 2] {
        let level = self.switches[index].advance(on);
        if level == 0.0 {
            if self.switches[index].running {
                self.switches[index].running = false;
                reset(self);
            }
            return frame;
        }
        self.switches[index].running = true;
        let wet = process(self, frame);
        blend(frame, wet, level)
    }

    pub fn process(&mut self, frame: [f32; 2], controls: &Controls) -> [f32; 2] {
        let frame = frame.map(|sample| finite_or(sample, 0.0));
        let level = self.switches[0].advance(controls.distortion.on);
        if level == 0.0 && self.switches[0].running {
            self.switches[0].running = false;
            self.distortion.reset_wet();
        }
        self.switches[0].running |= level > 0.0;
        let mut frame = self.distortion.process(frame, &controls.distortion, level);
        frame = self.stage(
            1,
            controls.phaser.on,
            frame,
            |fx, x| fx.phaser.process(x, &controls.phaser),
            |fx| fx.phaser.reset(),
        );
        frame = self.stage(
            2,
            controls.chorus.on,
            frame,
            |fx, x| fx.chorus.process(x, &controls.chorus),
            |fx| fx.chorus.reset(),
        );
        frame = self.stage(
            3,
            controls.equalizer.on,
            frame,
            |fx, x| fx.tilt.process(x, &controls.equalizer),
            |fx| fx.tilt.reset(),
        );
        frame = self.stage(
            4,
            controls.reverb.on,
            frame,
            |fx, x| fx.reverb.process(x, &controls.reverb),
            |fx| fx.reverb.reset(),
        );
        frame = self.stage(
            5,
            controls.delay.on,
            frame,
            |fx, x| fx.delay.process(x, &controls.delay),
            |fx| fx.delay.reset(),
        );
        frame = self.stage(
            6,
            controls.compressor.on,
            frame,
            |fx, x| fx.compressor.process(x, &controls.compressor),
            |fx| fx.compressor.reset(),
        );
        let main = finite_or(controls.main_volume, 0.0).clamp(0.0, 1.0);
        frame.map(|sample| crate::subnormal::flush_subnormal(sample * main))
    }

    pub fn gain_reduction_db(&self) -> f32 {
        self.compressor.gain_reduction_db()
    }
}

#[cfg(test)]
#[path = "effects_tests.rs"]
mod tests;

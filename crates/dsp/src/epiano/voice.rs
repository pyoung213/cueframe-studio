use super::{DAMPER_CONTACT_PERIODS, MAX_CONTACT_S, Pickup, Settings, THUMP_LEVEL};
use crate::modal::{
    MAX_MODE_DECAY_S, MAX_MODE_FRACTION, MIN_MODE_DECAY_S, MIN_MODE_HZ, Mallet, ModeDesign,
    ModeResonator, Ratio, SILENCE, Shape, TableMode, note_hz,
};

const IDLE_QUIET_SAMPLES: usize = 64;
const TINE_GAIN: f64 = 0.5;
const BAR_GAIN: f64 = 0.5;

const fn cantilever(index: usize, gain: f64, decay: f64) -> TableMode {
    TableMode {
        ratio: Ratio::Cantilever(index),
        gain,
        decay,
        shape: Shape::Uniform,
    }
}

pub const TINE: [TableMode; 4] = [
    cantilever(0, 1.0, 0.2),
    cantilever(1, 0.12, 0.05),
    cantilever(2, 0.03, 0.02),
    cantilever(3, 0.01, 0.012),
];

pub const MODES: usize = TINE.len() + 1;

fn contact_samples(seconds: f64, sample_rate_hz: f64) -> usize {
    (seconds.min(MAX_CONTACT_S) * sample_rate_hz + 0.5).floor() as usize
}

pub struct EpianoVoice {
    sample_rate_hz: f64,
    key: Option<u8>,
    frequency_hz: f64,
    released: bool,
    designs: [ModeDesign; MODES],
    resonators: [ModeResonator; MODES],
    lowest_hz: f64,
    mallet: Mallet,
    damper: Mallet,
    previous_force: f64,
    pickup: Pickup,
    quiet: usize,
    quiet_limit: usize,
}

impl EpianoVoice {
    pub fn new(sample_rate_hz: f32) -> Self {
        Self {
            sample_rate_hz: f64::from(sample_rate_hz),
            key: None,
            frequency_hz: 0.0,
            released: false,
            designs: [ModeDesign::default(); MODES],
            resonators: [ModeResonator::default(); MODES],
            lowest_hz: f64::INFINITY,
            mallet: Mallet::default(),
            damper: Mallet::default(),
            previous_force: 0.0,
            pickup: Pickup::default(),
            quiet: usize::MAX,
            quiet_limit: IDLE_QUIET_SAMPLES,
        }
    }

    pub fn key(&self) -> Option<u8> {
        self.key
    }

    pub fn modes(&self) -> &[ModeDesign] {
        &self.designs
    }

    pub fn pickup(&self) -> &Pickup {
        &self.pickup
    }

    pub fn contact_samples(&self) -> usize {
        self.mallet.length()
    }

    pub fn damper_samples(&self) -> usize {
        self.damper.length()
    }

    pub fn is_active(&self) -> bool {
        self.quiet <= self.quiet_limit
    }

    fn decay(&self, t60: f64, settings: &Settings) -> f64 {
        let t60 = if self.released {
            t60.min(settings.damper_s())
        } else {
            t60
        };
        t60.clamp(MIN_MODE_DECAY_S, MAX_MODE_DECAY_S)
    }

    fn tune(&mut self, index: usize, ratio: f64, gain: f64, t60: f64) {
        let frequency_hz = self.frequency_hz * ratio;
        if !(MIN_MODE_HZ..=MAX_MODE_FRACTION * self.sample_rate_hz).contains(&frequency_hz) {
            self.designs[index] = ModeDesign::default();
            self.resonators[index].mute();
            return;
        }
        self.lowest_hz = self.lowest_hz.min(frequency_hz);
        self.designs[index] =
            self.resonators[index].tune(frequency_hz, t60, gain, self.sample_rate_hz);
    }

    fn design(&mut self, settings: &Settings) {
        let bar_s = settings.bar_decay_s(self.frequency_hz);
        self.lowest_hz = f64::INFINITY;
        if !(MIN_MODE_HZ..=MAX_MODE_FRACTION * self.sample_rate_hz).contains(&self.frequency_hz) {
            for (design, resonator) in self.designs.iter_mut().zip(&mut self.resonators) {
                *design = ModeDesign::default();
                resonator.mute();
            }
            self.pickup
                .set(settings, self.frequency_hz, self.sample_rate_hz);
            return;
        }
        for (index, mode) in TINE.iter().enumerate() {
            let t60 = self.decay(bar_s * mode.decay, settings);
            self.tune(index, mode.ratio.value(), TINE_GAIN * mode.gain, t60);
        }
        let t60 = self.decay(bar_s, settings);
        self.tune(TINE.len(), 1.0, BAR_GAIN * settings.tone_bar(), t60);
        self.pickup
            .set(settings, self.frequency_hz, self.sample_rate_hz);
    }

    pub fn update(&mut self, settings: &Settings) {
        if self.key.is_some() {
            self.design(settings);
        }
    }

    fn clear(&mut self) {
        for resonator in &mut self.resonators {
            resonator.clear();
        }
        self.previous_force = 0.0;
        self.pickup.reset();
    }

    pub fn strike(&mut self, key: u8, velocity: f32, settings: &Settings) {
        if self.key != Some(key) || !self.is_active() {
            self.clear();
        }
        self.key = Some(key);
        self.frequency_hz = note_hz(key);
        self.released = false;
        self.design(settings);
        self.damper.stop();
        let velocity = f64::from(velocity.clamp(0.0, 1.0));
        let periods = settings.contact_periods(velocity);
        self.mallet.strike(
            contact_samples(periods / self.frequency_hz, self.sample_rate_hz),
            velocity,
        );
        self.quiet_limit = if self.lowest_hz.is_finite() {
            ((self.sample_rate_hz / self.lowest_hz).ceil() as usize + 1).max(IDLE_QUIET_SAMPLES)
        } else {
            IDLE_QUIET_SAMPLES
        };
        self.quiet = 0;
    }

    pub fn release(&mut self, settings: &Settings) {
        if self.key.is_none() {
            return;
        }
        self.released = true;
        self.design(settings);
        if settings.thump() > 0.0 && self.is_active() {
            let seconds = DAMPER_CONTACT_PERIODS / self.frequency_hz;
            self.damper.strike(
                contact_samples(seconds, self.sample_rate_hz),
                THUMP_LEVEL * settings.thump(),
            );
        }
    }

    pub fn reset(&mut self) {
        self.clear();
        self.key = None;
        self.released = false;
        self.mallet.stop();
        self.damper.stop();
        self.quiet = usize::MAX;
    }

    pub fn process(&mut self) -> f64 {
        if !self.is_active() {
            return 0.0;
        }
        let force = self.mallet.next_force() - self.damper.next_force();
        let input = self.previous_force;
        let mut displacement = 0.0;
        let mut energy = 0.0;
        for resonator in &mut self.resonators {
            let y = resonator.process(input);
            displacement += y;
            energy += y.abs();
        }
        self.previous_force = force;
        self.quiet = if force == 0.0 && energy < SILENCE {
            self.quiet.saturating_add(1)
        } else {
            0
        };
        self.pickup.process(displacement)
    }
}

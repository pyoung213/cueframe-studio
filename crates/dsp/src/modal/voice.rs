use super::{
    MAX_MODE_DECAY_S, MAX_MODE_FRACTION, MAX_MODES, MIN_MODE_DECAY_S, MIN_MODE_HZ, Model, SILENCE,
    Settings, TUBE_DECAY_S, note_hz,
};
use crate::resonator::{LN_1000, Mode, ResonatorBank};
use crate::subnormal::flush_state;
use std::f64::consts::TAU;

const IDLE_QUIET_SAMPLES: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ModeDesign {
    pub frequency_hz: f64,
    pub decay_s: f64,
    pub pole_radius: f64,
    pub input_gain: f64,
}

#[derive(Clone, Copy, Default)]
pub struct ModeResonator {
    feedback: [f64; 2],
    input_gain: f64,
    pole_radius: f64,
    state: [f64; 2],
}

impl ModeResonator {
    pub fn tune(
        &mut self,
        frequency_hz: f64,
        decay_s: f64,
        input_gain: f64,
        sample_rate_hz: f64,
    ) -> ModeDesign {
        let radius = (-LN_1000 / (decay_s * sample_rate_hz)).exp();
        let theta = TAU * frequency_hz / sample_rate_hz;
        if self.pole_radius > 0.0 {
            self.state[1] *= self.pole_radius / radius;
        }
        self.pole_radius = radius;
        self.feedback = [2.0 * radius * theta.cos(), radius * radius];
        self.input_gain = input_gain * radius * theta.sin();
        ModeDesign {
            frequency_hz,
            decay_s,
            pole_radius: radius,
            input_gain,
        }
    }

    pub fn mute(&mut self) {
        self.pole_radius = 0.0;
        self.feedback = [0.0; 2];
        self.input_gain = 0.0;
    }

    pub fn clear(&mut self) {
        self.state = [0.0; 2];
    }

    pub fn process(&mut self, input: f64) -> f64 {
        let [c1, c2] = self.feedback;
        let [y1, y2] = self.state;
        let y = flush_state(c1 * y1 - c2 * y2 + self.input_gain * input);
        self.state = [y, y1];
        y
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Mallet {
    length: usize,
    index: usize,
    velocity: f64,
}

impl Mallet {
    pub fn strike(&mut self, length: usize, velocity: f64) {
        self.length = length.max(1);
        self.index = 0;
        self.velocity = velocity;
    }

    pub fn stop(&mut self) {
        self.length = 0;
        self.index = 0;
    }

    pub fn length(&self) -> usize {
        self.length
    }

    pub fn next_force(&mut self) -> f64 {
        if self.index >= self.length {
            return 0.0;
        }
        let length = self.length as f64;
        let phase = TAU * (self.index as f64 + 0.5) / length;
        self.index += 1;
        self.velocity * (1.0 - phase.cos()) / length
    }
}

pub struct ModalVoice {
    sample_rate_hz: f64,
    key: Option<u8>,
    model: Model,
    frequency_hz: f64,
    released: bool,
    designs: [ModeDesign; MAX_MODES],
    resonators: [ModeResonator; MAX_MODES],
    count: usize,
    mallet: Mallet,
    previous_force: f64,
    tube: ResonatorBank,
    tube_mix: f64,
    quiet: usize,
    quiet_limit: usize,
}

impl ModalVoice {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            sample_rate_hz: f64::from(sample_rate_hz),
            key: None,
            model: Model::default(),
            frequency_hz: 0.0,
            released: false,
            designs: [ModeDesign::default(); MAX_MODES],
            resonators: [ModeResonator::default(); MAX_MODES],
            count: 0,
            mallet: Mallet::default(),
            previous_force: 0.0,
            tube: ResonatorBank::new(sample_rate_hz)?,
            tube_mix: 0.0,
            quiet: usize::MAX,
            quiet_limit: IDLE_QUIET_SAMPLES,
        })
    }

    pub fn key(&self) -> Option<u8> {
        self.key
    }

    pub fn modes(&self) -> &[ModeDesign] {
        &self.designs[..self.count]
    }

    pub fn pulse_length(&self) -> usize {
        self.mallet.length()
    }

    pub fn is_active(&self) -> bool {
        self.quiet <= self.quiet_limit
    }

    fn design(&mut self, settings: &Settings) {
        let table = self.model.modes();
        let total: f64 = table.iter().map(|mode| mode.gain).sum();
        let (position, damping, decay_s) =
            (settings.position(), settings.damping(), settings.decay_s());
        let release_s = settings.release_s();
        let rate = self.sample_rate_hz;
        self.count = table.len();
        for ((mode, design), resonator) in table
            .iter()
            .zip(&mut self.designs)
            .zip(&mut self.resonators)
        {
            let ratio = mode.ratio.value();
            let frequency_hz = self.frequency_hz * ratio;
            if !(MIN_MODE_HZ..=MAX_MODE_FRACTION * rate).contains(&frequency_hz) {
                *design = ModeDesign::default();
                resonator.mute();
                continue;
            }
            let mut t60 = decay_s * mode.decay * ratio.powf(-damping);
            if self.released {
                t60 = t60.min(release_s);
            }
            let t60 = t60.clamp(MIN_MODE_DECAY_S, MAX_MODE_DECAY_S);
            let input_gain = mode.gain / total * mode.shape.weight(position);
            *design = resonator.tune(frequency_hz, t60, input_gain, rate);
        }
        self.tube_mix = settings.tube();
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
        self.tube.reset();
        self.previous_force = 0.0;
    }

    pub fn strike(&mut self, key: u8, velocity: f32, settings: &Settings) {
        if self.key != Some(key) || self.model != settings.model || !self.is_active() {
            self.clear();
        }
        self.key = Some(key);
        self.model = settings.model;
        self.frequency_hz = note_hz(key);
        self.released = false;
        self.design(settings);
        self.mallet.strike(
            (settings.contact_s() * self.sample_rate_hz + 0.5).floor() as usize,
            f64::from(velocity.clamp(0.0, 1.0)),
        );
        self.tube.set_modes(&[Mode {
            frequency_hz: self.frequency_hz as f32,
            decay_s: TUBE_DECAY_S,
            gain: 1.0,
        }]);
        let lowest = self.designs[..self.count]
            .iter()
            .map(|design| design.frequency_hz)
            .filter(|&hz| hz > 0.0)
            .fold(f64::INFINITY, f64::min);
        self.quiet_limit = if lowest.is_finite() {
            ((self.sample_rate_hz / lowest).ceil() as usize + 1).max(IDLE_QUIET_SAMPLES)
        } else {
            IDLE_QUIET_SAMPLES
        };
        self.quiet = 0;
    }

    pub fn release(&mut self, settings: &Settings) {
        if self.key.is_some() {
            self.released = true;
            self.design(settings);
        }
    }

    pub fn reset(&mut self) {
        self.clear();
        self.key = None;
        self.released = false;
        self.mallet.stop();
        self.quiet = usize::MAX;
    }

    pub fn process(&mut self) -> f64 {
        if !self.is_active() {
            return 0.0;
        }
        let force = self.mallet.next_force();
        let input = self.previous_force;
        let mut dry = 0.0;
        let mut energy = 0.0;
        for resonator in &mut self.resonators[..self.count] {
            let y = resonator.process(input);
            dry += y;
            energy += y.abs();
        }
        self.previous_force = force;
        let wet = f64::from(self.tube.process(dry as f32));
        energy += (self.tube_mix * wet).abs();
        self.quiet = if force == 0.0 && energy < SILENCE {
            self.quiet.saturating_add(1)
        } else {
            0
        };
        dry + self.tube_mix * wet
    }
}

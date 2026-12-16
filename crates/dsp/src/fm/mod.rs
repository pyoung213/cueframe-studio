use crate::modulation::{AdsrTimes, Envelope, EnvelopeCurve, Retrigger};
use crate::voice::{Note, Steal, VoiceAllocator, VoiceState};
use std::f64::consts::{PI, TAU};

pub const OPERATORS: usize = 4;
pub const FEEDBACK_OPERATOR: usize = 3;
pub const MAX_INDEX: f64 = 4.0 * PI;
pub const MAX_FEEDBACK: f64 = PI;
pub const MIN_RATIO: f32 = 0.5;
pub const MAX_RATIO: f32 = 32.0;
pub const MIN_FIXED_HZ: f32 = 1.0;
pub const MAX_FIXED_HZ: f32 = 20_000.0;
pub const MAX_DETUNE_CENTS: f32 = 100.0;
pub const MAX_STAGE_MS: f32 = 20_000.0;
pub const MAX_BEND_SEMITONES: f32 = 48.0;
pub const MAX_INCREMENT: f64 = 0.5;
pub const MIN_RATE_HZ: f32 = 8000.0;
pub const MAX_RATE_HZ: f32 = 768_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Algorithm {
    pub modulators: [u8; OPERATORS],
    pub carriers: u8,
}

const fn bits(operators: &[usize]) -> u8 {
    let mut mask = 0;
    let mut i = 0;
    while i < operators.len() {
        mask |= 1 << operators[i];
        i += 1;
    }
    mask
}

pub const ALGORITHMS: [Algorithm; 8] = [
    Algorithm {
        modulators: [bits(&[1]), bits(&[2]), bits(&[3]), 0],
        carriers: bits(&[0]),
    },
    Algorithm {
        modulators: [bits(&[1]), bits(&[2, 3]), 0, 0],
        carriers: bits(&[0]),
    },
    Algorithm {
        modulators: [bits(&[1, 3]), bits(&[2]), 0, 0],
        carriers: bits(&[0]),
    },
    Algorithm {
        modulators: [bits(&[1, 2]), 0, bits(&[3]), 0],
        carriers: bits(&[0]),
    },
    Algorithm {
        modulators: [bits(&[1]), 0, bits(&[3]), 0],
        carriers: bits(&[0, 2]),
    },
    Algorithm {
        modulators: [bits(&[3]), bits(&[3]), bits(&[3]), 0],
        carriers: bits(&[0, 1, 2]),
    },
    Algorithm {
        modulators: [0, 0, bits(&[3]), 0],
        carriers: bits(&[0, 1, 2]),
    },
    Algorithm {
        modulators: [0; OPERATORS],
        carriers: bits(&[0, 1, 2, 3]),
    },
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OperatorSettings {
    pub fixed: bool,
    pub ratio: f32,
    pub fixed_hz: f32,
    pub detune_cents: f32,
    pub level: f32,
    pub velocity_sensitivity: f32,
    pub envelope: AdsrTimes,
}

impl Default for OperatorSettings {
    fn default() -> Self {
        Self {
            fixed: false,
            ratio: 1.0,
            fixed_hz: 440.0,
            detune_cents: 0.0,
            level: 1.0,
            velocity_sensitivity: 0.0,
            envelope: AdsrTimes {
                attack_ms: 0.0,
                decay_ms: 0.0,
                sustain: 1.0,
                release_ms: 0.0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub algorithm: usize,
    pub feedback: f32,
    pub operators: [OperatorSettings; OPERATORS],
}

impl Default for Patch {
    fn default() -> Self {
        Self {
            algorithm: 0,
            feedback: 0.0,
            operators: [OperatorSettings::default(); OPERATORS],
        }
    }
}

fn finite_clamp(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        low.max(0.0).min(high)
    } else {
        value.clamp(low, high)
    }
}

#[derive(Clone, Copy)]
struct Tuning {
    fixed: bool,
    ratio: f64,
    fixed_hz: f64,
    detune: f64,
}

#[derive(Clone, Copy)]
struct Prepared {
    algorithm: Algorithm,
    carrier_scale: f64,
    feedback: f64,
    tuning: [Tuning; OPERATORS],
    levels: [f64; OPERATORS],
    sensitivities: [f64; OPERATORS],
    envelopes: [AdsrTimes; OPERATORS],
}

impl Prepared {
    fn new(patch: &Patch) -> Self {
        let algorithm = ALGORITHMS[patch.algorithm.min(ALGORITHMS.len() - 1)];
        let operator = |i: usize| patch.operators[i];
        Self {
            algorithm,
            carrier_scale: 1.0 / f64::from(algorithm.carriers.count_ones()),
            feedback: f64::from(finite_clamp(patch.feedback, 0.0, 1.0)) * MAX_FEEDBACK,
            tuning: std::array::from_fn(|i| {
                let settings = operator(i);
                let cents =
                    finite_clamp(settings.detune_cents, -MAX_DETUNE_CENTS, MAX_DETUNE_CENTS);
                Tuning {
                    fixed: settings.fixed,
                    ratio: f64::from(finite_clamp(settings.ratio, MIN_RATIO, MAX_RATIO)),
                    fixed_hz: f64::from(finite_clamp(
                        settings.fixed_hz,
                        MIN_FIXED_HZ,
                        MAX_FIXED_HZ,
                    )),
                    detune: 2.0_f64.powf(f64::from(cents) / 1200.0),
                }
            }),
            levels: std::array::from_fn(|i| f64::from(finite_clamp(operator(i).level, 0.0, 1.0))),
            sensitivities: std::array::from_fn(|i| {
                f64::from(finite_clamp(operator(i).velocity_sensitivity, 0.0, 1.0))
            }),
            envelopes: std::array::from_fn(|i| {
                let times = operator(i).envelope;
                AdsrTimes {
                    attack_ms: finite_clamp(times.attack_ms, 0.0, MAX_STAGE_MS),
                    decay_ms: finite_clamp(times.decay_ms, 0.0, MAX_STAGE_MS),
                    sustain: finite_clamp(times.sustain, 0.0, 1.0),
                    release_ms: finite_clamp(times.release_ms, 0.0, MAX_STAGE_MS),
                }
            }),
        }
    }

    fn increment(&self, operator: usize, key_hz: f64, bend: f64, sample_rate_hz: f64) -> f64 {
        let tuning = self.tuning[operator];
        let base = if tuning.fixed {
            tuning.fixed_hz
        } else {
            key_hz * bend * tuning.ratio
        };
        (base * tuning.detune / sample_rate_hz).min(MAX_INCREMENT)
    }

    fn gain(&self, operator: usize, velocity: f64) -> f64 {
        self.levels[operator] * (1.0 - self.sensitivities[operator] * (1.0 - velocity))
    }
}

struct Operator {
    phase: f64,
    increment: f64,
    gain: f64,
    envelope: Envelope,
}

struct Voice {
    operators: [Operator; OPERATORS],
    key_hz: f64,
    velocity: f64,
    history: [f64; 2],
}

impl Voice {
    fn new() -> Self {
        Self {
            operators: std::array::from_fn(|_| Operator {
                phase: 0.0,
                increment: 0.0,
                gain: 0.0,
                envelope: Envelope::new(EnvelopeCurve::Exponential, Retrigger::FromCurrent),
            }),
            key_hz: 0.0,
            velocity: 0.0,
            history: [0.0; 2],
        }
    }

    fn sounding(&self, algorithm: Algorithm) -> bool {
        self.operators
            .iter()
            .enumerate()
            .any(|(i, op)| algorithm.carriers & (1 << i) != 0 && op.envelope.is_active())
    }

    fn reset(&mut self) {
        for operator in &mut self.operators {
            operator.envelope.reset();
            operator.phase = 0.0;
        }
        self.history = [0.0; 2];
    }

    fn update(&mut self, prepared: &Prepared, bend: f64, sample_rate_hz: f32) {
        for (i, operator) in self.operators.iter_mut().enumerate() {
            operator.increment =
                prepared.increment(i, self.key_hz, bend, f64::from(sample_rate_hz));
            operator.gain = prepared.gain(i, self.velocity);
            operator
                .envelope
                .set_times(prepared.envelopes[i], sample_rate_hz);
        }
    }

    fn retune(&mut self, prepared: &Prepared, bend: f64, sample_rate_hz: f32) {
        for (i, operator) in self.operators.iter_mut().enumerate() {
            operator.increment =
                prepared.increment(i, self.key_hz, bend, f64::from(sample_rate_hz));
        }
    }

    fn start(&mut self, key: u8, velocity: f32, prepared: &Prepared, bend: f64, rate: f32) {
        if !self.sounding(prepared.algorithm) {
            self.reset();
        }
        self.key_hz = 440.0 * 2.0_f64.powf((f64::from(key) - 69.0) / 12.0);
        self.velocity = f64::from(velocity);
        self.update(prepared, bend, rate);
        for operator in &mut self.operators {
            operator.envelope.note_on();
        }
    }

    fn release(&mut self) {
        for operator in &mut self.operators {
            operator.envelope.note_off();
        }
    }

    fn process(&mut self, prepared: &Prepared) -> f64 {
        let algorithm = prepared.algorithm;
        let mut outputs = [0.0; OPERATORS];
        for i in (0..OPERATORS).rev() {
            let mut modulation = 0.0;
            for (source, output) in outputs.iter().enumerate().skip(i + 1) {
                if algorithm.modulators[i] & (1 << source) != 0 {
                    modulation += output;
                }
            }
            modulation *= MAX_INDEX;
            if i == FEEDBACK_OPERATOR {
                modulation += prepared.feedback * ((self.history[0] + self.history[1]) * 0.5);
            }
            let operator = &mut self.operators[i];
            let envelope = f64::from(operator.envelope.process());
            outputs[i] = (TAU * operator.phase + modulation).sin() * operator.gain * envelope;
            operator.phase = (operator.phase + operator.increment).fract();
        }
        self.history = [outputs[FEEDBACK_OPERATOR], self.history[0]];
        let mut sum = 0.0;
        for (i, output) in outputs.iter().enumerate() {
            if algorithm.carriers & (1 << i) != 0 {
                sum += output;
            }
        }
        sum * prepared.carrier_scale
    }
}

pub struct Synth<const VOICES: usize> {
    sample_rate_hz: f32,
    prepared: Prepared,
    bend: f64,
    allocator: VoiceAllocator<VOICES>,
    voices: [Voice; VOICES],
}

impl<const VOICES: usize> Synth<VOICES> {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        Some(Self {
            sample_rate_hz,
            prepared: Prepared::new(&Patch::default()),
            bend: 1.0,
            allocator: VoiceAllocator::new(Steal::Oldest),
            voices: std::array::from_fn(|_| Voice::new()),
        })
    }

    pub fn set_patch(&mut self, patch: &Patch) {
        self.prepared = Prepared::new(patch);
        for voice in &mut self.voices {
            voice.update(&self.prepared, self.bend, self.sample_rate_hz);
        }
    }

    pub fn set_bend(&mut self, semitones: f32) {
        let semitones = finite_clamp(semitones, -MAX_BEND_SEMITONES, MAX_BEND_SEMITONES);
        self.bend = 2.0_f64.powf(f64::from(semitones) / 12.0);
        for voice in &mut self.voices {
            voice.retune(&self.prepared, self.bend, self.sample_rate_hz);
        }
    }

    pub fn note_on(&mut self, note: Note, velocity: f32) {
        if !velocity.is_finite() || velocity <= 0.0 {
            self.note_off(note);
            return;
        }
        let Some(allocation) = self.allocator.note_on(note, velocity, |_| 0.0) else {
            return;
        };
        let velocity = self.allocator.velocity(allocation.voice);
        self.voices[allocation.voice].start(
            note.key,
            velocity,
            &self.prepared,
            self.bend,
            self.sample_rate_hz,
        );
    }

    pub fn note_off(&mut self, note: Note) {
        if let Some(voice) = self.allocator.note_off(note) {
            self.voices[voice].release();
        }
    }

    pub fn set_sustain(&mut self, down: bool) {
        let voices = &mut self.voices;
        self.allocator
            .set_sustain(down, |voice| voices[voice].release());
    }

    pub fn choke(&mut self, note: Note) {
        if let Some(voice) = self.allocator.choke(note) {
            self.voices[voice].reset();
        }
    }

    pub fn release_all(&mut self) {
        let voices = &mut self.voices;
        self.allocator.release_all(|voice| voices[voice].release());
    }

    pub fn reset(&mut self) {
        self.allocator.release_all(|_| {});
        for (index, voice) in self.voices.iter_mut().enumerate() {
            voice.reset();
            self.allocator.finished(index);
        }
    }

    pub fn is_active(&self) -> bool {
        self.voices
            .iter()
            .any(|voice| voice.sounding(self.prepared.algorithm))
    }

    pub fn process(&mut self) -> f32 {
        let mut sum = 0.0;
        for (index, voice) in self.voices.iter_mut().enumerate() {
            if voice.sounding(self.prepared.algorithm) {
                sum += voice.process(&self.prepared);
            } else {
                if voice.operators.iter().any(|op| op.envelope.is_active()) {
                    voice.reset();
                }
                if self.allocator.state(index) == VoiceState::Released {
                    self.allocator.finished(index);
                }
            }
        }
        sum as f32
    }
}

#[cfg(test)]
#[path = "fm_tests.rs"]
mod tests;

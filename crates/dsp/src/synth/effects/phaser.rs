use super::finite_or;
use crate::modulation::{Lfo, LfoShape, Rate};
use crate::subnormal::flush_state;

pub const PHASER_STAGES: usize = 6;
const PHASER_SECTIONS_PER_STAGE: usize = 2;
const PHASER_INSTANCES: usize = 2;
const PHASER_OVERSAMPLING: usize = 2;
pub(super) const PHASER_PITCH_HZ: f64 = 13.75;
pub(super) const PHASER_PITCH_OCTAVES: f64 = 10.0;
const PHASER_CENTER_PITCH: (f64, f64) = (3.0, -1.0);
pub const PHASER_LFO_DEPTH: f64 = 0.2;
const PHASER_FEEDBACK_SCALE: f64 = 0.9;
const PHASER_HIGH_PASS_HZ: f64 = 40.0;
pub const PHASER_MAX_LFO_GAIN: f32 = 10.0;
pub const PHASER_MAX_FEEDBACK: f32 = 0.95;
pub const PHASER_MAX_RATE_HZ: f32 = 40.0;
const PITCHES: usize = PHASER_STAGES / PHASER_SECTIONS_PER_STAGE;
type Poles = [(f64, f64); PITCHES];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhaserControls {
    pub on: bool,
    pub center: f32,
    pub spread: f32,
    pub feedback: f32,
    pub lfo_gain: f32,
    pub rate_hz: f32,
    pub offset: f32,
    pub width: f32,
    pub mix: f32,
}

impl PhaserControls {
    pub const OFF: Self = Self {
        on: false,
        center: 0.5,
        spread: 0.0,
        feedback: 0.0,
        lfo_gain: 0.0,
        rate_hz: 0.5,
        offset: 0.0,
        width: 1.0,
        mix: 0.5,
    };
}

pub(super) fn phaser_pitch(center: f64) -> f64 {
    PHASER_CENTER_PITCH.0 * center + PHASER_CENTER_PITCH.1
}

pub(super) fn phaser_highest_pitch(sample_rate_hz: f32) -> f64 {
    (f64::from(sample_rate_hz) / PHASER_PITCH_HZ).log2() / PHASER_PITCH_OCTAVES
}

pub(super) fn phaser_pole(pitch: f64, highest: f64, sample_rate_hz: f32) -> f64 {
    let rate = PHASER_OVERSAMPLING as f64 * f64::from(sample_rate_hz);
    let pitch = if pitch.is_nan() {
        0.0
    } else {
        pitch.clamp(0.0, highest)
    };
    let hz = PHASER_PITCH_HZ * (PHASER_PITCH_OCTAVES * pitch).exp2();
    (-std::f64::consts::TAU * hz / rate).exp()
}

#[derive(Clone, Copy, Default)]
struct Chain {
    high_pass_in: f64,
    high_pass_out: f64,
    states: [f64; PHASER_STAGES],
    last: f64,
}

impl Chain {
    fn process(&mut self, input: f64, poles: &Poles, high_pass: f64, feedback: f64) -> f64 {
        self.high_pass_out =
            flush_state(high_pass * (self.high_pass_out + input - self.high_pass_in));
        self.high_pass_in = input;
        for _ in 0..PHASER_OVERSAMPLING {
            let mut signal = self.high_pass_out + feedback * self.last;
            for (k, state) in self.states.iter_mut().enumerate() {
                let (a, norm) = poles[k / PHASER_SECTIONS_PER_STAGE];
                let output = norm * *state - a * signal;
                *state = flush_state(norm * signal + a * *state);
                signal = output;
            }
            self.last = flush_state(signal);
        }
        self.last
    }
}

#[derive(Clone, Copy, Default)]
struct Instance {
    chains: [Chain; 2],
}

struct Mix {
    dry: f64,
    same: f64,
    other: f64,
    feedback: f64,
}

impl Instance {
    fn process(
        &mut self,
        input: [f64; 2],
        poles: &[Poles; 2],
        high_pass: f64,
        mix: &Mix,
    ) -> [f64; 2] {
        let wet =
            [0, 1].map(|c| self.chains[c].process(input[c], &poles[c], high_pass, mix.feedback));
        [0, 1].map(|c| mix.dry * input[c] + mix.same * wet[c] + mix.other * wet[1 - c])
    }
}

pub(super) struct Phaser {
    lfos: [Lfo; 2],
    instances: [Instance; PHASER_INSTANCES],
    high_pass: f64,
    applied: (f32, f32),
    still: Option<((f64, f64), Poles)>,
    highest: f64,
    sample_rate_hz: f32,
}

impl Phaser {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let high_pass =
            (-std::f64::consts::TAU * PHASER_HIGH_PASS_HZ / f64::from(sample_rate_hz)).exp();
        Some(Self {
            lfos: [(); 2].map(|()| Lfo::new(LfoShape::Sine, 0)),
            instances: [Instance::default(); PHASER_INSTANCES],
            high_pass,
            applied: (f32::NAN, f32::NAN),
            still: None,
            highest: phaser_highest_pitch(sample_rate_hz),
            sample_rate_hz,
        })
    }

    pub(super) fn reset(&mut self) {
        self.lfos.iter_mut().for_each(Lfo::retrigger);
        self.instances = [Instance::default(); PHASER_INSTANCES];
    }

    fn apply(&mut self, controls: &PhaserControls) {
        let rate = finite_or(controls.rate_hz, 0.0).clamp(0.0, PHASER_MAX_RATE_HZ);
        let offset = finite_or(controls.offset, 0.0).clamp(0.0, 0.5);
        if (rate, offset) == self.applied {
            return;
        }
        self.applied = (rate, offset);
        for lfo in &mut self.lfos {
            lfo.set_rate(Rate::Hz(rate), 120.0, self.sample_rate_hz);
        }
        self.lfos[1].set_phase_offset(f64::from(offset));
    }

    fn poles(&self, pitch: f64, spread: f64) -> Poles {
        std::array::from_fn(|i| {
            let a = phaser_pole(
                pitch + spread * (i as f64 - 1.0),
                self.highest,
                self.sample_rate_hz,
            );
            (a, (1.0 - a * a).sqrt())
        })
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &PhaserControls) -> [f32; 2] {
        self.apply(controls);
        let center = phaser_pitch(f64::from(finite_or(controls.center, 0.5).clamp(0.0, 1.0)));
        let spread = f64::from(finite_or(controls.spread, 0.0).clamp(0.0, 1.0));
        let depth = PHASER_LFO_DEPTH
            * f64::from(finite_or(controls.lfo_gain, 0.0).clamp(0.0, PHASER_MAX_LFO_GAIN));
        let feedback = PHASER_FEEDBACK_SCALE
            * f64::from(
                finite_or(controls.feedback, 0.0).clamp(-PHASER_MAX_FEEDBACK, PHASER_MAX_FEEDBACK),
            );
        let wet = f64::from(finite_or(controls.mix, 0.0).clamp(0.0, 1.0));
        let width = f64::from(finite_or(controls.width, 1.0).clamp(0.0, 1.0));
        let dry = 1.0 - 0.5 * wet;
        let scale = (1.0 - 0.5 * feedback.abs()) * dry * 0.5 * wet;
        let mix = Mix {
            dry,
            same: scale * (1.0 + width),
            other: scale * (1.0 - width),
            feedback,
        };
        let lfo = [0, 1].map(|c| f64::from(self.lfos[c].process()));
        let poles = if depth == 0.0 {
            let key = (center, spread);
            match self.still {
                Some((applied, poles)) if applied == key => [poles; 2],
                _ => {
                    let poles = self.poles(center, spread);
                    self.still = Some((key, poles));
                    [poles; 2]
                }
            }
        } else {
            let left = self.poles(center + depth * lfo[0], spread);
            if lfo[1] == lfo[0] {
                [left; 2]
            } else {
                [left, self.poles(center + depth * lfo[1], spread)]
            }
        };
        let input = frame.map(f64::from);
        let output = self.instances.iter_mut().fold(input, |signal, instance| {
            instance.process(signal, &poles, self.high_pass, &mix)
        });
        let top = f64::from(f32::MAX);
        output.map(|sample| sample.clamp(-top, top) as f32)
    }
}

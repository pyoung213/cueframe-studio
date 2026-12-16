use crate::delay::Line;
use crate::modulation::{Lfo, LfoShape, Rate};
use crate::subnormal::{flush_state, flush_subnormal};

pub const LINES: usize = 8;
pub const LINE_MS: [f64; LINES] = [29.7, 37.1, 41.1, 43.7, 53.0, 59.9, 67.7, 73.1];
pub const MOD_RATES_HZ: [f32; LINES] = [0.21, 0.27, 0.33, 0.39, 0.45, 0.51, 0.57, 0.63];
pub const MOD_MS: f64 = 0.3;
pub const EARLY_TAPS: [(f64, f32, f32); 6] = [
    (7.1, 0.8, 0.3),
    (11.3, 0.3, 0.75),
    (17.9, 0.6, 0.45),
    (23.3, 0.4, 0.6),
    (31.7, 0.45, 0.25),
    (37.1, 0.2, 0.4),
];
pub const INPUT_SIGNS: [f32; LINES] = [1.0, 1.0, -1.0, 1.0, -1.0, -1.0, 1.0, -1.0];
pub const LEFT_SIGNS: [f64; LINES] = [1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0];
pub const RIGHT_SIGNS: [f64; LINES] = [1.0, -1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0];
pub const FREEZE_MS: f64 = 50.0;
pub const MIN_DAMPING_HZ: f32 = 20.0;
pub const MAX_PREDELAY_MS: f64 = 200.0;
pub const MIN_SIZE: f32 = 0.5;
pub const MAX_SIZE: f32 = 2.0;
pub const MIN_DECAY_S: f32 = 0.1;
pub const MAX_DECAY_S: f32 = 30.0;
const INPUT_GAIN: f32 = 0.5;
const OUTPUT_GAIN: f64 = 0.353_553_390_593_273_8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub predelay_ms: f32,
    pub size: f32,
    pub decay_s: f32,
    pub damping_hz: f32,
    pub modulation: f32,
    pub freeze: bool,
    pub mix: f32,
}

impl Controls {
    pub const NEUTRAL: Self = Self {
        predelay_ms: 10.0,
        size: 1.0,
        decay_s: 2.0,
        damping_hz: 8000.0,
        modulation: 0.5,
        freeze: false,
        mix: 0.0,
    };
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

struct Ring {
    buffer: Vec<f32>,
    write: usize,
}

impl Ring {
    fn push(&mut self, sample: f32) {
        self.write = (self.write + 1) % self.buffer.len();
        self.buffer[self.write] = flush_subnormal(sample);
    }

    fn tap(&self, delay_samples: usize) -> f32 {
        let len = self.buffer.len();
        self.buffer[(self.write + len - delay_samples % len) % len]
    }
}

fn hadamard(values: &mut [f64; LINES]) {
    let mut span = 1;
    while span < LINES {
        for start in (0..LINES).step_by(2 * span) {
            for i in start..start + span {
                let (a, b) = (values[i], values[i + span]);
                values[i] = a + b;
                values[i + span] = a - b;
            }
        }
        span *= 2;
    }
    for value in values.iter_mut() {
        *value *= OUTPUT_GAIN;
    }
}

pub struct Reverb {
    lines: Vec<Line>,
    lfos: [Lfo; LINES],
    damping: [f64; LINES],
    early: Ring,
    delays: [f64; LINES],
    gains: [f64; LINES],
    damping_coefficient: f64,
    applied: (f32, f32, f32),
    frozen: f64,
    sample_rate_hz: f32,
}

impl Reverb {
    pub fn new(controls: Controls, sample_rate_hz: f32) -> Option<Self> {
        let rate = f64::from(sample_rate_hz);
        let longest = LINE_MS[LINES - 1] * f64::from(MAX_SIZE) * 1e-3 * rate + MOD_MS * 1e-3 * rate;
        if !(longest.is_finite() && rate >= 8000.0) {
            return None;
        }
        let mut lines = Vec::new();
        lines.try_reserve_exact(LINES).ok()?;
        for _ in 0..LINES {
            lines.push(Line::new(longest.ceil() as usize + 4)?);
        }
        let early_ms = MAX_PREDELAY_MS + EARLY_TAPS[5].0 * f64::from(MAX_SIZE);
        let mut buffer = Vec::new();
        let early_len = (early_ms * 1e-3 * rate).ceil() as usize + 1;
        buffer.try_reserve_exact(early_len).ok()?;
        buffer.resize(early_len, 0.0);
        let mut lfos = [(); LINES].map(|()| Lfo::new(LfoShape::Sine, 0));
        for (i, lfo) in lfos.iter_mut().enumerate() {
            lfo.set_rate(Rate::Hz(MOD_RATES_HZ[i]), 120.0, sample_rate_hz);
            lfo.set_phase_offset(i as f64 / LINES as f64);
        }
        let mut reverb = Self {
            lines,
            lfos,
            damping: [0.0; LINES],
            early: Ring { buffer, write: 0 },
            delays: [2.0; LINES],
            gains: [0.0; LINES],
            damping_coefficient: 0.0,
            applied: (f32::NAN, f32::NAN, f32::NAN),
            frozen: if controls.freeze { 1.0 } else { 0.0 },
            sample_rate_hz,
        };
        reverb.apply(controls);
        Some(reverb)
    }

    pub fn reset(&mut self) {
        self.lines.iter_mut().for_each(Line::reset);
        self.damping = [0.0; LINES];
        self.early.buffer.fill(0.0);
        self.early.write = 0;
        for (i, lfo) in self.lfos.iter_mut().enumerate() {
            lfo.retrigger();
            lfo.set_phase_offset(i as f64 / LINES as f64);
        }
    }

    pub fn loop_gains(&self) -> [f64; LINES] {
        self.gains
    }

    pub fn loop_delays(&self) -> [f64; LINES] {
        self.delays
    }

    fn apply(&mut self, controls: Controls) {
        let size = finite_or(controls.size, 1.0).clamp(MIN_SIZE, MAX_SIZE);
        let decay = finite_or(controls.decay_s, 1.0).clamp(MIN_DECAY_S, MAX_DECAY_S);
        let damping_hz = finite_or(controls.damping_hz, f32::INFINITY).max(MIN_DAMPING_HZ);
        if (size, decay, damping_hz) == self.applied {
            return;
        }
        self.applied = (size, decay, damping_hz);
        let rate = f64::from(self.sample_rate_hz);
        for ((delay, gain), ms) in self.delays.iter_mut().zip(&mut self.gains).zip(LINE_MS) {
            *delay = (ms * f64::from(size) * 1e-3 * rate).round().max(2.0);
            *gain = 10f64.powf(-3.0 * *delay / (f64::from(decay) * rate));
        }
        let cutoff = f64::from(damping_hz);
        self.damping_coefficient = if cutoff < 0.45 * rate {
            (-std::f64::consts::TAU * cutoff / rate).exp()
        } else {
            0.0
        };
    }

    fn early(&self, predelay: usize, size: f64) -> [f32; 2] {
        let rate = f64::from(self.sample_rate_hz);
        let mut sum = [0.0f32; 2];
        for &(ms, left, right) in &EARLY_TAPS {
            let tap = self
                .early
                .tap(predelay + (ms * size * 1e-3 * rate).round() as usize);
            sum[0] += left * tap;
            sum[1] += right * tap;
        }
        sum
    }

    fn tank(&mut self, input: f32, modulation: f64) -> [f32; 2] {
        let open = 1.0 - self.frozen;
        let excursion = open * modulation * MOD_MS * 1e-3 * f64::from(self.sample_rate_hz);
        let mut taps = [0.0f64; LINES];
        for ((tap, lfo), (line, delay)) in taps
            .iter_mut()
            .zip(&mut self.lfos)
            .zip(self.lines.iter().zip(self.delays))
        {
            *tap = line.read(delay + f64::from(lfo.process()) * excursion);
        }
        let mut mixed = taps;
        let c = open * self.damping_coefficient;
        for ((value, state), gain) in mixed.iter_mut().zip(&mut self.damping).zip(self.gains) {
            *state = flush_state((1.0 - c) * *value + c * *state);
            let gain = if self.frozen == 0.0 {
                gain
            } else {
                1.0 - open * (1.0 - gain)
            };
            *value = gain * *state;
        }
        hadamard(&mut mixed);
        for ((line, value), sign) in self.lines.iter_mut().zip(mixed).zip(INPUT_SIGNS) {
            line.write(value as f32 + sign * INPUT_GAIN * input);
        }
        let left: f64 = taps.iter().zip(LEFT_SIGNS).map(|(t, s)| t * s).sum();
        let right: f64 = taps.iter().zip(RIGHT_SIGNS).map(|(t, s)| t * s).sum();
        [(left * OUTPUT_GAIN) as f32, (right * OUTPUT_GAIN) as f32]
    }

    pub fn process(&mut self, frame: [f32; 2], controls: Controls) -> [f32; 2] {
        self.apply(controls);
        let rate = f64::from(self.sample_rate_hz);
        let predelay_ms =
            f64::from(finite_or(controls.predelay_ms, 0.0)).clamp(0.0, MAX_PREDELAY_MS);
        let predelay = (predelay_ms * 1e-3 * rate).round() as usize;
        let step = 1.0 / (FREEZE_MS * 1e-3 * rate);
        self.frozen = if controls.freeze {
            (self.frozen + step).min(1.0)
        } else {
            (self.frozen - step).max(0.0)
        };
        let open = (1.0 - self.frozen) as f32;
        let input = 0.5 * (finite_or(frame[0], 0.0) + finite_or(frame[1], 0.0));
        self.early.push(open * input);
        let early = self.early(predelay, f64::from(self.applied.0));
        let modulation = f64::from(finite_or(controls.modulation, 0.0).clamp(0.0, 1.0));
        let late = self.tank(open * self.early.tap(predelay), modulation);
        let mix = finite_or(controls.mix, 0.0).clamp(0.0, 1.0);
        [0, 1].map(|c| (1.0 - mix) * frame[c] + mix * (early[c] + late[c]))
    }
}

#[cfg(test)]
#[path = "reverb_tests.rs"]
mod tests;

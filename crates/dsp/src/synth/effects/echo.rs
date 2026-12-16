use super::{finite_or, widen};
use crate::delay::Line;
use crate::dynamics::coefficient;
use crate::subnormal::flush_state;

pub const MAX_DELAY_MS: f32 = 3000.0;
pub const DELAY_FEEDBACK_SCALE: f64 = 0.97;
pub const DELAY_WET_POWER: f64 = 2.2;
pub const PING_PONG_INPUT: f64 = 0.5;
pub const DIFFUSER_MS: [f64; 2] = [9.7, 13.3];
pub const DIFFUSER_GAIN: f64 = 0.7;
pub const DELAY_GLIDE_MS: f32 = 50.0;
pub const HIGH_CUT_BYPASS_HZ: f32 = 20000.0;
const WRITE_LIMIT: f64 = 1e30;
const LOWEST_HZ: f32 = 10.0;
const HIGHEST_RATIO: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DelayControls {
    pub on: bool,
    pub left_ms: f32,
    pub right_ms: f32,
    pub feedback: f32,
    pub ping_pong: bool,
    pub low_cut_hz: f32,
    pub high_cut_hz: f32,
    pub smear: f32,
    pub spread: f32,
    pub width: f32,
    pub mix: f32,
}

impl DelayControls {
    pub const OFF: Self = Self {
        on: false,
        left_ms: 250.0,
        right_ms: 500.0,
        feedback: 0.4,
        ping_pong: false,
        low_cut_hz: 20.0,
        high_cut_hz: 20000.0,
        smear: 0.0,
        spread: 0.0,
        width: 1.0,
        mix: 0.5,
    };
}

struct Diffuser {
    buffer: Vec<f64>,
    position: usize,
}

impl Diffuser {
    fn process(&mut self, input: f64, gain: f64) -> f64 {
        let delayed = self.buffer[self.position];
        let stored = flush_state(input + gain * delayed);
        self.buffer[self.position] = stored;
        self.position = (self.position + 1) % self.buffer.len();
        delayed - gain * stored
    }

    fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.position = 0;
    }
}

struct Channel {
    line: Line,
    low: f64,
    high: f64,
    diffusers: [Diffuser; 2],
    delay_samples: f64,
}

impl Channel {
    fn reset(&mut self) {
        self.line.reset();
        self.low = 0.0;
        self.high = 0.0;
        self.diffusers.iter_mut().for_each(Diffuser::reset);
    }
}

pub(super) struct Delay {
    channels: [Channel; 2],
    glide: f64,
    cuts: Option<((f32, f32), (f64, f64))>,
    snap: bool,
    sample_rate_hz: f32,
}

fn smoothing(hz: f32, sample_rate_hz: f32) -> f64 {
    let hz = hz.clamp(LOWEST_HZ, HIGHEST_RATIO * sample_rate_hz);
    1.0 - (-std::f64::consts::TAU * f64::from(hz) / f64::from(sample_rate_hz)).exp()
}

fn high_cut(hz: f32, sample_rate_hz: f32) -> f64 {
    let hz = finite_or(hz, HIGH_CUT_BYPASS_HZ);
    if hz >= HIGH_CUT_BYPASS_HZ.min(HIGHEST_RATIO * sample_rate_hz) {
        1.0
    } else {
        smoothing(hz, sample_rate_hz)
    }
}

impl Delay {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let rate = f64::from(sample_rate_hz);
        let len = (f64::from(MAX_DELAY_MS) * 1e-3 * rate).ceil() as usize + 8;
        let lengths = DIFFUSER_MS.map(|ms| ((ms * 1e-3 * rate).round() as usize).max(1));
        let channel = || {
            let diffuser = |length: usize| {
                let mut buffer = Vec::new();
                buffer.try_reserve_exact(length).ok()?;
                buffer.resize(length, 0.0);
                Some(Diffuser {
                    buffer,
                    position: 0,
                })
            };
            Some(Channel {
                line: Line::new(len)?,
                low: 0.0,
                high: 0.0,
                diffusers: [diffuser(lengths[0])?, diffuser(lengths[1])?],
                delay_samples: 0.0,
            })
        };
        let delay = Self {
            channels: [channel()?, channel()?],
            glide: coefficient(DELAY_GLIDE_MS, sample_rate_hz)?,
            cuts: None,
            snap: true,
            sample_rate_hz,
        };
        Some(delay)
    }

    pub(super) fn reset(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset);
        self.snap = true;
    }

    fn cuts(&mut self, controls: &DelayControls) -> (f64, f64) {
        let key = (
            finite_or(controls.low_cut_hz, LOWEST_HZ),
            finite_or(controls.high_cut_hz, HIGH_CUT_BYPASS_HZ),
        );
        match self.cuts {
            Some((applied, cuts)) if applied == key => cuts,
            _ => {
                let cuts = (
                    smoothing(key.0, self.sample_rate_hz),
                    high_cut(key.1, self.sample_rate_hz),
                );
                self.cuts = Some((key, cuts));
                cuts
            }
        }
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &DelayControls) -> [f32; 2] {
        let (low_cut, high_cut) = self.cuts(controls);
        let feedback =
            DELAY_FEEDBACK_SCALE * f64::from(finite_or(controls.feedback, 0.0).clamp(0.0, 1.0));
        let smear = f64::from(finite_or(controls.smear, 0.0).clamp(0.0, 1.0));
        let glide = self.glide;
        let snap = std::mem::take(&mut self.snap);
        let rate = self.sample_rate_hz;
        let mut returned = [0.0f64; 2];
        for ((channel, ms), output) in self
            .channels
            .iter_mut()
            .zip([controls.left_ms, controls.right_ms])
            .zip(&mut returned)
        {
            let target = target_samples(ms, rate);
            let distance = target - channel.delay_samples;
            let step = if snap {
                distance
            } else {
                ((1.0 - glide) * distance).clamp(-1.0, 1.0)
            };
            channel.delay_samples = flush_state(channel.delay_samples + step);
            let tap = f64::from(channel.line.read(channel.delay_samples) as f32);
            channel.low = flush_state(channel.low + low_cut * (tap - channel.low));
            channel.high =
                flush_state(channel.high + high_cut * (tap - channel.low - channel.high));
            let mut diffused = channel.high;
            for diffuser in &mut channel.diffusers {
                diffused = diffuser.process(diffused, DIFFUSER_GAIN);
            }
            *output = channel.high + smear * (diffused - channel.high);
        }
        let x = frame.map(f64::from);
        let writes = if controls.ping_pong {
            let [left, right] = ping_pong_inputs(x, controls.spread);
            [
                left + feedback * returned[1],
                right + feedback * returned[0],
            ]
        } else {
            [x[0] + feedback * returned[0], x[1] + feedback * returned[1]]
        };
        for (channel, sample) in self.channels.iter_mut().zip(writes) {
            channel
                .line
                .write(sample.clamp(-WRITE_LIMIT, WRITE_LIMIT) as f32);
        }
        let wet = widen(returned, controls.width);
        let mix = f64::from(finite_or(controls.mix, 0.0).clamp(0.0, 1.0));
        let wet_gain = mix.powf(DELAY_WET_POWER);
        [0, 1].map(|c| ((1.0 - mix) * x[c] + wet_gain * wet[c]) as f32)
    }
}

pub(super) fn ping_pong_inputs([left, right]: [f64; 2], spread: f32) -> [f64; 2] {
    let spread = f64::from(finite_or(spread, 0.0).clamp(0.0, 1.0));
    [
        PING_PONG_INPUT * ((1.0 + spread) * left + spread * right),
        PING_PONG_INPUT * (1.0 - spread) * right,
    ]
}

fn target_samples(ms: f32, sample_rate_hz: f32) -> f64 {
    let ms = finite_or(ms, 1.0).clamp(1.0, MAX_DELAY_MS);
    f64::from(ms) * 1e-3 * f64::from(sample_rate_hz)
}

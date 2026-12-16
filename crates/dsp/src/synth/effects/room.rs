use super::{ReverbControls, finite_or, widen};
use crate::delay::Line;
use crate::subnormal::flush_subnormal;

pub const REVERB_REFERENCE_RATE_HZ: f32 = 44_100.0;
pub const REVERB_COMBS: (u32, u32, usize) = (700, 150, 8);
pub const REVERB_ALLPASSES: (u32, u32, usize) = (250, 175, 4);
pub const REVERB_COMB_STRETCH: f32 = 1.0 / 14.0;
pub const REVERB_ALLPASS_STRETCH: f32 = 0.2;
pub const REVERB_ALLPASS_GAIN: f32 = 0.5;
pub const REVERB_INPUT_GAIN: f32 = 0.0075;
pub const REVERB_INPUT_LIMIT: f32 = 1e30;
pub const REVERB_FEEDBACK: (f32, f32, f32) = (1.164_666_8, 0.194_444_45, 1.0 / 6.0);
pub const REVERB_DAMPING_SCALE: f32 = 0.416;
pub const REVERB_MAX_PREDELAY_MS: f32 = 200.0;
pub const REVERB_DRY_CURVE: (f64, f64, f64) = (1.613_419, -0.172_55, -0.441_3);
pub const REVERB_DRY_UNITY_MIX: f64 = 0.026_466;

pub fn first_prime_from(start: u32) -> u32 {
    (start.max(2)..)
        .find(|&n| (2..n).take_while(|d| d * d <= n).all(|d| n % d != 0))
        .unwrap_or(start)
}

pub fn reverb_lengths(
    (start, step, count): (u32, u32, usize),
    stretch: f32,
    right: bool,
    sample_rate_hz: f32,
) -> Vec<usize> {
    let scale = sample_rate_hz / REVERB_REFERENCE_RATE_HZ;
    (0..count)
        .map(|k| {
            let base = first_prime_from(start + step * k as u32) as f32;
            let lengthen = (k % 2 == 1) != right;
            let extra = if lengthen { base * stretch } else { 0.0 };
            (((base + extra) * scale) as usize).max(1)
        })
        .collect()
}

pub fn reverb_feedback(size: f32) -> f32 {
    let (top, scale, offset) = REVERB_FEEDBACK;
    top - scale / (finite_or(size, 0.5).clamp(0.0, 1.0) + offset)
}

pub fn reverb_damping(damping: f32) -> f32 {
    REVERB_DAMPING_SCALE * finite_or(damping, 0.0).clamp(0.0, 1.0)
}

pub fn reverb_dry_gain(mix: f32) -> f64 {
    let mix = f64::from(finite_or(mix, 0.0).clamp(0.0, 1.0));
    if mix <= REVERB_DRY_UNITY_MIX {
        return 1.0;
    }
    let (a, b, c) = REVERB_DRY_CURVE;
    let rest = 1.0 - mix;
    (rest * (a + rest * (b + rest * c))).min(1.0)
}

pub fn reverb_predelay_samples(predelay_ms: f32, sample_rate_hz: f32) -> usize {
    let ms = finite_or(predelay_ms, 0.0).clamp(0.0, REVERB_MAX_PREDELAY_MS);
    (ms * sample_rate_hz / 1000.0) as usize
}

fn zeros(length: usize) -> Option<Vec<f32>> {
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(length).ok()?;
    buffer.resize(length, 0.0);
    Some(buffer)
}

struct Comb {
    line: Line,
    filtered: f32,
}

struct Channel {
    combs: Vec<Comb>,
    allpasses: Vec<Line>,
}

impl Channel {
    fn new(right: bool, sample_rate_hz: f32) -> Option<Self> {
        Some(Self {
            combs: reverb_lengths(REVERB_COMBS, REVERB_COMB_STRETCH, right, sample_rate_hz)
                .into_iter()
                .map(|length| {
                    Some(Comb {
                        line: Line::new(length)?,
                        filtered: 0.0,
                    })
                })
                .collect::<Option<_>>()?,
            allpasses: reverb_lengths(
                REVERB_ALLPASSES,
                REVERB_ALLPASS_STRETCH,
                right,
                sample_rate_hz,
            )
            .into_iter()
            .map(Line::new)
            .collect::<Option<_>>()?,
        })
    }

    fn process(&mut self, input: f32, feedback: f32, damping: f32) -> f32 {
        let keep = 1.0 - damping;
        let mut sum = 0.0f32;
        for comb in &mut self.combs {
            let output = comb.line.oldest();
            comb.filtered = flush_subnormal(output * keep + comb.filtered * damping);
            comb.line.write(input + comb.filtered * feedback);
            sum += output;
        }
        self.allpasses.iter_mut().fold(sum, |x, line| {
            let stored = line.oldest();
            line.write(x + stored * REVERB_ALLPASS_GAIN);
            stored - x
        })
    }

    fn reset(&mut self) {
        for comb in &mut self.combs {
            comb.line.reset();
            comb.filtered = 0.0;
        }
        self.allpasses.iter_mut().for_each(Line::reset);
    }
}

pub(super) struct Room {
    channels: [Channel; 2],
    predelay: Vec<f32>,
    write: usize,
    sample_rate_hz: f32,
}

impl Room {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let capacity = reverb_predelay_samples(REVERB_MAX_PREDELAY_MS, sample_rate_hz) + 1;
        Some(Self {
            channels: [
                Channel::new(false, sample_rate_hz)?,
                Channel::new(true, sample_rate_hz)?,
            ],
            predelay: zeros(capacity)?,
            write: 0,
            sample_rate_hz,
        })
    }

    pub(super) fn reset(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset);
        self.predelay.fill(0.0);
        self.write = 0;
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &ReverbControls) -> [f32; 2] {
        let capacity = self.predelay.len();
        let frame = frame.map(|v| finite_or(v, 0.0));
        let [left, right] = frame.map(|v| v.clamp(-REVERB_INPUT_LIMIT, REVERB_INPUT_LIMIT));
        self.predelay[self.write] =
            flush_subnormal(left * REVERB_INPUT_GAIN + right * REVERB_INPUT_GAIN);
        let delay = reverb_predelay_samples(controls.predelay_ms, self.sample_rate_hz);
        let input = self.predelay[(self.write + capacity - delay) % capacity];
        self.write = (self.write + 1) % capacity;
        let feedback = reverb_feedback(controls.size);
        let damping = reverb_damping(controls.damping);
        let wet = self
            .channels
            .each_mut()
            .map(|channel| f64::from(channel.process(input, feedback, damping)));
        let wide = widen(wet, controls.width);
        let dry = reverb_dry_gain(controls.mix);
        [0, 1].map(|c| (dry * f64::from(frame[c]) + (1.0 - dry) * wide[c]) as f32)
    }
}

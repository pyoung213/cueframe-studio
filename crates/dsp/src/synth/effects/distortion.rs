use super::finite_or;
use crate::delay::{FractionalDelay, Interpolation};
use crate::oversample::Oversampler;

pub const DISTORTION_OVERSAMPLING: usize = 4;
pub const OVERDRIVE_GAIN: [f64; 5] = [0.40, 1.25, 5.4, 9.83, 17.9];
pub const OVERDRIVE_LEVEL: [f64; 5] = [0.705, 0.495, 0.366, 0.3437, 0.323];
pub const FOLD_GAIN: (f64, f64) = (1.0, 3.6945);
pub const CLIP_CEILING: [f64; 5] = [1.0, 0.95, 0.383, 0.3517, 0.323];
pub const DECIMATE_HZ: (f64, f64) = (87400.0, 4012.0);
pub const BITCRUSH_STEP_LOG2: [f64; 3] = [-15.0, -3.0, -1.0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DistortionKind {
    Overdrive,
    FoldBack,
    Clip,
    Decimate,
    BitCrush,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DistortionControls {
    pub on: bool,
    pub kind: DistortionKind,
    pub amount: f32,
    pub mix: f32,
}

impl DistortionControls {
    pub const OFF: Self = Self {
        on: false,
        kind: DistortionKind::Overdrive,
        amount: 0.25,
        mix: 1.0,
    };
}

fn lerp_knots(table: &[f64], position: f64) -> f64 {
    let last = (table.len() - 1) as f64;
    let scaled = position.clamp(0.0, 1.0) * last;
    let index = (scaled.floor() as usize).min(table.len() - 2);
    let fraction = scaled - index as f64;
    table[index] + fraction * (table[index + 1] - table[index])
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Overdrive { gain: f64, level: f64 },
    FoldBack { gain: f64 },
    Clip { ceiling: f64 },
    Decimate { increment: f64 },
    BitCrush { step: f64, bias: f64 },
}

impl Shape {
    fn new(kind: DistortionKind, amount: f32, sample_rate_hz: f32) -> Self {
        let a = f64::from(finite_or(amount, 0.0).clamp(0.0, 1.0));
        match kind {
            DistortionKind::Overdrive => Self::Overdrive {
                gain: super::log_knots(&OVERDRIVE_GAIN, a),
                level: super::log_knots(&OVERDRIVE_LEVEL, a),
            },
            DistortionKind::FoldBack => {
                let (soft, hard) = FOLD_GAIN;
                Self::FoldBack {
                    gain: soft * (hard / soft).powf(a),
                }
            }
            DistortionKind::Clip => Self::Clip {
                ceiling: super::log_knots(&CLIP_CEILING, a),
            },
            DistortionKind::Decimate => {
                let (top, span) = DECIMATE_HZ;
                let high_rate = f64::from(sample_rate_hz) * DISTORTION_OVERSAMPLING as f64;
                Self::Decimate {
                    increment: (top * span.powf(-a) / high_rate).min(1.0),
                }
            }
            DistortionKind::BitCrush => Self::BitCrush {
                step: lerp_knots(&BITCRUSH_STEP_LOG2, a).exp2(),
                bias: 0.5 * (1.0 - (2.0 * a - 1.0).max(0.0)),
            },
        }
    }
}

struct Channel {
    oversampler: Oversampler,
    dry: FractionalDelay,
    phase: f64,
    held: f64,
}

impl Channel {
    fn reset_wet(&mut self) {
        self.oversampler.reset();
        self.phase = 1.0;
        self.held = 0.0;
    }

    fn shape(&mut self, x: f64, shape: Shape) -> f64 {
        match shape {
            Shape::Overdrive { gain, level } => level * (gain * x).tanh(),
            Shape::FoldBack { gain } => (gain * x).sin(),
            Shape::Clip { ceiling } => x.clamp(-ceiling, ceiling),
            Shape::Decimate { increment } => {
                if self.phase >= 1.0 {
                    self.phase -= 1.0;
                    self.held = x;
                }
                self.phase += increment;
                self.held
            }
            Shape::BitCrush { step, bias } => step * (x / step + bias).floor(),
        }
    }

    fn wet(&mut self, input: f32, shape: Shape) -> f32 {
        let mut high = [0.0f32; DISTORTION_OVERSAMPLING];
        self.oversampler.upsample(input, &mut high);
        for sample in &mut high {
            *sample = self.shape(f64::from(*sample), shape) as f32;
        }
        self.oversampler.downsample(&high)
    }
}

pub(super) struct Distortion {
    channels: [Channel; 2],
    shape: Shape,
    applied: Option<(DistortionKind, f32)>,
    sample_rate_hz: f32,
}

impl Distortion {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let channel = || {
            let oversampler = Oversampler::new(DISTORTION_OVERSAMPLING)?;
            let latency = oversampler.latency();
            let mut dry = FractionalDelay::new(latency, Interpolation::Lagrange)?;
            dry.set_delay(latency as f32).then_some(())?;
            Some(Channel {
                oversampler,
                dry,
                phase: 1.0,
                held: 0.0,
            })
        };
        Some(Self {
            channels: [channel()?, channel()?],
            shape: Shape::new(DistortionKind::Overdrive, 0.0, sample_rate_hz),
            applied: None,
            sample_rate_hz,
        })
    }

    pub(super) fn latency(&self) -> usize {
        self.channels[0].oversampler.latency()
    }

    pub(super) fn reset_wet(&mut self) {
        self.channels.iter_mut().for_each(Channel::reset_wet);
    }

    pub(super) fn reset(&mut self) {
        for channel in &mut self.channels {
            channel.reset_wet();
            channel.dry.reset();
        }
    }

    pub(super) fn process(
        &mut self,
        frame: [f32; 2],
        controls: &DistortionControls,
        level: f32,
    ) -> [f32; 2] {
        let key = (
            controls.kind,
            finite_or(controls.amount, 0.0).clamp(0.0, 1.0),
        );
        if self.applied != Some(key) {
            self.applied = Some(key);
            self.shape = Shape::new(controls.kind, controls.amount, self.sample_rate_hz);
        }
        let mix = f64::from(level) * f64::from(finite_or(controls.mix, 0.0).clamp(0.0, 1.0));
        let shape = self.shape;
        [0, 1].map(|c| {
            let channel = &mut self.channels[c];
            let dry = channel.dry.process(frame[c]);
            if level == 0.0 {
                return dry;
            }
            let wet = f64::from(channel.wet(frame[c], shape));
            let dry = f64::from(dry);
            (dry + mix * (wet - dry)) as f32
        })
    }
}

pub const ATTACK_OVERSHOOT: f64 = 0.3;
pub const DECAY_OVERSHOOT: f64 = 1e-3;
pub const MAX_STAGE_MS: f32 = 60_000.0;
pub const DEFAULT_CURVE_CONSTANT: f32 = 2.0;
pub const MIN_CURVE_CONSTANT: f32 = 0.001;
pub const MAX_CURVE_CONSTANT: f32 = 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeCurve {
    Linear,
    Exponential,
    Normalised,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retrigger {
    FromZero,
    FromCurrent,
    Legato,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdsrTimes {
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
}

#[derive(Clone, Copy)]
struct Segment {
    samples: f64,
    rate: f64,
    coefficient: f64,
}

impl Segment {
    const INSTANT: Self = Self {
        samples: 0.0,
        rate: f64::INFINITY,
        coefficient: 0.0,
    };

    fn new(time_ms: f32, overshoot: f64, sample_rate_hz: f32) -> Self {
        let valid = time_ms.is_finite() && sample_rate_hz.is_finite() && sample_rate_hz > 0.0;
        let samples = if valid {
            f64::from(time_ms.clamp(0.0, MAX_STAGE_MS)) * f64::from(sample_rate_hz) / 1000.0
        } else {
            0.0
        };
        if samples < 1.0 {
            return Self::INSTANT;
        }
        Self {
            samples,
            rate: 1.0 / samples,
            coefficient: (overshoot / (1.0 + overshoot)).powf(1.0 / samples),
        }
    }

    fn linear(self, from: f64, to: f64) -> f64 {
        let direction = (to - from).signum();
        Self::land(from + direction * self.rate, from, to)
    }

    fn exponential(self, from: f64, to: f64, overshoot: f64) -> f64 {
        let aim = to + (to - from).signum() * overshoot;
        Self::land(aim + (from - aim) * self.coefficient, from, to)
    }

    fn land(next: f64, from: f64, to: f64) -> f64 {
        if from == to || (to - next) * (to - from) <= 0.0 {
            to
        } else {
            next
        }
    }
}

#[derive(Clone, Copy)]
struct Run {
    from: f64,
    to: f64,
    samples: f64,
    constant: f64,
    ratio: f64,
    floor: f64,
    scale: f64,
    weight: f64,
    elapsed: f64,
}

impl Run {
    fn begin(from: f64, to: f64, samples: f64, constant: f64) -> Self {
        let ratio = if samples > 0.0 {
            (-constant / samples).exp()
        } else {
            0.0
        };
        let floor = (-constant).exp();
        Self {
            from,
            to,
            samples,
            constant,
            ratio,
            floor,
            scale: 1.0 / (1.0 - floor),
            weight: 1.0,
            elapsed: 0.0,
        }
    }

    fn retarget(self, level: f64, to: f64, samples: f64, constant: f64) -> Self {
        let mut run = Self::begin(level, to, samples, constant);
        if samples <= 0.0 || self.elapsed >= self.samples {
            return run;
        }
        let progress = self.elapsed / self.samples;
        run.elapsed = progress * samples;
        run.weight = (-constant * progress).exp();
        run.from = to + (level - to) / ((run.weight - run.floor) * run.scale);
        run
    }

    fn follows(&self, to: f64, samples: f64, constant: f64) -> bool {
        self.to == to && self.samples == samples && self.constant == constant
    }

    fn step(&mut self) -> f64 {
        self.elapsed += 1.0;
        if self.elapsed >= self.samples {
            return self.to;
        }
        self.weight *= self.ratio;
        self.to + (self.from - self.to) * ((self.weight - self.floor) * self.scale)
    }
}

pub struct Envelope {
    curve: EnvelopeCurve,
    constant: f64,
    squared: bool,
    run: Option<Run>,
    retrigger: Retrigger,
    attack: Segment,
    decay: Segment,
    release: Segment,
    sustain: f64,
    stage: Stage,
    level: f64,
}

impl Envelope {
    pub fn new(curve: EnvelopeCurve, retrigger: Retrigger) -> Self {
        Self {
            curve,
            constant: f64::from(DEFAULT_CURVE_CONSTANT),
            squared: false,
            run: None,
            retrigger,
            attack: Segment::INSTANT,
            decay: Segment::INSTANT,
            release: Segment::INSTANT,
            sustain: 1.0,
            stage: Stage::Idle,
            level: 0.0,
        }
    }

    pub fn set_curve(&mut self, curve: EnvelopeCurve) {
        self.curve = curve;
        self.run = None;
    }

    pub fn set_curve_constant(&mut self, constant: f32) {
        self.constant = if constant.is_finite() {
            f64::from(constant.clamp(MIN_CURVE_CONSTANT, MAX_CURVE_CONSTANT))
        } else {
            f64::from(DEFAULT_CURVE_CONSTANT)
        };
    }

    pub fn set_squared(&mut self, squared: bool) {
        self.squared = squared;
    }

    pub fn set_retrigger(&mut self, retrigger: Retrigger) {
        self.retrigger = retrigger;
    }

    pub fn set_times(&mut self, times: AdsrTimes, sample_rate_hz: f32) {
        self.attack = Segment::new(times.attack_ms, ATTACK_OVERSHOOT, sample_rate_hz);
        self.decay = Segment::new(times.decay_ms, DECAY_OVERSHOOT, sample_rate_hz);
        self.release = Segment::new(times.release_ms, DECAY_OVERSHOOT, sample_rate_hz);
        self.sustain = if times.sustain.is_finite() {
            f64::from(times.sustain.clamp(0.0, 1.0))
        } else {
            0.0
        };
    }

    pub fn note_on(&mut self) {
        match (self.retrigger, self.stage) {
            (Retrigger::Legato, Stage::Attack | Stage::Decay) => return,
            (Retrigger::FromZero, _) => self.level = 0.0,
            _ => {}
        }
        self.stage = Stage::Attack;
        self.run = None;
    }

    pub fn note_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
            self.run = None;
        }
    }

    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
        self.run = None;
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn is_active(&self) -> bool {
        self.stage != Stage::Idle
    }

    pub fn level(&self) -> f32 {
        self.level as f32
    }

    pub fn process(&mut self) -> f32 {
        let (segment, target, overshoot) = match self.stage {
            Stage::Idle => return self.output(),
            Stage::Attack => (self.attack, 1.0, ATTACK_OVERSHOOT),
            Stage::Decay => (self.decay, self.sustain, DECAY_OVERSHOOT),
            Stage::Release => (self.release, 0.0, DECAY_OVERSHOOT),
        };
        self.level = match self.curve {
            EnvelopeCurve::Linear => segment.linear(self.level, target),
            EnvelopeCurve::Exponential => segment.exponential(self.level, target, overshoot),
            EnvelopeCurve::Normalised => self.normalised(segment, target),
        };
        let next = match self.stage {
            Stage::Attack if self.level >= 1.0 => Stage::Decay,
            Stage::Decay | Stage::Release if self.level <= 0.0 => Stage::Idle,
            stage => stage,
        };
        if next != self.stage {
            self.stage = next;
            self.run = None;
        }
        self.output()
    }

    fn normalised(&mut self, segment: Segment, target: f64) -> f64 {
        let (level, samples, constant) = (self.level, segment.samples, self.constant);
        let run = match self.run {
            Some(run) if run.follows(target, samples, constant) => run,
            Some(run) => run.retarget(level, target, samples, constant),
            None => Run::begin(level, target, samples, constant),
        };
        self.run.insert(run).step()
    }

    fn output(&self) -> f32 {
        if self.squared {
            (self.level * self.level) as f32
        } else {
            self.level as f32
        }
    }
}

#[cfg(test)]
#[path = "envelope_tests.rs"]
mod tests;

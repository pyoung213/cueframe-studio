mod clap;
mod hat;
mod membrane;
mod snare;

pub use clap::Clap;
pub use hat::{Hat, METAL_RATIOS_HZ};
pub use membrane::Membrane;
pub use snare::Snare;

use crate::modulation::{AdsrTimes, Envelope, EnvelopeCurve, Retrigger};

pub const CHOKE_MS: f32 = 5.0;
pub const MIN_RATE_HZ: f32 = 8000.0;
pub const MAX_RATE_HZ: f32 = 768_000.0;
pub const MAX_DECAY_MS: f32 = 4000.0;
pub const MAX_TUNE_SEMITONES: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drum {
    Kick,
    Snare,
    Clap,
    ClosedHat,
    OpenHat,
    LowTom,
    MidTom,
    HighTom,
}

impl Drum {
    pub const ALL: [Self; 8] = [
        Self::Kick,
        Self::Snare,
        Self::Clap,
        Self::ClosedHat,
        Self::OpenHat,
        Self::LowTom,
        Self::MidTom,
        Self::HighTom,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn note(self) -> u8 {
        match self {
            Self::Kick => 36,
            Self::Snare => 38,
            Self::Clap => 39,
            Self::ClosedHat => 42,
            Self::OpenHat => 46,
            Self::LowTom => 41,
            Self::MidTom => 45,
            Self::HighTom => 48,
        }
    }

    pub fn from_note(note: u8) -> Option<Self> {
        match note {
            35 | 36 => Some(Self::Kick),
            38 | 40 => Some(Self::Snare),
            39 => Some(Self::Clap),
            42 | 44 => Some(Self::ClosedHat),
            46 => Some(Self::OpenHat),
            41 | 43 => Some(Self::LowTom),
            45 | 47 => Some(Self::MidTom),
            48 | 50 => Some(Self::HighTom),
            _ => None,
        }
    }

    pub fn default_settings(self) -> Settings {
        let (decay_ms, tone) = match self {
            Self::Kick => (450.0, 0.3),
            Self::Snare => (220.0, 0.6),
            Self::Clap => (300.0, 0.4),
            Self::ClosedHat => (60.0, 0.5),
            Self::OpenHat => (450.0, 0.5),
            Self::LowTom | Self::MidTom | Self::HighTom => (380.0, 0.2),
        };
        Settings {
            level: 1.0,
            tune_semitones: 0.0,
            decay_ms,
            tone,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub level: f32,
    pub tune_semitones: f32,
    pub decay_ms: f32,
    pub tone: f32,
}

impl Settings {
    fn tune_ratio(self) -> f64 {
        let semitones = finite_clamp(self.tune_semitones, -MAX_TUNE_SEMITONES, MAX_TUNE_SEMITONES);
        2.0_f64.powf(f64::from(semitones) / 12.0)
    }

    fn decay_ms(self) -> f32 {
        finite_clamp(self.decay_ms, 1.0, MAX_DECAY_MS)
    }

    fn tone(self) -> f32 {
        finite_clamp(self.tone, 0.0, 1.0)
    }

    fn level(self) -> f64 {
        f64::from(finite_clamp(self.level, 0.0, 4.0))
    }
}

fn finite_clamp(value: f32, low: f32, high: f32) -> f32 {
    if value.is_nan() {
        low.max(0.0).min(high)
    } else {
        value.clamp(low, high)
    }
}

fn velocity_gain(velocity: f32) -> f64 {
    f64::from(finite_clamp(velocity, 0.0, 1.0))
}

fn one_shot() -> Envelope {
    Envelope::new(EnvelopeCurve::Exponential, Retrigger::FromZero)
}

fn set_decay(envelope: &mut Envelope, decay_ms: f32, sample_rate_hz: f32) {
    envelope.set_times(
        AdsrTimes {
            attack_ms: 0.0,
            decay_ms,
            sustain: 0.0,
            release_ms: CHOKE_MS,
        },
        sample_rate_hz,
    );
}

fn gate(sample_rate_hz: f32) -> Envelope {
    let mut gate = one_shot();
    gate.set_times(
        AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 0.0,
            sustain: 1.0,
            release_ms: CHOKE_MS,
        },
        sample_rate_hz,
    );
    gate
}

fn voice_seed(seed: u32, drum: Drum) -> u32 {
    seed ^ (drum.index() as u32 + 1).wrapping_mul(0x9E37_79B9)
}

pub struct Kit {
    kick: Membrane,
    snare: Snare,
    clap: Clap,
    closed_hat: Hat,
    open_hat: Hat,
    toms: [Membrane; 3],
    levels: [f64; 8],
}

impl Kit {
    pub fn new(sample_rate_hz: f32, seed: u32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        let seed_for = |drum| voice_seed(seed, drum);
        let mut kit = Self {
            kick: Membrane::kick(sample_rate_hz, seed_for(Drum::Kick)),
            snare: Snare::new(sample_rate_hz, seed_for(Drum::Snare))?,
            clap: Clap::new(sample_rate_hz, seed_for(Drum::Clap))?,
            closed_hat: Hat::new(sample_rate_hz)?,
            open_hat: Hat::new(sample_rate_hz)?,
            toms: [
                Membrane::tom(80.0, sample_rate_hz, seed_for(Drum::LowTom)),
                Membrane::tom(120.0, sample_rate_hz, seed_for(Drum::MidTom)),
                Membrane::tom(180.0, sample_rate_hz, seed_for(Drum::HighTom)),
            ],
            levels: [1.0; 8],
        };
        for drum in Drum::ALL {
            kit.set(drum, drum.default_settings());
        }
        Some(kit)
    }

    pub fn set(&mut self, drum: Drum, settings: Settings) {
        self.levels[drum.index()] = settings.level();
        match drum {
            Drum::Kick => self.kick.set(settings),
            Drum::Snare => self.snare.set(settings),
            Drum::Clap => self.clap.set(settings),
            Drum::ClosedHat => self.closed_hat.set(settings),
            Drum::OpenHat => self.open_hat.set(settings),
            Drum::LowTom => self.toms[0].set(settings),
            Drum::MidTom => self.toms[1].set(settings),
            Drum::HighTom => self.toms[2].set(settings),
        }
    }

    pub fn trigger(&mut self, drum: Drum, velocity: f32) {
        match drum {
            Drum::Kick => self.kick.trigger(velocity),
            Drum::Snare => self.snare.trigger(velocity),
            Drum::Clap => self.clap.trigger(velocity),
            Drum::ClosedHat => {
                self.open_hat.choke();
                self.closed_hat.trigger(velocity);
            }
            Drum::OpenHat => self.open_hat.trigger(velocity),
            Drum::LowTom => self.toms[0].trigger(velocity),
            Drum::MidTom => self.toms[1].trigger(velocity),
            Drum::HighTom => self.toms[2].trigger(velocity),
        }
    }

    pub fn choke(&mut self, drum: Drum) {
        match drum {
            Drum::Kick => self.kick.choke(),
            Drum::Snare => self.snare.choke(),
            Drum::Clap => self.clap.choke(),
            Drum::ClosedHat => self.closed_hat.choke(),
            Drum::OpenHat => self.open_hat.choke(),
            Drum::LowTom => self.toms[0].choke(),
            Drum::MidTom => self.toms[1].choke(),
            Drum::HighTom => self.toms[2].choke(),
        }
    }

    pub fn reset(&mut self) {
        self.kick.reset();
        self.snare.reset();
        self.clap.reset();
        self.closed_hat.reset();
        self.open_hat.reset();
        for tom in &mut self.toms {
            tom.reset();
        }
    }

    pub fn is_active(&self) -> bool {
        self.kick.is_active()
            || self.snare.is_active()
            || self.clap.is_active()
            || self.closed_hat.is_active()
            || self.open_hat.is_active()
            || self.toms.iter().any(Membrane::is_active)
    }

    pub fn process_voices(&mut self) -> [f32; 8] {
        let [low, mid, high] = &mut self.toms;
        [
            self.kick.process(),
            self.snare.process(),
            self.clap.process(),
            self.closed_hat.process(),
            self.open_hat.process(),
            low.process(),
            mid.process(),
            high.process(),
        ]
    }

    pub fn process(&mut self) -> f32 {
        let voices = self.process_voices();
        let levels = self.levels;
        voices
            .iter()
            .zip(levels)
            .fold(0.0, |sum, (&voice, level)| sum + f64::from(voice) * level) as f32
    }
}

#[cfg(test)]
#[path = "drums_tests.rs"]
mod tests;

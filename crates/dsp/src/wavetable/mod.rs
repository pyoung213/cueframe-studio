mod draw;
mod exchange;
mod wav;

pub use draw::{
    FACTORY_TABLES, FRAME_SIZE, FactoryTable, HARMONICS, Harmonic, MAX_FRAMES,
    cycle_from_harmonics, cycle_from_points, normalise, table_from_harmonics, table_from_points,
};
pub use exchange::{TableReceiver, TableSender, table_exchange};
pub use wav::{WavError, cycles_from_samples, read_cycles, read_samples, read_table, resize_cycle};

use crate::filter::{Design, Response, StateVariable};
use crate::modulation::{
    AdsrTimes, Envelope, EnvelopeCurve, Lfo, LfoShape, ModMatrix, Rate, Retrigger, Route,
};
use crate::oscillator::{Wavetable, WavetableOscillator};
use crate::voice::{Note, Steal, VoiceAllocator, VoiceState};

pub const OSCILLATORS: usize = 2;
pub const ROUTES: usize = 8;
pub const MAX_TRANSPOSE_SEMITONES: f32 = 48.0;
pub const MAX_DETUNE_CENTS: f32 = 100.0;
pub const MIN_CUTOFF_HZ: f32 = 20.0;
pub const MAX_CUTOFF_HZ: f32 = 20_000.0;
pub const MAX_CUTOFF_RATIO: f64 = 0.45;
pub const MIN_Q: f64 = 0.5;
pub const Q_SPAN: f64 = 40.0;
pub const MOD_PITCH_SEMITONES: f64 = 24.0;
pub const MOD_CUTOFF_OCTAVES: f64 = 8.0;
pub const MIN_LFO_HZ: f32 = 0.01;
pub const MAX_LFO_HZ: f32 = 50.0;
pub const MAX_STAGE_MS: f32 = 20_000.0;
pub const MAX_BEND_SEMITONES: f32 = 48.0;
pub const ROUTE_SMOOTHING_MS: f32 = 5.0;
pub const MIN_RATE_HZ: f32 = 8000.0;
pub const MAX_RATE_HZ: f32 = 768_000.0;
const TEMPO_BPM: f64 = 120.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Envelope,
    Lfo1,
    Lfo2,
    Velocity,
    Key,
    ModWheel,
}

pub const SOURCES: [Source; 6] = [
    Source::Envelope,
    Source::Lfo1,
    Source::Lfo2,
    Source::Velocity,
    Source::Key,
    Source::ModWheel,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    Position1,
    Position2,
    Pitch,
    Cutoff,
    Resonance,
    Level1,
    Level2,
}

pub const DESTINATIONS: [Destination; 7] = [
    Destination::Position1,
    Destination::Position2,
    Destination::Pitch,
    Destination::Cutoff,
    Destination::Resonance,
    Destination::Level1,
    Destination::Level2,
];

type Matrix = ModMatrix<{ SOURCES.len() }, { DESTINATIONS.len() }, ROUTES>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    LowPass,
    BandPass,
    HighPass,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OscillatorSettings {
    pub level: f32,
    pub position: f32,
    pub transpose_semitones: f32,
    pub detune_cents: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterSettings {
    pub mode: FilterMode,
    pub cutoff_hz: f32,
    pub resonance: f32,
    pub key_tracking: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LfoSettings {
    pub shape: LfoShape,
    pub rate_hz: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModRoute {
    pub source: Source,
    pub destination: Destination,
    pub amount: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Patch {
    pub oscillators: [OscillatorSettings; OSCILLATORS],
    pub filter: FilterSettings,
    pub amp: AdsrTimes,
    pub envelope: AdsrTimes,
    pub lfos: [LfoSettings; 2],
    pub routes: [Option<ModRoute>; ROUTES],
    pub velocity_sensitivity: f32,
}

impl Default for Patch {
    fn default() -> Self {
        let oscillator = OscillatorSettings {
            level: 1.0,
            position: 0.0,
            transpose_semitones: 0.0,
            detune_cents: 0.0,
        };
        let times = AdsrTimes {
            attack_ms: 0.0,
            decay_ms: 0.0,
            sustain: 1.0,
            release_ms: 0.0,
        };
        let lfo = LfoSettings {
            shape: LfoShape::Sine,
            rate_hz: 1.0,
        };
        Self {
            oscillators: [
                oscillator,
                OscillatorSettings {
                    level: 0.0,
                    ..oscillator
                },
            ],
            filter: FilterSettings {
                mode: FilterMode::LowPass,
                cutoff_hz: MAX_CUTOFF_HZ,
                resonance: 0.0,
                key_tracking: 0.0,
            },
            amp: times,
            envelope: times,
            lfos: [lfo; 2],
            routes: [None; ROUTES],
            velocity_sensitivity: 0.0,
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

fn clamp_times(times: AdsrTimes) -> AdsrTimes {
    AdsrTimes {
        attack_ms: finite_clamp(times.attack_ms, 0.0, MAX_STAGE_MS),
        decay_ms: finite_clamp(times.decay_ms, 0.0, MAX_STAGE_MS),
        sustain: finite_clamp(times.sustain, 0.0, 1.0),
        release_ms: finite_clamp(times.release_ms, 0.0, MAX_STAGE_MS),
    }
}

#[derive(Clone, Copy)]
struct Prepared {
    ratios: [f64; OSCILLATORS],
    levels: [f32; OSCILLATORS],
    positions: [f32; OSCILLATORS],
    response: Response,
    cutoff_hz: f64,
    resonance: f64,
    key_tracking: f64,
    amp: AdsrTimes,
    envelope: AdsrTimes,
    lfos: [(LfoShape, f32); 2],
    routes: [Option<Route>; ROUTES],
    velocity_sensitivity: f64,
}

impl Prepared {
    fn new(patch: &Patch) -> Self {
        let oscillator = |i: usize| patch.oscillators[i];
        Self {
            ratios: std::array::from_fn(|i| {
                let semitones = finite_clamp(
                    oscillator(i).transpose_semitones,
                    -MAX_TRANSPOSE_SEMITONES,
                    MAX_TRANSPOSE_SEMITONES,
                );
                let cents = finite_clamp(
                    oscillator(i).detune_cents,
                    -MAX_DETUNE_CENTS,
                    MAX_DETUNE_CENTS,
                );
                2.0_f64.powf((f64::from(semitones) + f64::from(cents) / 100.0) / 12.0)
            }),
            levels: std::array::from_fn(|i| finite_clamp(oscillator(i).level, 0.0, 1.0)),
            positions: std::array::from_fn(|i| finite_clamp(oscillator(i).position, 0.0, 1.0)),
            response: match patch.filter.mode {
                FilterMode::LowPass => Response::LowPass,
                FilterMode::BandPass => Response::BandPass,
                FilterMode::HighPass => Response::HighPass,
            },
            cutoff_hz: f64::from(finite_clamp(
                patch.filter.cutoff_hz,
                MIN_CUTOFF_HZ,
                MAX_CUTOFF_HZ,
            )),
            resonance: f64::from(finite_clamp(patch.filter.resonance, 0.0, 1.0)),
            key_tracking: f64::from(finite_clamp(patch.filter.key_tracking, 0.0, 1.0)),
            amp: clamp_times(patch.amp),
            envelope: clamp_times(patch.envelope),
            lfos: patch
                .lfos
                .map(|lfo| (lfo.shape, finite_clamp(lfo.rate_hz, MIN_LFO_HZ, MAX_LFO_HZ))),
            routes: patch.routes.map(|route| {
                route.map(|route| Route {
                    source: route.source as usize,
                    destination: route.destination as usize,
                    amount: route.amount,
                })
            }),
            velocity_sensitivity: f64::from(finite_clamp(patch.velocity_sensitivity, 0.0, 1.0)),
        }
    }
}

struct Voice {
    oscillators: [WavetableOscillator; OSCILLATORS],
    filter: StateVariable,
    design: Option<(f32, f32)>,
    amp: Envelope,
    envelope: Envelope,
    lfos: [Lfo; 2],
    matrix: Matrix,
    key: u8,
    key_hz: f64,
    velocity: f32,
    gain: f64,
}

impl Voice {
    fn new(seed: u32, sample_rate_hz: f32) -> Option<Self> {
        let design = Design::new(Response::LowPass, MIN_CUTOFF_HZ, 1.0, sample_rate_hz)?;
        let envelope = || Envelope::new(EnvelopeCurve::Exponential, Retrigger::FromCurrent);
        Some(Self {
            oscillators: std::array::from_fn(|_| WavetableOscillator::new()),
            filter: StateVariable::new(design),
            design: None,
            amp: envelope(),
            envelope: envelope(),
            lfos: std::array::from_fn(|i| Lfo::new(LfoShape::Sine, 2 * seed + i as u32)),
            matrix: Matrix::new(ROUTE_SMOOTHING_MS, sample_rate_hz),
            key: 0,
            key_hz: 0.0,
            velocity: 0.0,
            gain: 0.0,
        })
    }

    fn sounding(&self) -> bool {
        self.amp.is_active()
    }

    fn reset(&mut self) {
        self.oscillators.iter_mut().for_each(|o| o.reset(0.0));
        self.filter.reset();
        self.design = None;
        self.amp.reset();
        self.envelope.reset();
    }

    fn update(&mut self, prepared: &Prepared, sample_rate_hz: f32) {
        self.amp.set_times(prepared.amp, sample_rate_hz);
        self.envelope.set_times(prepared.envelope, sample_rate_hz);
        for (lfo, &(shape, rate_hz)) in self.lfos.iter_mut().zip(&prepared.lfos) {
            lfo.set_shape(shape);
            lfo.set_rate(Rate::Hz(rate_hz), TEMPO_BPM, sample_rate_hz);
        }
        for (slot, route) in prepared.routes.iter().enumerate() {
            self.matrix.set_route(slot, *route);
        }
    }

    fn start(&mut self, key: u8, velocity: f32, prepared: &Prepared, sample_rate_hz: f32) {
        if !self.sounding() {
            self.reset();
        }
        self.key = key;
        self.key_hz = 440.0 * 2.0_f64.powf((f64::from(key) - 69.0) / 12.0);
        self.velocity = velocity;
        self.gain = 1.0 - prepared.velocity_sensitivity * (1.0 - f64::from(velocity));
        self.update(prepared, sample_rate_hz);
        self.matrix.reset();
        self.lfos.iter_mut().for_each(Lfo::retrigger);
        self.amp.note_on();
        self.envelope.note_on();
    }

    fn release(&mut self) {
        self.amp.note_off();
        self.envelope.note_off();
    }

    fn modulation(&mut self, mod_wheel: f32) -> [f32; DESTINATIONS.len()] {
        let values = [
            self.envelope.process(),
            self.lfos[0].process(),
            self.lfos[1].process(),
            self.velocity,
            ((f64::from(self.key) - 60.0) / 60.0) as f32,
            mod_wheel,
        ];
        for (source, value) in values.into_iter().enumerate() {
            self.matrix.write_source(source, value);
        }
        self.matrix.process()
    }

    fn filter(&mut self, input: f32, offsets: &[f32], prepared: &Prepared, rate: f32) -> f32 {
        let tracking = prepared.key_tracking * (f64::from(self.key) - 60.0) / 12.0;
        let octaves =
            tracking + MOD_CUTOFF_OCTAVES * f64::from(offsets[Destination::Cutoff as usize]);
        let ceiling = f64::from(MAX_CUTOFF_HZ).min(MAX_CUTOFF_RATIO * f64::from(rate));
        let cutoff_hz = (prepared.cutoff_hz * 2.0_f64.powf(octaves))
            .clamp(f64::from(MIN_CUTOFF_HZ), ceiling) as f32;
        let resonance = (prepared.resonance + f64::from(offsets[Destination::Resonance as usize]))
            .clamp(0.0, 1.0);
        let q = (MIN_Q * Q_SPAN.powf(resonance)) as f32;
        if self.design != Some((cutoff_hz, q)) {
            if let Some(design) = Design::new(prepared.response, cutoff_hz, q, rate) {
                self.filter.set_design(design);
            }
            self.design = Some((cutoff_hz, q));
        }
        self.filter.process(input)
    }

    fn process(&mut self, tables: [&Wavetable; OSCILLATORS], context: &Context) -> f64 {
        let prepared = context.prepared;
        let amp = self.amp.process();
        let offsets = self.modulation(context.mod_wheel);
        let pitch = 2.0_f64
            .powf(MOD_PITCH_SEMITONES * f64::from(offsets[Destination::Pitch as usize]) / 12.0);
        let mut mix = 0.0;
        for (i, oscillator) in self.oscillators.iter_mut().enumerate() {
            let frequency_hz = self.key_hz * context.bend * prepared.ratios[i] * pitch;
            oscillator.set_frequency(frequency_hz as f32, context.sample_rate_hz);
            oscillator
                .set_position(prepared.positions[i] + offsets[Destination::Position1 as usize + i]);
            let level =
                (prepared.levels[i] + offsets[Destination::Level1 as usize + i]).clamp(0.0, 1.0);
            mix += f64::from(oscillator.process(tables[i])) * f64::from(level);
        }
        let filtered = self.filter(mix as f32, &offsets, prepared, context.sample_rate_hz);
        f64::from(filtered) * f64::from(amp) * self.gain
    }
}

struct Context<'a> {
    prepared: &'a Prepared,
    bend: f64,
    mod_wheel: f32,
    sample_rate_hz: f32,
}

pub struct Synth<const VOICES: usize> {
    sample_rate_hz: f32,
    prepared: Prepared,
    bend: f64,
    mod_wheel: f32,
    allocator: VoiceAllocator<VOICES>,
    voices: [Voice; VOICES],
}

impl<const VOICES: usize> Synth<VOICES> {
    pub fn new(sample_rate_hz: f32) -> Option<Self> {
        if !(MIN_RATE_HZ..=MAX_RATE_HZ).contains(&sample_rate_hz) {
            return None;
        }
        let voices: Option<Vec<Voice>> = (0..VOICES)
            .map(|i| Voice::new(i as u32, sample_rate_hz))
            .collect();
        let voices: [Voice; VOICES] = voices?.try_into().ok()?;
        let mut synth = Self {
            sample_rate_hz,
            prepared: Prepared::new(&Patch::default()),
            bend: 1.0,
            mod_wheel: 0.0,
            allocator: VoiceAllocator::new(Steal::Oldest),
            voices,
        };
        synth.set_patch(&Patch::default());
        Some(synth)
    }

    pub fn set_patch(&mut self, patch: &Patch) {
        self.prepared = Prepared::new(patch);
        for voice in &mut self.voices {
            voice.update(&self.prepared, self.sample_rate_hz);
        }
    }

    pub fn set_bend(&mut self, semitones: f32) {
        let semitones = finite_clamp(semitones, -MAX_BEND_SEMITONES, MAX_BEND_SEMITONES);
        self.bend = 2.0_f64.powf(f64::from(semitones) / 12.0);
    }

    pub fn set_mod_wheel(&mut self, value: f32) {
        self.mod_wheel = finite_clamp(value, 0.0, 1.0);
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
        self.voices.iter().any(Voice::sounding)
    }

    pub fn process(&mut self, tables: [&Wavetable; OSCILLATORS]) -> f32 {
        let context = Context {
            prepared: &self.prepared,
            bend: self.bend,
            mod_wheel: self.mod_wheel,
            sample_rate_hz: self.sample_rate_hz,
        };
        let mut sum = 0.0;
        for (index, voice) in self.voices.iter_mut().enumerate() {
            if voice.sounding() {
                sum += voice.process(tables, &context);
            } else if self.allocator.state(index) == VoiceState::Released {
                self.allocator.finished(index);
            }
        }
        sum as f32
    }
}

#[cfg(test)]
#[path = "wavetable_tests.rs"]
mod tests;

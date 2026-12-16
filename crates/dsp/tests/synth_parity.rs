mod golden;

use dsp::filter::ladder::Tap;
use dsp::modulation::AdsrTimes;
use dsp::oscillator::MinBlep;
use dsp::oscillator::unison::Settings as UnisonSettings;
use dsp::synth::{
    Destination, FilterControl, FilterInput, FilterPatch, GlideMode, LfoPatch, LfoShape,
    ModEnvelopePatch, ModRoute, ModSlotPatch, ModSource, OscillatorPatch, PartPatch, Patch, Rate,
    Synth, Target, Waveform,
};
use dsp::voice::{Event, Note};
use golden::{GoldenBlock, assert_matches_golden};
use serde::Deserialize;
use serde_json::Value;
use std::sync::{Arc, LazyLock};

static TABLE: LazyLock<Arc<MinBlep>> = LazyLock::new(|| Arc::new(MinBlep::new()));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SynthCase {
    patch: PatchCase,
    events: Vec<Vec<Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnisonCase {
    voices: usize,
    detune: f32,
    spread: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OscillatorCase {
    waveform: String,
    unison: UnisonCase,
    transpose_semitones: f32,
    volume: f32,
    pan: f32,
    phase: f32,
    retrigger: bool,
    invert: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterCase {
    input: String,
    cutoff_hz: f32,
    resonance: f32,
    drive: f32,
    warm: bool,
    analog: bool,
    tap: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AmpCase {
    attack_ms: f32,
    decay_ms: f32,
    sustain: f32,
    release_ms: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartCase {
    oscillators: [OscillatorCase; 2],
    filter: FilterCase,
    amp: AmpCase,
    mix: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilterControlCase {
    cutoff_octaves: f32,
    resonance: f32,
    keytrack: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteCase {
    destination: Option<Vec<Value>>,
    amount: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModEnvelopeCase {
    times: AmpCase,
    routes: [RouteCase; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LfoCase {
    shape: String,
    rate: (String, f64),
    gain: f32,
    offset: f32,
    free: bool,
    routes: [RouteCase; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModSlotCase {
    source: Option<Vec<Value>>,
    routes: [RouteCase; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchCase {
    parts: [PartCase; 2],
    filter_control: FilterControlCase,
    polyphony: usize,
    legato: bool,
    glide_mode: String,
    glide_ms: f32,
    bend_range_semitones: f32,
    drift: f32,
    tuning_hz: f32,
    mod_envelopes: [ModEnvelopeCase; 2],
    lfos: [LfoCase; 2],
    mod_slots: [ModSlotCase; 4],
}

fn waveform(name: &str) -> Waveform {
    match name {
        "sine" => Waveform::Sine,
        "saw" => Waveform::Saw,
        "triangle" => Waveform::Triangle,
        "pulse" => Waveform::Pulse,
        "quarter_pulse" => Waveform::QuarterPulse,
        "eighth_pulse" => Waveform::EighthPulse,
        "falling_ramp" => Waveform::FallingRamp,
        "noise" => Waveform::Noise,
        other => panic!("unknown waveform {other}"),
    }
}

fn tap(name: &str) -> Tap {
    match name {
        "low_pass_12" => Tap::LowPass12,
        "low_pass_24" => Tap::LowPass24,
        "band_pass_12" => Tap::BandPass12,
        "band_pass_24" => Tap::BandPass24,
        "high_pass_12" => Tap::HighPass12,
        "high_pass_24" => Tap::HighPass24,
        other => panic!("unknown tap {other}"),
    }
}

fn input(name: &str) -> FilterInput {
    match name {
        "own" => FilterInput::Own,
        "both" => FilterInput::Both,
        "none" => FilterInput::None,
        other => panic!("unknown input {other}"),
    }
}

fn times(case: &AmpCase) -> AdsrTimes {
    AdsrTimes {
        attack_ms: case.attack_ms,
        decay_ms: case.decay_ms,
        sustain: case.sustain,
        release_ms: case.release_ms,
    }
}

fn target(name: &Value) -> Target {
    match name.as_str().unwrap() {
        "a" => Target::A,
        "b" => Target::B,
        "both" => Target::Both,
        other => panic!("unknown target {other}"),
    }
}

fn index(value: &Value) -> usize {
    value.as_u64().unwrap() as usize
}

fn destination(fields: &[Value]) -> Destination {
    match fields[0].as_str().unwrap() {
        "volume" => Destination::Volume(target(&fields[1])),
        "pitch" => Destination::Pitch(target(&fields[1])),
        "phase" => Destination::Phase(target(&fields[1])),
        "pan" => Destination::Pan(target(&fields[1])),
        "cutoff" => Destination::Cutoff(target(&fields[1])),
        "resonance" => Destination::Resonance(target(&fields[1])),
        "mix" => Destination::Mix(target(&fields[1])),
        "lfo_rate" => Destination::LfoRate(index(&fields[1])),
        "lfo_gain" => Destination::LfoGain(index(&fields[1])),
        other => panic!("unknown destination {other}"),
    }
}

fn source(fields: &[Value]) -> ModSource {
    match fields[0].as_str().unwrap() {
        "velocity" => ModSource::Velocity,
        "mod_wheel" => ModSource::ModWheel,
        "key_track" => ModSource::KeyTrack,
        "amp_envelope" => ModSource::AmpEnvelope(index(&fields[1])),
        "mod_envelope" => ModSource::ModEnvelope(index(&fields[1])),
        "lfo" => ModSource::Lfo(index(&fields[1])),
        other => panic!("unknown source {other}"),
    }
}

fn routes(cases: &[RouteCase; 2]) -> [ModRoute; 2] {
    std::array::from_fn(|slot| ModRoute {
        destination: cases[slot].destination.as_deref().map(destination),
        amount: cases[slot].amount,
    })
}

fn shape(name: &str) -> LfoShape {
    match name {
        "sine" => LfoShape::Sine,
        "triangle" => LfoShape::Triangle,
        "ramp_up" => LfoShape::RampUp,
        "ramp_down" => LfoShape::RampDown,
        "square" => LfoShape::Square,
        "sample_and_hold" => LfoShape::SampleAndHold,
        "ramp" => LfoShape::Ramp,
        "quarter_pulse" => LfoShape::QuarterPulse,
        "eighth_pulse" => LfoShape::EighthPulse,
        "tri_saw" => LfoShape::TriSaw,
        "random" => LfoShape::Random,
        "chaos" => LfoShape::Chaos,
        other => panic!("unknown shape {other}"),
    }
}

fn lfo(case: &LfoCase) -> LfoPatch {
    LfoPatch {
        shape: shape(&case.shape),
        rate: match case.rate.0.as_str() {
            "hz" => Rate::Hz(case.rate.1 as f32),
            "beats" => Rate::Beats(case.rate.1),
            other => panic!("unknown rate {other}"),
        },
        gain: case.gain,
        offset: case.offset,
        free: case.free,
        routes: routes(&case.routes),
    }
}

fn oscillator(case: &OscillatorCase) -> OscillatorPatch {
    OscillatorPatch {
        waveform: waveform(&case.waveform),
        unison: UnisonSettings {
            voices: case.unison.voices,
            detune: case.unison.detune,
            spread: case.unison.spread,
        },
        transpose_semitones: case.transpose_semitones,
        volume: case.volume,
        pan: case.pan,
        phase: case.phase,
        retrigger: case.retrigger,
        invert: case.invert,
    }
}

fn part(case: &PartCase) -> PartPatch {
    PartPatch {
        oscillators: [
            oscillator(&case.oscillators[0]),
            oscillator(&case.oscillators[1]),
        ],
        filter: FilterPatch {
            input: input(&case.filter.input),
            cutoff_hz: case.filter.cutoff_hz,
            resonance: case.filter.resonance,
            drive: case.filter.drive,
            warm: case.filter.warm,
            analog: case.filter.analog,
            tap: case.filter.tap.as_deref().map(tap),
        },
        amp: times(&case.amp),
        mix: case.mix,
    }
}

fn patch(case: &PatchCase) -> Patch {
    Patch {
        parts: [part(&case.parts[0]), part(&case.parts[1])],
        filter_control: FilterControl {
            cutoff_octaves: case.filter_control.cutoff_octaves,
            resonance: case.filter_control.resonance,
            keytrack: case.filter_control.keytrack,
        },
        polyphony: case.polyphony,
        legato: case.legato,
        glide_mode: match case.glide_mode.as_str() {
            "normal" => GlideMode::Normal,
            "slide" => GlideMode::Slide,
            other => panic!("unknown glide mode {other}"),
        },
        glide_ms: case.glide_ms,
        bend_range_semitones: case.bend_range_semitones,
        drift: case.drift,
        tuning_hz: case.tuning_hz,
        mod_envelopes: std::array::from_fn(|index| ModEnvelopePatch {
            times: times(&case.mod_envelopes[index].times),
            routes: routes(&case.mod_envelopes[index].routes),
        }),
        lfos: std::array::from_fn(|index| lfo(&case.lfos[index])),
        mod_slots: std::array::from_fn(|index| ModSlotPatch {
            source: case.mod_slots[index].source.as_deref().map(source),
            routes: routes(&case.mod_slots[index].routes),
        }),
    }
}

fn event(fields: &[Value]) -> (usize, Event) {
    let frame = fields[0].as_u64().unwrap() as usize;
    let number = |index: usize| fields[index].as_f64().unwrap();
    let note = || Note {
        channel: 0,
        key: fields[2].as_u64().unwrap() as u8,
    };
    let event = match fields[1].as_str().unwrap() {
        "on" => Event::NoteOn {
            note: note(),
            velocity: number(3) as f32,
        },
        "off" => Event::NoteOff { note: note() },
        "choke" => Event::Choke { note: note() },
        "all_off" => Event::AllNotesOff,
        "bend" => Event::PitchBend {
            normalized: number(2) as f32,
        },
        "control" => Event::Control {
            number: fields[2].as_u64().unwrap() as u8,
            value: number(3) as f32,
        },
        other => panic!("unknown event {other}"),
    };
    (frame, event)
}

#[test]
fn the_synth_voice_matches_the_reference_model() {
    let block = GoldenBlock {
        name: "synth",
        prepare: |case: SynthCase, rate_hz| {
            let mut synth = Synth::new(rate_hz as f32, &TABLE).unwrap();
            synth.set_patch(&patch(&case.patch));
            let mut events: Vec<(usize, Event)> =
                case.events.iter().map(|fields| event(fields)).collect();
            events.sort_by_key(|(frame, _)| *frame);
            let mut frame = 0;
            let mut cursor = 0;
            move |_: [f32; 2]| {
                while cursor < events.len() && events[cursor].0 == frame {
                    synth.handle(events[cursor].1);
                    cursor += 1;
                }
                frame += 1;
                synth.process()
            }
        },
    };
    assert_matches_golden(block, 2.0 * f32::EPSILON);
}

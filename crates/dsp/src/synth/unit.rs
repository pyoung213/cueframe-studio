use super::modulation::{
    AMP_ENVELOPE, CUTOFF, CUTOFF_RANGE_OCTAVES, DESTINATIONS, KEY_TRACK, KEY_TRACK_CENTRE,
    KEY_TRACK_SPAN, LFO, LFO_GAIN, LFO_RATE, LFO_RATE_RANGE_OCTAVES, LFOS, MIX, MOD_ENVELOPE,
    MOD_ENVELOPES, MOD_SMOOTHING_MS, MOD_WHEEL, Modulation, PAN, PHASE, PHASE_RANGE_CYCLES, PITCH,
    PITCH_RANGE_SEMITONES, RESONANCE, ROUTES, SOURCES, VELOCITY, VOLUME, bounded, part_amount,
    scaled_rate,
};
use super::{
    CONTROL_SAMPLES, DEFAULT_TUNING_HZ, FILTER_SWITCH_MS, FilterInput, LfoPatch, OSCILLATOR_LEVEL,
    OSCILLATORS, OscillatorPatch, PARTS, Patch, Source, TUNING_RANGE_HZ, Waveform,
};
use crate::filter::ladder::{Ladder, Settings as LadderSettings, tracked_cutoff_hz};
use crate::filter::moog::{Moog, Settings as MoogSettings};
use crate::modulation::{Envelope, EnvelopeCurve, Lfo, LfoShape, ModMatrix, Retrigger, Route};
use crate::oscillator::MinBlep;
use crate::oscillator::unison::{MAX_VOICES, Unison};
use std::sync::Arc;

pub(super) struct NoteStart {
    pub key: u8,
    pub from: Option<f64>,
    pub glide_samples: u32,
    pub drift_semitones: f64,
    pub velocity: f32,
}

pub(super) struct Clock {
    pub bend_semitones: f64,
    pub tempo_bpm: f64,
    pub sample_rate_hz: f32,
    pub free_lfos: [f32; LFOS],
}

pub(super) struct Unit {
    oscillators: [[Unison<Source>; OSCILLATORS]; PARTS],
    ladders: [[Ladder; 2]; PARTS],
    moogs: [[Moog; 2]; PARTS],
    amp: [Envelope; PARTS],
    mod_envelopes: [Envelope; MOD_ENVELOPES],
    lfos: [Lfo; LFOS],
    matrix: ModMatrix<SOURCES, DESTINATIONS, ROUTES>,
    modulation: Modulation,
    retrigger_pending: bool,
    filters: [Option<LadderSettings>; PARTS],
    analog: [bool; PARTS],
    switch_left: [u32; PARTS],
    switch_length: [u32; PARTS],
    drift_semitones: f64,
    pitch: f64,
    start: f64,
    target: f64,
    remaining: u32,
    length: u32,
    fade_left: u32,
    fade_length: u32,
    clock: u32,
    index: u32,
    pub(super) owner: Option<usize>,
}

fn unit(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value.clamp(0.0, 1.0))
    } else {
        0.0
    }
}

fn finite(value: f32) -> f64 {
    if value.is_finite() {
        f64::from(value)
    } else {
        0.0
    }
}

fn gains(oscillator: &OscillatorPatch, volume: f32, pan: f32) -> [f32; 2] {
    let sign = if oscillator.invert { -1.0 } else { 1.0 };
    let level = OSCILLATOR_LEVEL * unit(oscillator.volume + volume) * sign;
    let pan = oscillator.pan + pan;
    let pan = if pan.is_finite() {
        f64::from(pan.clamp(0.0, 1.0))
    } else {
        0.5
    };
    [
        (level * 2.0 * (1.0 - pan)) as f32,
        (level * 2.0 * pan) as f32,
    ]
}

const ANALOG_ONSET: f32 = 1.14;
const LFO_GAIN_DEPTH: f32 = 2.0;

fn analog(settings: LadderSettings) -> MoogSettings {
    MoogSettings {
        cutoff_hz: settings.cutoff_hz,
        resonance: settings.resonance / ANALOG_ONSET,
        drive: settings.drive,
        compensation: 0.0,
        tap: settings.tap,
    }
}

fn amp_envelope() -> Envelope {
    let mut envelope = Envelope::new(EnvelopeCurve::Normalised, Retrigger::FromZero);
    envelope.set_squared(true);
    envelope
}

fn mod_envelope() -> Envelope {
    Envelope::new(EnvelopeCurve::Normalised, Retrigger::FromZero)
}

fn unit_lfos(index: u32) -> [Lfo; LFOS] {
    std::array::from_fn(|lfo| Lfo::new(LfoShape::Sine, index * LFOS as u32 + lfo as u32 + 1))
}

fn lfo_value(patch: &LfoPatch, shape: f32, gain_modulation: f32) -> f32 {
    let gain = unit(patch.gain + gain_modulation) as f32;
    let offset = if patch.offset.is_finite() {
        patch.offset.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    0.5 * (gain * shape + offset)
}

impl Unit {
    pub(super) fn new(table: &Arc<MinBlep>, sample_rate_hz: f32, index: u32) -> Option<Self> {
        let stack = |part: u32, oscillator: u32| {
            Unison::stack(std::array::from_fn(|voice| {
                let seed = ((index * 2 + part) * 2 + oscillator) * MAX_VOICES as u32 + voice as u32;
                Source::new(Arc::clone(table), Waveform::Saw, seed + 1)
            }))
        };
        let ladder = || Ladder::new(sample_rate_hz);
        let moog = || Moog::new(sample_rate_hz, 1);
        Some(Self {
            oscillators: [[stack(0, 0), stack(0, 1)], [stack(1, 0), stack(1, 1)]],
            ladders: [[ladder()?, ladder()?], [ladder()?, ladder()?]],
            moogs: [[moog()?, moog()?], [moog()?, moog()?]],
            amp: [amp_envelope(), amp_envelope()],
            mod_envelopes: [mod_envelope(), mod_envelope()],
            lfos: unit_lfos(index),
            matrix: ModMatrix::new(MOD_SMOOTHING_MS, sample_rate_hz),
            modulation: [0.0; DESTINATIONS],
            retrigger_pending: false,
            filters: [None; PARTS],
            analog: [false; PARTS],
            switch_left: [0; PARTS],
            switch_length: [0; PARTS],
            drift_semitones: 0.0,
            pitch: 0.0,
            start: 0.0,
            target: 0.0,
            remaining: 0,
            length: 0,
            fade_left: 0,
            fade_length: 0,
            clock: 0,
            index,
            owner: None,
        })
    }

    pub(super) fn is_audible(&self) -> bool {
        self.fade_length > 0 || self.amp.iter().any(Envelope::is_active)
    }

    pub(super) fn fade_left(&self) -> u32 {
        if self.fade_length > 0 {
            self.fade_left
        } else {
            u32::MAX
        }
    }

    #[cfg(test)]
    pub(super) fn drift_semitones(&self) -> f64 {
        self.drift_semitones
    }

    pub(super) fn pitch(&self) -> f64 {
        self.pitch
    }

    pub(super) fn set_routes(&mut self, routes: &[Option<Route>; ROUTES]) {
        for (slot, route) in routes.iter().enumerate() {
            self.matrix.set_route(slot, *route);
        }
    }

    pub(super) fn set_mod_wheel(&mut self, value: f32) {
        self.matrix.set_source(MOD_WHEEL, value);
    }

    pub(super) fn start(
        &mut self,
        note: NoteStart,
        patch: &Patch,
        sample_rate_hz: f32,
        tempo_bpm: f64,
    ) {
        self.drift_semitones = note.drift_semitones;
        self.glide(f64::from(note.key), note.from, note.glide_samples);
        self.clock = 0;
        self.fade_left = 0;
        self.fade_length = 0;
        self.retrigger_pending = true;
        for (envelope, settings) in self.mod_envelopes.iter_mut().zip(&patch.mod_envelopes) {
            envelope.reset();
            envelope.set_times(settings.times, sample_rate_hz);
            envelope.note_on();
        }
        self.matrix.reset();
        for source in [MOD_ENVELOPE, LFO, AMP_ENVELOPE] {
            self.matrix.write_source(source, 0.0);
            self.matrix.write_source(source + 1, 0.0);
        }
        self.matrix
            .write_source(VELOCITY, note.velocity.clamp(0.0, 1.0));
        self.write_key(note.key);
        self.modulation = self.matrix.process();
        for (index, (lfo, settings)) in self.lfos.iter_mut().zip(&patch.lfos).enumerate() {
            let octaves =
                LFO_RATE_RANGE_OCTAVES * f64::from(bounded(self.modulation[LFO_RATE + index]));
            lfo.set_rate(
                scaled_rate(settings.rate, octaves),
                tempo_bpm,
                sample_rate_hz,
            );
            lfo.retrigger();
        }
        for (index, part) in patch.parts.iter().enumerate() {
            let amp = &mut self.amp[index];
            amp.reset();
            amp.set_times(part.amp, sample_rate_hz);
            amp.note_on();
            self.ladders[index].iter_mut().for_each(Ladder::reset);
            self.moogs[index].iter_mut().for_each(Moog::reset);
            self.analog[index] = part.filter.analog;
            self.switch_left[index] = 0;
            for (stack, oscillator) in self.oscillators[index].iter_mut().zip(&part.oscillators) {
                stack.set_shape(oscillator.waveform);
                stack.set_settings(oscillator.unison);
            }
        }
    }

    fn write_key(&mut self, key: u8) {
        let position = (f32::from(key) - KEY_TRACK_CENTRE) / KEY_TRACK_SPAN;
        self.matrix.write_source(KEY_TRACK, position);
    }

    pub(super) fn legato(&mut self, key: u8, from: Option<f64>, glide_samples: u32) {
        self.write_key(key);
        self.glide(f64::from(key), from, glide_samples);
    }

    fn glide(&mut self, target: f64, from: Option<f64>, samples: u32) {
        self.target = target;
        match from {
            Some(from) if samples > 0 => {
                self.start = from;
                self.pitch = from;
                self.remaining = samples;
                self.length = samples;
            }
            _ => {
                self.pitch = target;
                self.remaining = 0;
            }
        }
    }

    pub(super) fn release(&mut self) {
        self.amp.iter_mut().for_each(Envelope::note_off);
        self.mod_envelopes.iter_mut().for_each(Envelope::note_off);
    }

    pub(super) fn fade(&mut self, samples: u32) {
        self.owner = None;
        if !self.is_audible() || self.fade_length > 0 {
            return;
        }
        if samples == 0 {
            self.silence();
        } else {
            self.fade_left = samples;
            self.fade_length = samples;
        }
    }

    pub(super) fn reset(&mut self) {
        self.silence();
        self.ladders.iter_mut().flatten().for_each(Ladder::reset);
        self.moogs.iter_mut().flatten().for_each(Moog::reset);
        self.mod_envelopes.iter_mut().for_each(Envelope::reset);
        self.lfos = unit_lfos(self.index);
        self.matrix.reset();
        self.modulation = [0.0; DESTINATIONS];
        self.retrigger_pending = false;
        self.filters = [None; PARTS];
        self.analog = [false; PARTS];
        self.switch_left = [0; PARTS];
        self.drift_semitones = 0.0;
        self.pitch = 0.0;
        self.start = 0.0;
        self.target = 0.0;
        self.remaining = 0;
        self.length = 0;
        self.clock = 0;
    }

    pub(super) fn silence(&mut self) {
        self.amp.iter_mut().for_each(Envelope::reset);
        self.fade_left = 0;
        self.fade_length = 0;
        self.owner = None;
    }

    fn switch_model(&mut self, index: usize, analog: bool, sample_rate_hz: f32) {
        if analog == self.analog[index] {
            return;
        }
        self.analog[index] = analog;
        if self.switch_left[index] > 0 {
            self.switch_left[index] = self.switch_length[index] - self.switch_left[index];
            return;
        }
        if analog {
            self.moogs[index].iter_mut().for_each(Moog::reset);
        } else {
            self.ladders[index].iter_mut().for_each(Ladder::reset);
        }
        let length = super::samples(FILTER_SWITCH_MS, sample_rate_hz).max(1);
        self.switch_left[index] = length;
        self.switch_length[index] = length;
    }

    fn control(&mut self, patch: &Patch, clock: &Clock) {
        let sample_rate_hz = clock.sample_rate_hz;
        let bend_semitones = clock.bend_semitones;
        let tuning_hz = if patch.tuning_hz.is_finite() {
            f64::from(patch.tuning_hz.clamp(TUNING_RANGE_HZ.0, TUNING_RANGE_HZ.1))
        } else {
            f64::from(DEFAULT_TUNING_HZ)
        };
        let pitch = self.pitch + self.drift_semitones + bend_semitones;
        for (index, part) in patch.parts.iter().enumerate() {
            for (stack, oscillator) in self.oscillators[index].iter_mut().zip(&part.oscillators) {
                let semitones = pitch
                    + finite(oscillator.transpose_semitones)
                    + PITCH_RANGE_SEMITONES
                        * f64::from(part_amount(&self.modulation, PITCH, index));
                let frequency_hz = tuning_hz * ((semitones - 69.0) / 12.0).exp2();
                stack.set_shape(oscillator.waveform);
                stack.set_settings(oscillator.unison);
                stack.set_frequency(frequency_hz as f32, sample_rate_hz);
            }
            self.amp[index].set_times(part.amp, sample_rate_hz);
            let control = &patch.filter_control;
            let filter = &part.filter;
            self.switch_model(index, filter.analog, sample_rate_hz);
            let octaves = finite(control.cutoff_octaves)
                + CUTOFF_RANGE_OCTAVES * f64::from(part_amount(&self.modulation, CUTOFF, index));
            let resonance = filter.resonance + part_amount(&self.modulation, RESONANCE, index);
            let cutoff_hz = f64::from(filter.cutoff_hz) * octaves.exp2();
            self.filters[index] = filter.tap.map(|tap| LadderSettings {
                cutoff_hz: tracked_cutoff_hz(
                    cutoff_hz as f32,
                    finite(control.keytrack) as f32,
                    self.pitch as f32,
                ),
                resonance: (unit(resonance) + unit(control.resonance)) as f32,
                drive: filter.drive,
                warm: filter.warm,
                tap,
            });
        }
        for (envelope, settings) in self.mod_envelopes.iter_mut().zip(&patch.mod_envelopes) {
            envelope.set_times(settings.times, sample_rate_hz);
        }
        for (index, (lfo, settings)) in self.lfos.iter_mut().zip(&patch.lfos).enumerate() {
            let octaves =
                LFO_RATE_RANGE_OCTAVES * f64::from(bounded(self.modulation[LFO_RATE + index]));
            lfo.set_rate(
                scaled_rate(settings.rate, octaves),
                clock.tempo_bpm,
                sample_rate_hz,
            );
        }
    }

    fn modulate(&mut self, patch: &Patch, clock: &Clock) -> [f32; PARTS] {
        let amp = [self.amp[0].process(), self.amp[1].process()];
        for (part, level) in amp.iter().enumerate() {
            self.matrix.write_source(AMP_ENVELOPE + part, *level);
        }
        for (index, envelope) in self.mod_envelopes.iter_mut().enumerate() {
            self.matrix
                .write_source(MOD_ENVELOPE + index, envelope.process());
        }
        for (index, settings) in patch.lfos.iter().enumerate() {
            let lfo = &mut self.lfos[index];
            lfo.set_shape(settings.shape);
            let shape = if settings.free {
                clock.free_lfos[index]
            } else if settings.shape == LfoShape::Chaos {
                lfo.advance_phase();
                clock.free_lfos[index]
            } else {
                lfo.process()
            };
            let gain = LFO_GAIN_DEPTH * bounded(self.modulation[LFO_GAIN + index]);
            let value = lfo_value(settings, shape, gain);
            self.matrix.write_source(LFO + index, value);
        }
        self.modulation = self.matrix.process();
        amp
    }

    fn retrigger(&mut self, patch: &Patch) {
        self.retrigger_pending = false;
        for (index, part) in patch.parts.iter().enumerate() {
            let offset =
                PHASE_RANGE_CYCLES * f64::from(part_amount(&self.modulation, PHASE, index));
            for (stack, oscillator) in self.oscillators[index].iter_mut().zip(&part.oscillators) {
                if oscillator.retrigger {
                    stack.reset((finite(oscillator.phase) + offset).rem_euclid(1.0));
                }
            }
        }
    }

    fn filtered(&mut self, index: usize, channel: usize, sample: f32) -> f32 {
        let Some(settings) = self.filters[index] else {
            return sample;
        };
        let moog = &mut self.moogs[index][channel];
        let ladder = &mut self.ladders[index][channel];
        let mut run = |is_analog: bool| {
            if is_analog {
                moog.process(sample, analog(settings))
            } else {
                ladder.process(sample, settings)
            }
        };
        let incoming = run(self.analog[index]);
        if self.switch_left[index] == 0 {
            return incoming;
        }
        let outgoing = run(!self.analog[index]);
        if self.switch_left[index] == self.switch_length[index] {
            return outgoing;
        }
        let fade = self.switch_left[index] as f32 / self.switch_length[index] as f32;
        incoming + (outgoing - incoming) * fade
    }

    pub(super) fn process(&mut self, patch: &Patch, clock: &Clock) -> [f32; 2] {
        if self.remaining > 0 {
            self.remaining -= 1;
            let left = f64::from(self.remaining) / f64::from(self.length);
            self.pitch = self.target - (self.target - self.start) * left;
        }
        let amp = self.modulate(patch, clock);
        if self.clock.is_multiple_of(CONTROL_SAMPLES) {
            self.control(patch, clock);
        }
        if self.retrigger_pending {
            self.retrigger(patch);
        }
        self.clock = self.clock.wrapping_add(1);
        let mut parts = [[0.0f32; 2]; PARTS];
        for (index, part) in patch.parts.iter().enumerate() {
            for (stack, oscillator) in self.oscillators[index].iter_mut().zip(&part.oscillators) {
                let [left, right] = stack.process();
                let [left_gain, right_gain] = gains(
                    oscillator,
                    part_amount(&self.modulation, VOLUME, index),
                    part_amount(&self.modulation, PAN, index),
                );
                parts[index][0] += left_gain * left;
                parts[index][1] += right_gain * right;
            }
        }
        let mut output = [0.0f32; 2];
        for (index, part) in patch.parts.iter().enumerate() {
            let mix = part.mix + part_amount(&self.modulation, MIX, index);
            let level = amp[index] * unit(mix) as f32;
            let input = match part.filter.input {
                FilterInput::Own => parts[index],
                FilterInput::Both => [parts[0][0] + parts[1][0], parts[0][1] + parts[1][1]],
                FilterInput::None => [0.0; 2],
            };
            for (channel, sample) in input.into_iter().enumerate() {
                output[channel] += self.filtered(index, channel, sample) * level;
            }
            self.switch_left[index] = self.switch_left[index].saturating_sub(1);
        }
        if self.fade_length > 0 {
            let gain = self.fade_left as f32 / self.fade_length as f32;
            output = output.map(|sample| sample * gain);
            self.fade_left -= 1;
            if self.fade_left == 0 {
                self.silence();
            }
        }
        output
    }
}

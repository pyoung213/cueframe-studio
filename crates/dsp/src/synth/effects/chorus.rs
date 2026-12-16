use super::finite_or;
use crate::delay::Line;
use crate::dynamics::coefficient;
use crate::modulation::{Lfo, LfoShape, Rate};

pub const CHORUS_MIN_DELAY_MS: f32 = 1.0;
pub const CHORUS_MAX_DELAY_MS: f32 = 40.0;
pub const CHORUS_DEPTH_POWER: i32 = 4;
pub const CHORUS_DUAL_RATIO: f64 = 1.5;
pub const CHORUS_PHASES: [[f64; 2]; 2] = [[0.0, 0.25], [0.5, 0.75]];
pub const CHORUS_MAX_FEEDBACK: f32 = 0.95;
pub const CHORUS_MAX_RATE_HZ: f32 = 40.0;
pub(super) const CHORUS_SWING_MS: f64 = 21.34;
pub(super) const CHORUS_CENTRE_OFFSET_MS: f64 = 0.118;
const CHORUS_SHORTEST_MS: f64 = 0.381;
pub const CHORUS_DELAY_GLIDE_MS: f32 = 30.0;
const WRITE_LIMIT: f64 = 1e30;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChorusControls {
    pub on: bool,
    pub delay_ms: f32,
    pub depth: f32,
    pub rate_hz: f32,
    pub feedback: f32,
    pub dual: bool,
    pub mix: f32,
}

impl ChorusControls {
    pub const OFF: Self = Self {
        on: false,
        delay_ms: 20.5,
        depth: 0.5,
        rate_hz: 0.5,
        feedback: 0.0,
        dual: false,
        mix: 0.5,
    };
}

pub(super) fn chorus_tap_ms(base_ms: f64, swing_ms: f64, lfo: f64) -> f64 {
    let centre = base_ms - CHORUS_CENTRE_OFFSET_MS;
    let reach = swing_ms.min((centre - CHORUS_SHORTEST_MS).max(0.0));
    (centre + reach * lfo).max(CHORUS_SHORTEST_MS)
}

pub(super) struct Chorus {
    lines: [Line; 2],
    lfos: [[Lfo; 2]; 2],
    rate_hz: f32,
    delay_ms: f64,
    glide: f64,
    snap: bool,
    sample_rate_hz: f32,
}

impl Chorus {
    pub(super) fn new(sample_rate_hz: f32) -> Option<Self> {
        let longest = (CHORUS_DUAL_RATIO * f64::from(CHORUS_MAX_DELAY_MS)
            - CHORUS_CENTRE_OFFSET_MS
            + CHORUS_SWING_MS)
            * 1e-3;
        let len = (longest * f64::from(sample_rate_hz)).ceil() as usize + 8;
        let mut chorus = Self {
            lines: [Line::new(len)?, Line::new(len)?],
            lfos: [(); 2].map(|()| [(); 2].map(|()| Lfo::new(LfoShape::Sine, 0))),
            rate_hz: f32::NAN,
            delay_ms: 0.0,
            glide: coefficient(CHORUS_DELAY_GLIDE_MS, sample_rate_hz)?,
            snap: true,
            sample_rate_hz,
        };
        chorus.reset();
        Some(chorus)
    }

    pub(super) fn reset(&mut self) {
        self.snap = true;
        self.lines.iter_mut().for_each(Line::reset);
        for (voice, phases) in self.lfos.iter_mut().zip(CHORUS_PHASES) {
            for (lfo, phase) in voice.iter_mut().zip(phases) {
                lfo.retrigger();
                lfo.set_phase_offset(phase);
            }
        }
    }

    pub(super) fn process(&mut self, frame: [f32; 2], controls: &ChorusControls) -> [f32; 2] {
        let rate_hz = finite_or(controls.rate_hz, 0.0).clamp(0.0, CHORUS_MAX_RATE_HZ);
        if rate_hz != self.rate_hz {
            self.rate_hz = rate_hz;
            for lfo in self.lfos.iter_mut().flatten() {
                lfo.set_rate(Rate::Hz(rate_hz), 120.0, self.sample_rate_hz);
            }
        }
        let target_ms = f64::from(
            finite_or(controls.delay_ms, CHORUS_MIN_DELAY_MS)
                .clamp(CHORUS_MIN_DELAY_MS, CHORUS_MAX_DELAY_MS),
        );
        if std::mem::take(&mut self.snap) {
            self.delay_ms = target_ms;
        }
        self.delay_ms += (1.0 - self.glide) * (target_ms - self.delay_ms);
        let delay_ms = self.delay_ms;
        let swing = CHORUS_SWING_MS
            * f64::from(finite_or(controls.depth, 0.0).clamp(0.0, 1.0)).powi(CHORUS_DEPTH_POWER);
        let feedback = f64::from(
            finite_or(controls.feedback, 0.0).clamp(-CHORUS_MAX_FEEDBACK, CHORUS_MAX_FEEDBACK),
        );
        let mix = f64::from(finite_or(controls.mix, 0.0).clamp(0.0, 1.0));
        let per_ms = 1e-3 * f64::from(self.sample_rate_hz);
        let taps = |base_ms: f64, lfo: f64| chorus_tap_ms(base_ms, swing, lfo) * per_ms;
        [0, 1].map(|c| {
            let first = f64::from(self.lfos[0][c].process());
            let second = f64::from(self.lfos[1][c].process());
            let line = &mut self.lines[c];
            let tap = f64::from(line.read(taps(delay_ms, first)) as f32);
            let wet = if controls.dual {
                let other = f64::from(line.read(taps(CHORUS_DUAL_RATIO * delay_ms, second)) as f32);
                0.5 * (tap + other)
            } else {
                tap
            };
            let x = f64::from(frame[c]);
            line.write((x + feedback * tap).clamp(-WRITE_LIMIT, WRITE_LIMIT) as f32);
            (x + mix * (wet - x)) as f32
        })
    }
}

mod envelope;
mod lfo;
mod matrix;

pub use envelope::{
    ATTACK_OVERSHOOT, AdsrTimes, DECAY_OVERSHOOT, DEFAULT_CURVE_CONSTANT, Envelope, EnvelopeCurve,
    MAX_CURVE_CONSTANT, MAX_STAGE_MS, MIN_CURVE_CONSTANT, Retrigger, Stage,
};
pub use lfo::{CHAOS_TIME_PER_CYCLE, Lfo, LfoShape, MAX_CHAOS_STEP, Rate};
pub use matrix::{ModMatrix, Route};

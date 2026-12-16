mod ballistics;
mod gain_computer;
mod lookahead;
mod true_peak;

pub use ballistics::{Ballistics, PeakDetector, RmsDetector, coefficient};
pub use gain_computer::GainComputer;
pub use lookahead::Lookahead;
pub use true_peak::TruePeak;

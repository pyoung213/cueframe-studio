use crate::subnormal::{flush_state, flush_subnormal};

#[derive(Clone, Copy)]
pub enum Interpolation {
    Lagrange,
    Allpass,
}

pub struct FractionalDelay {
    buffer: Vec<f32>,
    write: usize,
    tap: usize,
    kernel: Kernel,
    method: Interpolation,
    previous_input: f64,
    previous_output: f64,
}

enum Kernel {
    Integer,
    Lagrange([f64; 4]),
    Allpass(f64),
}

impl FractionalDelay {
    pub fn new(max_samples: usize, method: Interpolation) -> Option<Self> {
        let len = max_samples.checked_add(4)?;
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(len).ok()?;
        buffer.resize(len, 0.0);
        Some(Self {
            buffer,
            write: 0,
            tap: 0,
            kernel: Kernel::Integer,
            method,
            previous_input: 0.0,
            previous_output: 0.0,
        })
    }

    pub fn set_delay(&mut self, samples: f32) -> bool {
        if !samples.is_finite()
            || samples < 0.0
            || f64::from(samples) > (self.buffer.len() - 4) as f64
        {
            return false;
        }
        self.tap = samples.floor() as usize;
        let fraction = f64::from(samples.fract());
        self.kernel = match self.method {
            _ if fraction == 0.0 => Kernel::Integer,
            Interpolation::Lagrange => {
                self.tap = self.tap.saturating_sub(1);
                let x = f64::from(samples) - self.tap as f64;
                Kernel::Lagrange([
                    -(x - 1.0) * (x - 2.0) * (x - 3.0) / 6.0,
                    x * (x - 2.0) * (x - 3.0) / 2.0,
                    -x * (x - 1.0) * (x - 3.0) / 2.0,
                    x * (x - 1.0) * (x - 2.0) / 6.0,
                ])
            }
            Interpolation::Allpass => {
                if fraction < 0.5 && self.tap > 0 {
                    self.tap -= 1;
                }
                let section_delay = f64::from(samples) - self.tap as f64;
                Kernel::Allpass((1.0 - section_delay) / (1.0 + section_delay))
            }
        };
        true
    }

    pub fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.write = 0;
        self.previous_input = 0.0;
        self.previous_output = 0.0;
    }

    pub fn process(&mut self, input: f32) -> f32 {
        self.buffer[self.write] = flush_subnormal(input);
        let tap = |offset| {
            let index = (self.write + self.buffer.len() - (self.tap + offset)) % self.buffer.len();
            f64::from(self.buffer[index])
        };
        let sample = tap(0usize);
        let output = match self.kernel {
            Kernel::Integer => sample,
            Kernel::Lagrange(weights) => weights.iter().enumerate().map(|(i, w)| w * tap(i)).sum(),
            Kernel::Allpass(a) => self.previous_input + a * (sample - self.previous_output),
        };
        self.previous_input = sample;
        self.previous_output = flush_state(output);
        self.write = (self.write + 1) % self.buffer.len();
        flush_subnormal(output as f32)
    }
}

pub(crate) fn lagrange(delay_samples: f64) -> (usize, [f64; 4]) {
    let whole = delay_samples.max(2.0).floor();
    let x = delay_samples.max(2.0) - whole + 1.0;
    let weights = [
        -(x - 1.0) * (x - 2.0) * (x - 3.0) / 6.0,
        x * (x - 2.0) * (x - 3.0) / 2.0,
        -x * (x - 1.0) * (x - 3.0) / 2.0,
        x * (x - 1.0) * (x - 2.0) / 6.0,
    ];
    (whole as usize - 1, weights)
}

pub(crate) struct Line {
    buffer: Vec<f32>,
    write: usize,
}

impl Line {
    pub(crate) fn new(len: usize) -> Option<Self> {
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(len).ok()?;
        buffer.resize(len, 0.0);
        Some(Self { buffer, write: 0 })
    }

    pub(crate) fn read(&self, delay_samples: f64) -> f64 {
        let longest = (self.buffer.len() - 3) as f64;
        let delay_samples = if delay_samples.is_finite() {
            delay_samples.clamp(2.0, longest)
        } else {
            2.0
        };
        let (base, weights) = lagrange(delay_samples);
        let len = self.buffer.len();
        let tap = |offset: usize| f64::from(self.buffer[(self.write + len - base - offset) % len]);
        weights.iter().enumerate().map(|(i, w)| w * tap(i)).sum()
    }

    pub(crate) fn oldest(&self) -> f32 {
        self.buffer[self.write]
    }

    pub(crate) fn write(&mut self, sample: f32) {
        self.buffer[self.write] = flush_subnormal(sample);
        self.write = (self.write + 1) % self.buffer.len();
    }

    pub(crate) fn reset(&mut self) {
        self.buffer.fill(0.0);
        self.write = 0;
    }

    #[cfg(test)]
    pub(crate) fn recent_energy(&self, count: usize) -> f64 {
        let len = self.buffer.len();
        (1..=count)
            .map(|k| f64::from(self.buffer[(self.write + len - k) % len]).powi(2))
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_reads_before_writing_and_clamps_its_delay() {
        let mut line = Line::new(16).unwrap();
        for n in 0..40 {
            let expected = (n - 5).max(0) as f64;
            assert_eq!(line.read(5.0), expected);
            assert_eq!(line.read(0.5), (n - 2).max(0) as f64);
            assert_eq!(line.read(f64::NAN), (n - 2).max(0) as f64);
            assert_eq!(line.read(1e9), (n - 13).max(0) as f64);
            line.write(n as f32);
        }
        line.reset();
        assert_eq!(line.read(3.0), 0.0);
    }

    #[test]
    fn the_oldest_sample_is_the_full_length_ago() {
        let mut line = Line::new(4).unwrap();
        for n in 0..12 {
            assert_eq!(line.oldest(), (n - 4).max(0) as f32);
            line.write(n as f32);
        }
    }

    #[test]
    fn integer_taps_wrap_and_invalid_settings_leave_the_tap_unchanged() {
        for method in [Interpolation::Lagrange, Interpolation::Allpass] {
            let mut delay = FractionalDelay::new(3, method).unwrap();
            assert!(delay.set_delay(3.0));
            assert!(!delay.set_delay(3.25));
            assert!(!delay.set_delay(f32::NAN));
            for i in 0..22 {
                assert_eq!(delay.process(i as f32), (i - 3).max(0) as f32);
            }
            delay.reset();
            assert_eq!(delay.process(1.0), 0.0);
        }
    }

    #[test]
    fn cubic_interpolation_reconstructs_a_cubic_between_samples() {
        let mut delay = FractionalDelay::new(3, Interpolation::Lagrange).unwrap();
        assert!(delay.set_delay(2.5));
        for n in 0..20 {
            let result = delay.process((n as f32).powi(3));
            if n >= 4 {
                assert_eq!(result, (n as f32 - 2.5).powi(3));
            }
        }
    }

    #[test]
    fn first_order_allpass_has_unit_impulse_energy_and_fractional_dc_delay() {
        for delay_samples in [2.5, 3.05] {
            let mut delay = FractionalDelay::new(4, Interpolation::Allpass).unwrap();
            assert!(delay.set_delay(delay_samples));
            let (mut energy, mut moment) = (0.0, 0.0);
            for n in 0..128 {
                let y = f64::from(delay.process(if n == 0 { 1.0 } else { 0.0 }));
                energy += y * y;
                moment += f64::from(n) * y;
            }
            assert!((energy - 1.0).abs() < 1e-6);
            assert!((moment - f64::from(delay_samples)).abs() < 1e-6);
        }
    }
}

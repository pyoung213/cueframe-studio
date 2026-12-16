use crate::fft;

pub const MIN_TABLE_SIZE: usize = 8;
pub const MAX_TABLE_SIZE: usize = 1 << 14;
pub const LEVEL_HEADROOM: usize = 16;
pub const MIN_LEVEL_SIZE: usize = 256;
pub const CROSSFADE_START_OCTAVES: f64 = 0.5;
const GUARD_BEFORE: usize = 1;
const GUARD_AFTER: usize = 2;
const GUARDS: usize = GUARD_BEFORE + GUARD_AFTER;

struct Level {
    size: usize,
    samples: Vec<f32>,
}

pub struct Wavetable {
    size: usize,
    frames: usize,
    levels: Vec<Level>,
}

impl Wavetable {
    pub fn new(cycles: &[Vec<f32>]) -> Option<Self> {
        let size = cycles.first()?.len();
        let valid = size.is_power_of_two()
            && (MIN_TABLE_SIZE..=MAX_TABLE_SIZE).contains(&size)
            && cycles
                .iter()
                .all(|cycle| cycle.len() == size && cycle.iter().all(|x| x.is_finite()));
        if !valid {
            return None;
        }
        let mut levels: Vec<Level> = (0..size.trailing_zeros() as usize)
            .map(|level| {
                let level_size =
                    (LEVEL_HEADROOM * harmonics_at_level(size, level)).max(MIN_LEVEL_SIZE);
                Level {
                    size: level_size,
                    samples: Vec::with_capacity((level_size + GUARDS) * cycles.len()),
                }
            })
            .collect();
        for cycle in cycles {
            let (spectrum_re, spectrum_im) = spectrum(cycle);
            for (index, level) in levels.iter_mut().enumerate() {
                let harmonics = harmonics_at_level(size, index);
                let (mut re, mut im) = (vec![0.0; level.size], vec![0.0; level.size]);
                let scale = level.size as f64 / size as f64;
                for k in 1..=harmonics {
                    re[k] = spectrum_re[k] * scale;
                    im[k] = spectrum_im[k] * scale;
                    if k < level.size - k {
                        re[level.size - k] = spectrum_re[size - k] * scale;
                        im[level.size - k] = spectrum_im[size - k] * scale;
                    }
                }
                fft::transform(&mut re, &mut im, true);
                level.samples.push(re[level.size - 1] as f32);
                level.samples.extend(re.iter().map(|&x| x as f32));
                level
                    .samples
                    .extend(re[..GUARD_AFTER].iter().map(|&x| x as f32));
            }
        }
        Some(Self {
            size,
            frames: cycles.len(),
            levels,
        })
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn harmonics_for(&self, increment: f64) -> usize {
        harmonics_at_level(self.size, self.blend_for(increment).0)
    }

    fn blend_for(&self, increment: f64) -> (usize, f32) {
        let last = self.levels.len() - 1;
        let octaves = (self.size as f64 * increment).log2();
        if octaves.is_nan() || octaves <= 0.0 {
            return (0, 0.0);
        }
        let level = (octaves.ceil() as usize).min(last);
        if level == last {
            return (last, 0.0);
        }
        let position = octaves - (level as f64 - 1.0);
        let fade = (position - CROSSFADE_START_OCTAVES) / (1.0 - CROSSFADE_START_OCTAVES);
        (level, fade.clamp(0.0, 1.0) as f32)
    }

    fn read(&self, level: usize, frame: usize, phase: f64) -> f32 {
        let Level { size, samples } = &self.levels[level];
        let position = phase * *size as f64;
        let index = (position as usize).min(size - 1);
        let fraction = (position - index as f64) as f32;
        let start = frame * (size + GUARDS) + index;
        let [before, at, after, next] = samples[start..start + 4] else {
            return 0.0;
        };
        let slope_at = 0.5 * (after - before);
        let slope_after = 0.5 * (next - at);
        let step = after - at;
        let cubic = slope_at + slope_after - 2.0 * step;
        let quadratic = 3.0 * step - 2.0 * slope_at - slope_after;
        ((cubic * fraction + quadratic) * fraction + slope_at) * fraction + at
    }

    fn read_blended(&self, level: usize, fade: f32, frame: usize, phase: f64) -> f32 {
        let current = self.read(level, frame, phase);
        if fade > 0.0 {
            current + fade * (self.read(level + 1, frame, phase) - current)
        } else {
            current
        }
    }
}

fn harmonics_at_level(size: usize, level: usize) -> usize {
    size >> (level + 1)
}

fn spectrum(cycle: &[f32]) -> (Vec<f64>, Vec<f64>) {
    let mut re: Vec<f64> = cycle.iter().map(|&x| f64::from(x)).collect();
    let mut im = vec![0.0; cycle.len()];
    fft::transform(&mut re, &mut im, false);
    (re, im)
}

pub struct WavetableOscillator {
    phase: f64,
    increment: f64,
    position: f32,
    cached: Option<(f64, usize, usize, f32)>,
}

impl Default for WavetableOscillator {
    fn default() -> Self {
        Self::new()
    }
}

impl WavetableOscillator {
    pub fn new() -> Self {
        Self {
            phase: 0.0,
            increment: 0.0,
            position: 0.0,
            cached: None,
        }
    }

    pub fn set_frequency(&mut self, frequency_hz: f32, sample_rate_hz: f32) {
        self.increment = super::increment(frequency_hz, sample_rate_hz);
    }

    pub fn set_position(&mut self, position: f32) {
        self.position = if position.is_finite() {
            position.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn reset(&mut self, phase_cycles: f64) {
        self.phase = super::wrap(phase_cycles);
    }

    pub fn process(&mut self, table: &Wavetable) -> f32 {
        let (level, fade) = match self.cached {
            Some((increment, size, level, fade))
                if increment == self.increment && size == table.size =>
            {
                (level, fade)
            }
            _ => {
                let (level, fade) = table.blend_for(self.increment);
                self.cached = Some((self.increment, table.size, level, fade));
                (level, fade)
            }
        };
        let scaled = self.position * (table.frames - 1) as f32;
        let frame = (scaled as usize).min(table.frames - 1);
        let blend = scaled - frame as f32;
        let current = table.read_blended(level, fade, frame, self.phase);
        let output = if blend > 0.0 && frame + 1 < table.frames {
            current + blend * (table.read_blended(level, fade, frame + 1, self.phase) - current)
        } else {
            current
        };
        self.phase = (self.phase + self.increment).rem_euclid(1.0);
        output
    }
}

#[cfg(test)]
#[path = "wavetable_tests.rs"]
mod tests;

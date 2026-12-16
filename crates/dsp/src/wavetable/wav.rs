use super::draw::{FRAME_SIZE, MAX_FRAMES};
use crate::fft;
use crate::oscillator::{MAX_TABLE_SIZE, MIN_TABLE_SIZE, Wavetable};
use std::f64::consts::TAU;

const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavError {
    NotRiff,
    NotWave,
    MissingFormat,
    MissingData,
    Truncated,
    UnsupportedEncoding,
    NonFinite,
    Empty,
    CycleLength,
    TooManyFrames,
}

#[derive(Clone, Copy)]
struct Format {
    encoding: u16,
    channels: usize,
    bits: u16,
}

impl Format {
    fn parse(body: &[u8]) -> Result<Self, WavError> {
        if body.len() < 16 {
            return Err(WavError::Truncated);
        }
        let mut encoding = u16_at(body, 0);
        let channels = usize::from(u16_at(body, 2));
        let block_align = usize::from(u16_at(body, 12));
        let bits = u16_at(body, 14);
        if encoding == EXTENSIBLE {
            if body.len() < 26 {
                return Err(WavError::Truncated);
            }
            encoding = u16_at(body, 24);
        }
        let supported = match encoding {
            PCM => matches!(bits, 8 | 16 | 24 | 32),
            FLOAT => matches!(bits, 32 | 64),
            _ => false,
        };
        if !supported || channels == 0 || block_align != channels * usize::from(bits / 8) {
            return Err(WavError::UnsupportedEncoding);
        }
        Ok(Self {
            encoding,
            channels,
            bits,
        })
    }

    fn sample(self, bytes: &[u8]) -> f64 {
        match (self.encoding, self.bits) {
            (PCM, 8) => (f64::from(bytes[0]) - 128.0) / 128.0,
            (PCM, 16) => f64::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32_768.0,
            (PCM, 24) => {
                f64::from(i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8) / 8_388_608.0
            }
            (PCM, _) => {
                f64::from(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
                    / 2_147_483_648.0
            }
            (_, 32) => f64::from(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            _ => f64::from_le_bytes(std::array::from_fn(|i| bytes[i])),
        }
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
}

fn chunks(bytes: &[u8]) -> Result<(Format, &[u8]), WavError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" {
        return Err(WavError::NotRiff);
    }
    if &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWave);
    }
    let (mut format, mut data) = (None, None);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32_at(bytes, at + 4);
        let body = bytes
            .get(at + 8..at + 8 + size)
            .ok_or(WavError::Truncated)?;
        match &bytes[at..at + 4] {
            b"fmt " => format = Some(Format::parse(body)?),
            b"data" => data = Some(body),
            _ => {}
        }
        at += 8 + size + size % 2;
    }
    let format = format.ok_or(WavError::MissingFormat)?;
    Ok((format, data.ok_or(WavError::MissingData)?))
}

pub fn read_samples(bytes: &[u8]) -> Result<Vec<f32>, WavError> {
    let (format, data) = chunks(bytes)?;
    let width = usize::from(format.bits / 8);
    let samples: Vec<f32> = data
        .chunks_exact(width * format.channels)
        .map(|frame| {
            let sum: f64 = frame.chunks_exact(width).map(|s| format.sample(s)).sum();
            (sum / format.channels as f64) as f32
        })
        .collect();
    if samples.iter().any(|x| !x.is_finite()) {
        return Err(WavError::NonFinite);
    }
    if samples.is_empty() {
        return Err(WavError::Empty);
    }
    Ok(samples)
}

fn infer_cycle(length: usize) -> Option<usize> {
    if length.is_multiple_of(FRAME_SIZE) {
        Some(FRAME_SIZE)
    } else if length.is_power_of_two() && (MIN_TABLE_SIZE..=MAX_TABLE_SIZE).contains(&length) {
        Some(length)
    } else {
        None
    }
}

pub fn cycles_from_samples(
    samples: &[f32],
    cycle_samples: Option<usize>,
) -> Result<Vec<Vec<f32>>, WavError> {
    let cycle = match cycle_samples {
        Some(cycle) => cycle,
        None => infer_cycle(samples.len()).ok_or(WavError::CycleLength)?,
    };
    if !(MIN_TABLE_SIZE..=MAX_TABLE_SIZE).contains(&cycle) || cycle > samples.len() {
        return Err(WavError::CycleLength);
    }
    if samples.len() / cycle > MAX_FRAMES {
        return Err(WavError::TooManyFrames);
    }
    Ok(samples.chunks_exact(cycle).map(resize_cycle).collect())
}

pub fn read_cycles(bytes: &[u8], cycle_samples: Option<usize>) -> Result<Vec<Vec<f32>>, WavError> {
    cycles_from_samples(&read_samples(bytes)?, cycle_samples)
}

pub fn read_table(bytes: &[u8], cycle_samples: Option<usize>) -> Result<Wavetable, WavError> {
    Wavetable::new(&read_cycles(bytes, cycle_samples)?).ok_or(WavError::CycleLength)
}

pub fn resize_cycle(cycle: &[f32]) -> Vec<f32> {
    let length = cycle.len();
    if length == FRAME_SIZE {
        return cycle.to_vec();
    }
    let (spectrum_re, spectrum_im) = spectrum(cycle);
    let (mut re, mut im) = (vec![0.0; FRAME_SIZE], vec![0.0; FRAME_SIZE]);
    let scale = FRAME_SIZE as f64 / length as f64;
    for k in 1..length.min(FRAME_SIZE).div_ceil(2) {
        re[k] = spectrum_re[k] * scale;
        im[k] = spectrum_im[k] * scale;
        re[FRAME_SIZE - k] = re[k];
        im[FRAME_SIZE - k] = -im[k];
    }
    fft::transform(&mut re, &mut im, true);
    re.iter().map(|&x| x as f32).collect()
}

fn spectrum(cycle: &[f32]) -> (Vec<f64>, Vec<f64>) {
    let length = cycle.len();
    if length.is_power_of_two() {
        let mut re: Vec<f64> = cycle.iter().map(|&x| f64::from(x)).collect();
        let mut im = vec![0.0; length];
        fft::transform(&mut re, &mut im, false);
        return (re, im);
    }
    let bins = length.min(FRAME_SIZE) / 2 + 1;
    let (mut re, mut im) = (vec![0.0; bins], vec![0.0; bins]);
    for k in 1..bins {
        for (n, &x) in cycle.iter().enumerate() {
            let angle = TAU * ((k * n) % length) as f64 / length as f64;
            re[k] += f64::from(x) * angle.cos();
            im[k] -= f64::from(x) * angle.sin();
        }
    }
    (re, im)
}

#[cfg(test)]
#[path = "wav_tests.rs"]
mod tests;

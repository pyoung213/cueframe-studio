//! Decoding sound files into the one format the mixer uses: 48 kHz stereo frames.

use cueframe_audio::restore::Restoration;
use cueframe_core::Micros;
use rodio::Source;
use std::path::Path;
use std::sync::OnceLock;

pub const RATE: u32 = 48_000;
/// Waveform resolution: one peak per 10 ms.
pub const PEAKS_PER_SECOND: u32 = 100;

pub type Frame = [f32; 2];

pub struct Pcm {
    pub frames: Vec<Frame>,
    /// Loudest sample in each 10 ms, for drawing.
    pub peaks: Vec<f32>,
    /// Its noise and breaths, once something asked for them.
    restoration: OnceLock<Restoration>,
}

impl std::fmt::Debug for Pcm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pcm({} frames)", self.frames.len())
    }
}

impl Pcm {
    pub fn new(frames: Vec<Frame>) -> Self {
        let step = (RATE / PEAKS_PER_SECOND) as usize;
        let peaks = frames
            .chunks(step)
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|[l, r]| l.abs().max(r.abs()))
                    .fold(0.0, f32::max)
            })
            .collect();
        Self {
            frames,
            peaks,
            restoration: OnceLock::new(),
        }
    }

    /// The noise and breaths in this sound. The first call listens through all of it, about
    /// half a second for each minute and a half, so it belongs off the main thread.
    pub fn restoration(&self) -> &Restoration {
        self.restoration
            .get_or_init(|| Restoration::analyze(&self.frames, RATE as f32))
    }

    /// The same, if that is already done.
    pub fn heard_through(&self) -> Option<&Restoration> {
        self.restoration.get()
    }

    pub fn duration_us(&self) -> Micros {
        self.frames.len() as u64 * 1_000_000 / u64::from(RATE)
    }
}

fn decoder(path: &Path) -> Result<rodio::Decoder<std::io::BufReader<std::fs::File>>, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    rodio::Decoder::try_from(file).map_err(|e| format!("Could not read {}: {e}", path.display()))
}

pub fn voice_sample(path: &Path) -> Result<crate::record::Recording, String> {
    let decoder = decoder(path)?;
    let rate = decoder.sample_rate().get();
    let channels = usize::from(decoder.channels().get());
    let mut samples = Vec::new();
    let mut sum = 0.0;
    for (index, sample) in decoder.enumerate() {
        sum += sample;
        if (index + 1) % channels == 0 {
            samples.push(sum / channels as f32);
            sum = 0.0;
        }
    }
    if samples.is_empty() {
        return Err("The file contains no audio frames.".into());
    }
    Ok(crate::record::Recording { samples, rate })
}

pub fn decode(path: &Path) -> Result<Pcm, String> {
    let decoder = decoder(path)?;
    let channels = usize::from(decoder.channels().get());
    let rate = decoder.sample_rate().get();
    let samples: Vec<f32> = decoder.collect();
    let frames: Vec<Frame> = samples
        .chunks_exact(channels)
        .map(|f| {
            if channels == 1 {
                [f[0], f[0]]
            } else {
                [f[0], f[1]]
            }
        })
        .collect();
    if frames.is_empty() {
        return Err(format!("{} has no sound in it.", path.display()));
    }
    Ok(Pcm::new(resample(&frames, rate)))
}

/// Linear resampling to [`RATE`]. Good enough for timeline playback of speech and music.
fn resample(frames: &[Frame], rate: u32) -> Vec<Frame> {
    if rate == RATE {
        return frames.to_vec();
    }
    let ratio = f64::from(rate) / f64::from(RATE);
    let len = (frames.len() as f64 / ratio) as usize;
    (0..len)
        .map(|i| {
            let at = i as f64 * ratio;
            let index = at as usize;
            let t = (at - index as f64) as f32;
            let a = frames[index];
            let b = frames.get(index + 1).copied().unwrap_or(a);
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_the_length_in_time() {
        let one_second_at_24k = vec![[0.5, -0.5]; 24_000];
        let out = resample(&one_second_at_24k, 24_000);
        assert_eq!(out.len(), 48_000);
        assert!((out[1000][0] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn peaks_are_per_ten_milliseconds() {
        let mut frames = vec![[0.0, 0.0]; 960];
        frames[500] = [0.0, -0.8];
        let pcm = Pcm::new(frames);
        assert_eq!(pcm.peaks, vec![0.0, 0.8]);
        assert_eq!(pcm.duration_us(), 20_000);
    }
}

//! Recording from the default microphone: mixed to mono at the device's rate, on its own thread,
//! and stopped at a limit: [`LIMIT`] for a cloning sample, [`TAKE_LIMIT`] for a timeline take.

use rodio::microphone::MicrophoneBuilder;
use rodio::{DeviceTrait, Source, cpal::traits::HostTrait};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

/// Cloning wants 5 to 30 seconds of speech.
pub const SHORTEST: Duration = Duration::from_secs(5);
pub const LIMIT: Duration = Duration::from_secs(30);
/// A take recorded onto the timeline may run this long.
pub const TAKE_LIMIT: Duration = Duration::from_mins(30);
/// Below this peak (about −54 dBFS) the take is silence: usually no microphone permission.
const SILENT: f32 = 0.002;

#[derive(Default)]
struct Shared {
    samples: Vec<f32>,
    rate: u32,
    /// Peak of the latest 50 ms, for the level meter.
    level: f32,
    failed: bool,
}

/// A recording in progress. Dropping it stops the microphone.
pub struct Recorder {
    pub device: String,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

/// A finished recording.
#[derive(Debug)]
pub struct Recording {
    pub samples: Vec<f32>,
    pub rate: u32,
}

impl Recorder {
    /// Records a cloning sample, stopping at [`LIMIT`].
    pub fn start() -> Result<Self, String> {
        Self::start_for(LIMIT)
    }

    pub fn start_for(limit: Duration) -> Result<Self, String> {
        let device = rodio::cpal::default_host()
            .default_input_device()
            .and_then(|input| input.description().ok())
            .map_or_else(
                || "Default microphone".to_owned(),
                |description| description.name().to_owned(),
            );
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (opened, open_result) = mpsc::channel();
        let thread = {
            let (stop, shared) = (stop.clone(), shared.clone());
            std::thread::spawn(move || capture(&stop, &shared, &opened, limit))
        };
        match open_result.recv() {
            Ok(Ok(())) => Ok(Self {
                device,
                stop,
                shared,
                thread: Some(thread),
            }),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("The microphone could not be opened.".into()),
        }
    }

    pub fn elapsed(&self) -> Duration {
        let shared = lock(&self.shared);
        duration(shared.samples.len(), shared.rate)
    }

    pub fn level(&self) -> f32 {
        lock(&self.shared).level
    }

    /// Whether recording has stopped on its own: at the limit, or because the device failed.
    pub fn stopped(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn finish(mut self) -> Result<Recording, String> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let mut shared = lock(&self.shared);
        if shared.failed && shared.samples.is_empty() {
            return Err("The microphone stopped working.".into());
        }
        Ok(Recording {
            samples: std::mem::take(&mut shared.samples),
            rate: shared.rate,
        })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn lock(shared: &Mutex<Shared>) -> std::sync::MutexGuard<'_, Shared> {
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn duration(samples: usize, rate: u32) -> Duration {
    if rate == 0 {
        Duration::ZERO
    } else {
        Duration::from_secs_f64(samples as f64 / f64::from(rate))
    }
}

/// Runs on the recording thread until stopped, full, or the device fails.
fn capture(
    stop: &AtomicBool,
    shared: &Mutex<Shared>,
    opened: &mpsc::Sender<Result<(), String>>,
    limit: Duration,
) {
    let microphone = MicrophoneBuilder::new()
        .default_device()
        .map_err(|e| format!("No microphone found: {e}"))
        .and_then(|b| {
            b.default_config()
                .map_err(|e| format!("The microphone has no usable setting: {e}"))
        })
        .and_then(|b| {
            b.open_stream()
                .map_err(|e| format!("Could not open the microphone: {e}"))
        });
    let microphone = match microphone {
        Ok(microphone) => microphone,
        Err(error) => {
            let _ = opened.send(Err(error));
            return;
        }
    };
    let channels = usize::from(microphone.channels().get());
    let rate = microphone.sample_rate().get();
    let limit = (rate as usize) * limit.as_secs() as usize;
    lock(shared).rate = rate;
    let _ = opened.send(Ok(()));

    let block_len = (rate as usize / 20).max(1);
    let mut block = Vec::with_capacity(block_len);
    let mut frame = 0.0;
    let mut in_frame = 0;
    let mut samples = microphone;
    loop {
        let Some(sample) = samples.next() else {
            lock(shared).failed = true;
            return;
        };
        frame += sample;
        in_frame += 1;
        if in_frame < channels {
            continue;
        }
        block.push(frame / channels as f32);
        (frame, in_frame) = (0.0, 0);
        if block.len() < block_len {
            continue;
        }
        let mut shared = lock(shared);
        shared.level = peak(&block);
        let room = limit.saturating_sub(shared.samples.len());
        shared.samples.extend(block.drain(..).take(room));
        if shared.samples.len() >= limit || stop.load(Ordering::Relaxed) {
            return;
        }
    }
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |p, s| p.max(s.abs()))
}

impl Recording {
    pub fn selected(&self, range: std::ops::Range<usize>) -> Self {
        Self {
            samples: self.samples[range].to_vec(),
            rate: self.rate,
        }
    }

    /// Why this take can't make a voice, if it can't.
    pub fn problem(&self) -> Option<String> {
        self.range_problem(0..self.samples.len())
    }

    pub fn range_problem(&self, range: std::ops::Range<usize>) -> Option<String> {
        let samples = &self.samples[range];
        let length = duration(samples.len(), self.rate);
        if length < SHORTEST {
            Some("Select at least 5 seconds of speech.".into())
        } else if length > LIMIT {
            Some("Select at most 30 seconds of speech.".into())
        } else if peak(samples) < SILENT {
            Some("Only silence detected. Check the input or select another passage.".into())
        } else if samples
            .iter()
            .any(|value| !value.is_finite() || value.abs() >= 0.99997)
        {
            Some("Selection clips. Trim the loud peaks or record at a lower level.".into())
        } else {
            None
        }
    }

    /// Writes 16-bit mono WAV, which every engine and transcription service reads.
    pub fn write_wav(&self, path: &Path) -> Result<(), String> {
        std::fs::write(path, self.wav_bytes()?)
            .map_err(|e| format!("Could not save the recording: {e}"))
    }

    /// The take as 16-bit mono WAV bytes.
    pub fn wav_bytes(&self) -> Result<Vec<u8>, String> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let failed = |e: hound::Error| format!("Could not save the recording: {e}");
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut bytes, spec).map_err(failed)?;
        for sample in &self.samples {
            writer
                .write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
                .map_err(failed)?;
        }
        writer.finalize().map_err(failed)?;
        Ok(bytes.into_inner())
    }

    pub fn duration(&self) -> Duration {
        duration(self.samples.len(), self.rate)
    }

    /// Why this timeline take can't be placed, if it can't. A take with no sound is almost
    /// always a microphone that the system has not let Cueframe use.
    pub fn take_problem(&self) -> Option<String> {
        if self.duration() < Duration::from_micros(cueframe_core::MIN_CLIP_US) {
            Some("Nothing was recorded.".into())
        } else if peak(&self.samples) < SILENT {
            Some(
                "Only silence was recorded. Check the input and that Cueframe may use the microphone."
                    .into(),
            )
        } else {
            None
        }
    }

    /// A gentle cleanup for spoken takes: removes DC offset and rumble below about 80 Hz, trims
    /// silence at the ends (keeping a short breath of room), and raises the level so the peak sits
    /// at −1 dBFS, by at most +12 dB and never lower than it was. The original is untouched.
    pub fn cleaned(&self) -> Self {
        if self.samples.is_empty() || self.rate == 0 {
            return self.selected(0..self.samples.len());
        }
        // One-pole high-pass at 80 Hz; it also removes any DC offset.
        let rc = 1.0 / (2.0 * std::f32::consts::PI * 80.0);
        let dt = 1.0 / self.rate as f32;
        let alpha = rc / (rc + dt);
        let mut filtered = Vec::with_capacity(self.samples.len());
        let (mut previous_in, mut previous_out) = (self.samples[0], 0.0);
        for &sample in &self.samples {
            let out = alpha * (previous_out + sample - previous_in);
            filtered.push(out);
            (previous_in, previous_out) = (sample, out);
        }
        let loud = peak(&filtered);
        let gate = (loud * 0.05).max(SILENT);
        let pad = self.rate as usize * 150 / 1000;
        let first = filtered.iter().position(|s| s.abs() >= gate);
        let last = filtered.iter().rposition(|s| s.abs() >= gate);
        let (Some(first), Some(last)) = (first, last) else {
            return Self {
                samples: filtered,
                rate: self.rate,
            };
        };
        let range = first.saturating_sub(pad)..(last + pad + 1).min(filtered.len());
        let target = 10f32.powf(-1.0 / 20.0);
        let gain = if loud > 0.0 {
            (target / loud).clamp(1.0, 4.0)
        } else {
            1.0
        };
        Self {
            samples: filtered[range].iter().map(|s| s * gain).collect(),
            rate: self.rate,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32, amplitude: f32) -> Recording {
        let rate = 16_000;
        let samples = (0..(seconds * rate as f32) as usize)
            .map(|i| amplitude * (i as f32 * 0.05).sin())
            .collect();
        Recording { samples, rate }
    }

    #[test]
    fn a_take_must_be_long_enough_and_not_silent() {
        assert!(tone(6.0, 0.3).problem().is_none());
        assert!(tone(3.0, 0.3).problem().unwrap().contains("at least 5"));
        assert!(tone(10.0, 0.0001).problem().unwrap().contains("silence"));
    }

    #[test]
    fn a_silent_or_empty_take_cannot_be_placed() {
        assert!(tone(1.0, 0.3).take_problem().is_none());
        assert!(
            tone(1.0, 0.0)
                .take_problem()
                .unwrap()
                .contains("microphone")
        );
        assert!(tone(0.0, 0.3).take_problem().unwrap().contains("Nothing"));
    }

    #[test]
    fn cleanup_trims_quiet_ends_removes_offset_and_raises_the_level() {
        let rate = 16_000;
        let speech = tone(1.0, 0.2);
        let mut samples = vec![0.1; rate];
        samples.extend(speech.samples.iter().map(|s| s + 0.1));
        samples.extend(vec![0.1; rate]);
        let take = Recording {
            samples,
            rate: 16_000,
        };
        let cleaned = take.cleaned();
        // About one second of speech plus 150 ms of room either side.
        let seconds = cleaned.duration().as_secs_f32();
        assert!((1.2..1.4).contains(&seconds), "{seconds}");
        let mean = cleaned.samples.iter().sum::<f32>() / cleaned.samples.len() as f32;
        assert!(mean.abs() < 0.01, "offset removed: {mean}");
        let loudest = peak(&cleaned.samples);
        assert!(
            (0.5..=0.9).contains(&loudest),
            "raised, not clipped: {loudest}"
        );
        assert_eq!(
            take.samples.len(),
            2 * rate + speech.samples.len(),
            "original kept"
        );
    }

    #[test]
    fn the_wav_keeps_rate_length_and_level() {
        let take = tone(1.0, 0.5);
        let path = std::env::temp_dir().join(format!("cueframe-test-{}.wav", uuid::Uuid::new_v4()));
        take.write_wav(&path).unwrap();
        let mut reader = hound::WavReader::open(&path).unwrap();
        let spec = reader.spec();
        let read: Vec<i16> = reader.samples::<i16>().map(Result::unwrap).collect();
        std::fs::remove_file(&path).unwrap();
        assert_eq!((spec.channels, spec.sample_rate), (1, 16_000));
        assert_eq!(read.len(), take.samples.len());
        let loudest = read.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((f32::from(loudest) / 32767.0 - 0.5).abs() < 0.01);
    }
}

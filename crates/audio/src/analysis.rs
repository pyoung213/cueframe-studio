//! Offline measurement of rendered sound: integrated loudness (ITU-R BS.1770 K-weighting with
//! the EBU R 128 gates), sample peak, clipped stretches and pauses. It reads finished frames and
//! never runs on the playback path, so it may allocate.

use crate::Frame;
use serde::Serialize;

/// Samples at or above this magnitude count as clipped (about −0.01 dBFS).
pub const CLIP_LEVEL: f32 = 0.9989;
/// A 10 ms window quieter than this RMS is silent.
pub const SILENCE_DBFS: f32 = -50.0;
/// Silences at least this long are reported as pauses.
pub const MIN_PAUSE_US: u64 = 300_000;

/// A stretch of time, microseconds from the start of what was measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub start_us: u64,
    pub end_us: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub duration_us: u64,
    /// Integrated loudness in LUFS; `None` when everything is below the absolute gate.
    pub integrated_lufs: Option<f32>,
    /// The loudest sample in dBFS; `None` for digital silence.
    pub peak_dbfs: Option<f32>,
    /// Runs of clipped samples, joined when less than 10 ms apart.
    pub clipping: Vec<Span>,
    /// Silences of at least [`MIN_PAUSE_US`].
    pub pauses: Vec<Span>,
}

/// A biquad in direct form I.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        Self {
            b: b.map(|v| v / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    fn run(&mut self, input: f64) -> f64 {
        let out = self.b[0] * input + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [input, self.x[0]];
        self.y = [out, self.y[0]];
        out
    }
}

/// The two BS.1770 K-weighting stages for `rate`: a +4 dB shelf above about 1.5 kHz and a
/// high-pass at about 38 Hz.
fn k_weighting(rate: f64) -> [Biquad; 2] {
    let shelf = {
        let gain = 10f64.powf(4.0 / 40.0);
        let w = 2.0 * std::f64::consts::PI * 1_681.97 / rate;
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * 0.7072));
        let root = 2.0 * gain.sqrt() * alpha;
        Biquad::new(
            [
                gain * ((gain + 1.0) + (gain - 1.0) * cos + root),
                -2.0 * gain * ((gain - 1.0) + (gain + 1.0) * cos),
                gain * ((gain + 1.0) + (gain - 1.0) * cos - root),
            ],
            [
                (gain + 1.0) - (gain - 1.0) * cos + root,
                2.0 * ((gain - 1.0) - (gain + 1.0) * cos),
                (gain + 1.0) - (gain - 1.0) * cos - root,
            ],
        )
    };
    let high_pass = {
        let w = 2.0 * std::f64::consts::PI * 38.135 / rate;
        let (cos, alpha) = (w.cos(), w.sin() / (2.0 * 0.5003));
        Biquad::new(
            [
                f64::midpoint(1.0, cos),
                -(1.0 + cos),
                f64::midpoint(1.0, cos),
            ],
            [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
        )
    };
    [shelf, high_pass]
}

fn micros(frames: usize, rate: u32) -> u64 {
    (frames as u128 * 1_000_000 / u128::from(rate.max(1))) as u64
}

fn db(power: f64) -> f32 {
    (10.0 * power.log10()) as f32
}

/// Integrated loudness: 400 ms blocks every 100 ms, gated at −70 LUFS and then 10 LU below the
/// mean of the blocks that passed.
fn integrated(frames: &[Frame], rate: u32) -> Option<f32> {
    let mut filters = [k_weighting(f64::from(rate)), k_weighting(f64::from(rate))];
    let step = (rate / 10).max(1) as usize;
    // Sum of both channels' squared, weighted samples for each 100 ms step.
    let mut steps = Vec::with_capacity(frames.len() / step + 1);
    for chunk in frames.chunks(step) {
        let mut sum = 0.0;
        for frame in chunk {
            for (channel, filter) in filters.iter_mut().enumerate() {
                let weighted = filter
                    .iter_mut()
                    .fold(f64::from(frame[channel]), |s, f| f.run(s));
                sum += weighted * weighted;
            }
        }
        steps.push((sum, chunk.len()));
    }
    let blocks: Vec<f64> = steps
        .windows(4)
        .map(|w| {
            let (sum, count) = w.iter().fold((0.0, 0), |(s, n), (a, b)| (s + a, n + b));
            sum / count.max(1) as f64
        })
        .collect();
    let loudness = |power: f64| -0.691 + 10.0 * power.log10();
    let absolute: Vec<f64> = blocks
        .into_iter()
        .filter(|p| loudness(*p) > -70.0)
        .collect();
    if absolute.is_empty() {
        return None;
    }
    let mean = absolute.iter().sum::<f64>() / absolute.len() as f64;
    let relative: Vec<f64> = absolute
        .into_iter()
        .filter(|p| loudness(*p) > loudness(mean) - 10.0)
        .collect();
    let gated = relative.iter().sum::<f64>() / relative.len().max(1) as f64;
    Some(loudness(gated) as f32)
}

/// Joins `(start, end)` frame runs closer than `gap` frames and converts them to time.
fn spans(runs: Vec<(usize, usize)>, gap: usize, rate: u32) -> Vec<Span> {
    let mut joined: Vec<(usize, usize)> = Vec::new();
    for (start, end) in runs {
        match joined.last_mut() {
            Some(last) if start <= last.1 + gap => last.1 = end,
            _ => joined.push((start, end)),
        }
    }
    joined
        .into_iter()
        .map(|(start, end)| Span {
            start_us: micros(start, rate),
            end_us: micros(end, rate),
        })
        .collect()
}

/// Measures stereo `frames` at `rate`.
pub fn analyze(frames: &[Frame], rate: u32) -> Report {
    let peak = frames
        .iter()
        .flat_map(|f| f.iter())
        .fold(0f32, |p, s| p.max(s.abs()));
    let mut clipped = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        if frame.iter().any(|s| s.abs() >= CLIP_LEVEL) {
            match clipped.last_mut() {
                Some((_, end)) if *end == i => *end = i + 1,
                _ => clipped.push((i, i + 1)),
            }
        }
    }
    let window = (rate / 100).max(1) as usize;
    let quiet = 10f64.powf(f64::from(SILENCE_DBFS) / 10.0);
    let mut silent = Vec::new();
    for (index, chunk) in frames.chunks(window).enumerate() {
        let power = chunk
            .iter()
            .map(|[l, r]| f64::midpoint(f64::from(*l).powi(2), f64::from(*r).powi(2)))
            .sum::<f64>()
            / chunk.len() as f64;
        if power < quiet {
            let start = index * window;
            match silent.last_mut() {
                Some((_, end)) if *end == start => *end = start + chunk.len(),
                _ => silent.push((start, start + chunk.len())),
            }
        }
    }
    let pauses = spans(silent, 0, rate)
        .into_iter()
        .filter(|s| s.end_us - s.start_us >= MIN_PAUSE_US)
        .collect();
    Report {
        duration_us: micros(frames.len(), rate),
        integrated_lufs: integrated(frames, rate),
        peak_dbfs: (peak > 0.0).then(|| db(f64::from(peak) * f64::from(peak))),
        clipping: spans(clipped, window, rate),
        pauses,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(seconds: f32, hz: f32, amplitude: f32) -> Vec<Frame> {
        (0..(seconds * RATE as f32) as usize)
            .map(|i| {
                let s = amplitude * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
                [s, s]
            })
            .collect()
    }

    fn silence(seconds: f32) -> Vec<Frame> {
        vec![[0.0; 2]; (seconds * RATE as f32) as usize]
    }

    #[test]
    fn a_tone_reads_its_level_in_lufs_and_dbfs() {
        // A stereo 997 Hz sine peaking at −20 dBFS: each channel's mean square is −23 dB, the
        // two channels sum to −20 dB, and K-weighting near 1 kHz cancels the −0.691 offset.
        let tone = sine(5.0, 997.0, 0.1);
        let report = analyze(&tone, RATE);
        let lufs = report.integrated_lufs.unwrap();
        assert!((lufs - -20.0).abs() < 0.3, "{lufs}");
        assert!((report.peak_dbfs.unwrap() - -20.0).abs() < 0.01);
        assert_eq!(report.clipping, vec![]);
        assert_eq!(report.pauses, vec![]);
    }

    #[test]
    fn pauses_and_clipping_are_found_with_their_times() {
        let mut frames = sine(1.0, 440.0, 0.3);
        frames.extend(silence(0.5));
        frames.extend(sine(0.2, 440.0, 0.3));
        frames.extend(silence(0.1));
        frames.extend(
            sine(0.5, 440.0, 1.5)
                .iter()
                .map(|[l, r]| [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]),
        );
        let report = analyze(&frames, RATE);
        // The half-second gap is a pause; the 100 ms one is too short to report.
        assert_eq!(
            report.pauses,
            vec![Span {
                start_us: 1_000_000,
                end_us: 1_500_000
            }]
        );
        // The overdriven tail clips on every peak; nearby runs join into one stretch.
        assert_eq!(report.clipping.len(), 1);
        let clip = report.clipping[0];
        assert!(
            clip.start_us >= 1_800_000 && clip.start_us < 1_810_000,
            "{clip:?}"
        );
        assert!(
            clip.end_us > 2_280_000 && clip.end_us <= 2_300_000,
            "{clip:?}"
        );
        assert!(report.peak_dbfs.unwrap() > -0.01);
    }

    #[test]
    fn silence_and_nothing_still_give_a_valid_report() {
        for frames in [silence(2.0), Vec::new()] {
            let report = analyze(&frames, RATE);
            assert_eq!(report.integrated_lufs, None);
            assert_eq!(report.peak_dbfs, None);
            assert_eq!(report.clipping, vec![]);
            let expected = usize::from(!frames.is_empty());
            assert_eq!(report.pauses.len(), expected);
            assert!(serde_json::to_string(&report).is_ok());
        }
    }
}

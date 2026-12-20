//! Steady room noise and breaths in a recording, found once from its whole sound.
//!
//! [`Restoration::analyze`] is the heavy part and runs off the audio thread. It keeps the noise
//! itself, frame by frame, and where the breaths are; the recording is never changed. Playing
//! subtracts a share of that noise and turns the breaths down, so a strength can change while it
//! plays, nothing allocates, and zero gives back the recording exactly.
//!
//! It errs towards leaving sound in. Noise that changes, music under a voice and breaths that run
//! into a word stay.

use crate::Frame;
use dsp::fft::{transform_with, twiddles};

const WINDOW: usize = 1024;
const HOP: usize = 256;
/// The most that is taken out of noise and of a breath: 18 and 20 dB.
const NOISE_FLOOR: f32 = 0.126;
const BREATH_FLOOR: f32 = 0.1;
/// Quieter than this is digital silence, not a room.
const SILENCE_DB: f32 = -90.0;

/// Strengths from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Amounts {
    pub noise: f32,
    pub breaths: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Restoration {
    /// The noise to take out at full strength, interleaved. Empty when there is none to take.
    noise: Vec<f32>,
    channels: usize,
    /// How much of a breath each hop is, 0 to 1. Empty when there are none.
    breath: Vec<f32>,
    /// Power of the speech, of the speech with the noise taken from it, and both together.
    speech: [f64; 3],
    /// The room's level, when a steady noise was found.
    pub noise_db: Option<f32>,
    pub breaths: usize,
}

fn db(power: f32) -> f32 {
    10.0 * (power + 1e-12).log10()
}

struct Levels {
    /// One per hop, in dBFS.
    each: Vec<f32>,
    quiet: f32,
    loud: f32,
}

impl Levels {
    fn of(frames: &[Frame]) -> Self {
        let each: Vec<f32> = (0..=frames.len() / HOP)
            .map(|hop| {
                let middle = hop * HOP;
                let end = (middle + WINDOW / 2).min(frames.len());
                let piece = &frames[middle.saturating_sub(WINDOW / 2).min(end)..end];
                let power: f32 = piece.iter().map(|[l, r]| l * l + r * r).sum();
                db(power / (2 * piece.len().max(1)) as f32)
            })
            .collect();
        let mut sorted = each.clone();
        sorted.sort_by(f32::total_cmp);
        let at = |part: f32| sorted[((sorted.len() - 1) as f32 * part) as usize];
        Self {
            quiet: at(0.15),
            loud: at(0.95),
            each,
        }
    }

    /// The hops that hold only the room, or none when no steady floor shows.
    fn room(&self) -> Vec<usize> {
        let mut sorted = self.each.clone();
        sorted.sort_by(f32::total_cmp);
        let at = |part: f32| sorted[((sorted.len() - 1) as f32 * part) as usize];
        // A floor of silence, or one that wanders, is not a room.
        if at(0.05) <= SILENCE_DB || self.quiet - at(0.02) > 6.0 {
            return Vec::new();
        }
        let only_room = at(0.95) - at(0.05) < 6.0;
        if !only_room && self.loud - self.quiet < 12.0 {
            return Vec::new();
        }
        let limit = if only_room { f32::MAX } else { self.quiet };
        let hops = self.each.iter().enumerate();
        hops.filter(|(_, level)| **level <= limit)
            .map(|(hop, _)| hop)
            .collect()
    }
}

/// Windowed spectra. Left and right travel as the two halves of one complex signal.
struct Spectra {
    window: Vec<f64>,
    twiddles: Vec<(f64, f64)>,
    re: Vec<f64>,
    im: Vec<f64>,
}

impl Spectra {
    fn new() -> Self {
        let turn = std::f64::consts::PI / WINDOW as f64;
        Self {
            // A sine, applied before and after: together a Hann window.
            window: (0..WINDOW)
                .map(|i| ((i as f64 + 0.5) * turn).sin())
                .collect(),
            twiddles: twiddles(WINDOW),
            re: vec![0.0; WINDOW],
            im: vec![0.0; WINDOW],
        }
    }

    /// Transforms the window centred on a hop.
    fn read(&mut self, frames: &[Frame], hop: usize) {
        for i in 0..WINDOW {
            let at = (hop * HOP + i).checked_sub(WINDOW / 2);
            let [l, r] = at
                .and_then(|at| frames.get(at))
                .copied()
                .unwrap_or([0.0; 2]);
            self.re[i] = f64::from(l) * self.window[i];
            self.im[i] = f64::from(r) * self.window[i];
        }
        transform_with(&mut self.re, &mut self.im, false, &self.twiddles);
    }

    /// Power in a bin, of both channels.
    fn power(&self, bin: usize) -> f32 {
        let mirror = (WINDOW - bin) % WINDOW;
        let of = |i: usize| self.re[i] * self.re[i] + self.im[i] * self.im[i];
        (of(bin).midpoint(of(mirror))) as f32
    }
}

const BINS: usize = WINDOW / 2 + 1;

/// How even a spectrum is from 100 Hz to 8 kHz: near 0 for a tone, 0.1 and up for noise.
fn flatness(power: &[f32], rate: f32) -> f32 {
    let bin = |hz: f32| ((hz * WINDOW as f32 / rate) as usize).clamp(1, BINS - 1);
    let part = &power[bin(100.0)..=bin(8_000.0)];
    let mean = part.iter().sum::<f32>() / part.len() as f32;
    let log = part.iter().map(|p| (p + 1e-20).ln()).sum::<f32>() / part.len() as f32;
    log.exp() / (mean + 1e-20)
}

impl Restoration {
    /// Finds the noise and breaths in a recording. One it can't read gets nothing taken out.
    pub fn analyze(frames: &[Frame], rate: f32) -> Self {
        let mut found = Self::default();
        let readable = frames.iter().flatten().all(|v| v.is_finite());
        if !readable || (frames.len() as f32) < rate / 2.0 {
            return found;
        }
        let levels = Levels::of(frames);
        if levels.loud <= SILENCE_DB {
            return found;
        }
        let mut spectra = Spectra::new();
        let room = levels.room();
        let mut profile = vec![0.0_f32; BINS];
        for hop in &room {
            spectra.read(frames, *hop);
            for (bin, sum) in profile.iter_mut().enumerate() {
                *sum += spectra.power(bin) / room.len() as f32;
            }
        }
        let only_room = room.len() == levels.each.len();
        if room.is_empty() || (only_room && flatness(&profile, rate) < 0.05) {
            // A held note or a hum by itself is the sound, not noise under it.
            profile.clear();
        } else {
            found.noise_db = Some(levels.quiet);
        }
        let features = found.take_noise(frames, rate, &profile, &mut spectra);
        if !only_room {
            found.find_breaths(frames, rate, &levels, &features);
        }
        found.weigh_speech(frames, &levels);
        found
    }

    /// Keeps what a smoothed spectral gate takes out, and returns each hop's share of highs.
    fn take_noise(
        &mut self,
        frames: &[Frame],
        rate: f32,
        profile: &[f32],
        spectra: &mut Spectra,
    ) -> Vec<f32> {
        let hops = frames.len() / HOP + 1;
        let high = (5_500.0 * WINDOW as f32 / rate) as usize;
        let mut shares = Vec::with_capacity(hops);
        self.channels = if frames.iter().all(|[l, r]| l.to_bits() == r.to_bits()) {
            1
        } else {
            2
        };
        if !profile.is_empty() {
            self.noise = vec![0.0; frames.len() * self.channels];
        }
        // Gains of the hop before the one written, that one and the one after.
        let mut gains = [(); 3].map(|()| vec![NOISE_FLOOR; BINS]);
        let mut before = vec![1.0_f32; BINS];
        let mut waiting = (vec![0.0; WINDOW], vec![0.0; WINDOW]);
        for hop in 0..=hops {
            spectra.read(frames, hop);
            let power = |bins: std::ops::Range<usize>| bins.map(|b| spectra.power(b)).sum::<f32>();
            if hop < hops {
                shares.push(power(high.min(BINS)..BINS) / (power(1..BINS) + 1e-12));
            }
            if profile.is_empty() {
                continue;
            }
            gains.rotate_left(1);
            for bin in 0..BINS {
                // Ephraim and Malah's decision-directed estimate: it follows speech at once and
                // noise slowly, so what is left of the noise does not twitter.
                let ratio = spectra.power(bin) / (1.5 * profile[bin] + 1e-20);
                let clean = 0.98 * before[bin] + 0.02 * (ratio - 1.0).max(0.0);
                let gain = clean / (1.0 + clean);
                before[bin] = gain * gain * ratio;
                gains[2][bin] = gain.max(NOISE_FLOOR);
            }
            if let Some(hop) = hop.checked_sub(1) {
                // The widest of the three lets a word's first sound through before it is loud.
                let gain = |bin: usize| gains.iter().fold(0.0_f32, |most, g| most.max(g[bin]));
                let (mut re, mut im) = waiting;
                for i in 0..WINDOW {
                    let taken = f64::from(1.0 - gain(i.min(WINDOW - i)));
                    re[i] *= taken;
                    im[i] *= taken;
                }
                transform_with(&mut re, &mut im, true, &spectra.twiddles);
                self.write(hop, &spectra.window, &re, &im);
                waiting = (re, im);
            }
            waiting.0.copy_from_slice(&spectra.re);
            waiting.1.copy_from_slice(&spectra.im);
        }
        shares
    }

    fn write(&mut self, hop: usize, window: &[f64], re: &[f64], im: &[f64]) {
        let channels = self.channels;
        for i in 0..WINDOW {
            let Some(at) = (hop * HOP + i).checked_sub(WINDOW / 2) else {
                continue;
            };
            // Four Hann windows overlap, adding up to 2.
            let part = window[i] / 2.0;
            for (channel, value) in [re[i], im[i]].into_iter().take(channels).enumerate() {
                if let Some(sum) = self.noise.get_mut(at * channels + channel) {
                    *sum += (value * part) as f32;
                }
            }
        }
    }

    /// A breath is unvoiced, well under the voice, over the room, long for a consonant, without a
    /// hiss, and alone: with quiet on both sides.
    fn find_breaths(&mut self, frames: &[Frame], rate: f32, levels: &Levels, shares: &[f32]) {
        let floor = levels.quiet.max(-80.0) + 5.0;
        let range = floor.max(levels.loud - 40.0)..levels.loud - 10.0;
        let hops_in = |seconds: f32| (seconds * rate / HOP as f32) as usize;
        let mut breath = vec![0.0_f32; levels.each.len()];
        let mut hop = 0;
        while hop < levels.each.len() {
            if levels.each[hop] <= range.start {
                hop += 1;
                continue;
            }
            // Everything from one quiet moment to the next.
            let start = hop;
            while hop < levels.each.len() && levels.each[hop] > range.start {
                hop += 1;
            }
            let region = start..hop;
            let mean = |values: &[f32]| values.iter().sum::<f32>() / values.len() as f32;
            let long = (hops_in(0.12)..=hops_in(1.2)).contains(&region.len());
            if !long
                || levels.each[region.clone()]
                    .iter()
                    .any(|level| *level >= range.end)
                || mean(&shares[region.clone()]) > 0.6
                || voicing(frames, rate, &region) > 0.6
            {
                continue;
            }
            self.breaths += 1;
            for (hop, amount) in breath.iter_mut().enumerate() {
                // Down and back up over the quiet around it.
                let outside =
                    region.start.saturating_sub(hop) + (hop + 1).saturating_sub(region.end);
                *amount = amount.max(1.0 - outside as f32 / 4.0);
            }
        }
        if self.breaths > 0 {
            self.breath = breath;
        }
    }

    fn weigh_speech(&mut self, frames: &[Frame], levels: &Levels) {
        for (index, frame) in frames.iter().enumerate() {
            if levels.each[index / HOP] < levels.loud - 20.0 {
                continue;
            }
            for (channel, value) in frame.iter().enumerate() {
                let noise = f64::from(self.noise_at(index, channel));
                let value = f64::from(*value);
                self.speech[0] += value * value;
                self.speech[1] += value * noise;
                self.speech[2] += noise * noise;
            }
        }
    }

    fn noise_at(&self, index: usize, channel: usize) -> f32 {
        let at = index * self.channels + channel.min(self.channels.saturating_sub(1));
        self.noise.get(at).copied().unwrap_or(0.0)
    }

    /// The recording's frame at `index` with the noise and breaths taken down.
    pub fn apply(&self, index: usize, mut frame: Frame, amounts: Amounts) -> Frame {
        if amounts.noise > 0.0 && !self.noise.is_empty() {
            for (channel, value) in frame.iter_mut().enumerate() {
                *value -= amounts.noise * self.noise_at(index, channel);
            }
        }
        if amounts.breaths > 0.0 && !self.breath.is_empty() {
            let (hop, part) = (index / HOP, (index % HOP) as f32 / HOP as f32);
            let at = |hop: usize| self.breath.get(hop).copied().unwrap_or(0.0);
            let breath = at(hop) + (at(hop + 1) - at(hop)) * part;
            let gain = 1.0 - amounts.breaths * (1.0 - BREATH_FLOOR) * breath;
            frame = frame.map(|value| value * gain);
        }
        frame
    }

    /// The speech's power as recorded, and at a noise strength. Their ratio matches the levels
    /// of the two for a fair comparison.
    pub fn speech(&self, noise: f32) -> [f64; 2] {
        let [whole, shared, taken] = self.speech;
        let noise = f64::from(noise);
        let left = whole - 2.0 * noise * shared + noise * noise * taken;
        [whole, left.max(0.0)]
    }
}

/// How strongly a stretch repeats at a voice's pitch, from 0 to 1, averaged over it.
fn voicing(frames: &[Frame], rate: f32, hops: &std::ops::Range<usize>) -> f32 {
    const EVERY: usize = 4;
    let low: Vec<f32> = frames[hops.start * HOP..(hops.end * HOP).min(frames.len())]
        .as_chunks::<EVERY>()
        .0
        .iter()
        .map(|chunk| chunk.iter().map(|[l, r]| l + r).sum())
        .collect();
    let rate = rate / EVERY as f32;
    let length = (rate * 0.04) as usize;
    let lags = (rate / 400.0) as usize..=(rate / 70.0) as usize;
    let mut strongest = Vec::new();
    for piece in low.windows(length + lags.end()).step_by(length / 2) {
        let now = &piece[..length];
        let most = lags.clone().map(|lag| {
            let then = &piece[lag..lag + length];
            let product = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
            product(now, then) / (product(now, now) * product(then, then)).sqrt().max(1e-12)
        });
        strongest.push(most.fold(0.0, f32::max));
    }
    if strongest.is_empty() {
        // Too short to tell, so it stays.
        return 1.0;
    }
    strongest.iter().sum::<f32>() / strongest.len() as f32
}

#[cfg(test)]
#[path = "restore_tests.rs"]
mod tests;

//! On-device transcription with Whisper on candle, in pure Rust: the words heard in a recording,
//! each timed against the audio. Audio is read in 30-second windows. Each window is decoded
//! greedily, falling back to sampling at rising temperatures when the text repeats itself or the
//! model is unsure, then its words are timed by dynamic time warping over the decoder's
//! cross-attention, as `OpenAI`'s `word_timestamps` does. A window that runs past its end gives back
//! its last word, which the next window starts from.
//!
//! Missing model files and cancellation are errors; nothing here writes anything.

mod model;
mod timing;

use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config};
use std::path::Path;
use tokenizers::Tokenizer;

pub use timing::{dtw, median_filter, resample};

/// The files a model folder needs, as Hugging Face's `openai/whisper-*` repositories name them.
pub const FILES: [&str; 4] = [
    "config.json",
    "tokenizer.json",
    "model.safetensors",
    "generation_config.json",
];

/// Tokens the decoder writes per 30-second window at most.
const MAX_TOKENS: usize = 224;
/// Encoder frames per second of audio (20 ms each).
const FRAMES_PER_SECOND: f64 = 50.0;
/// Mel frames per second of audio (10 ms each).
const MEL_PER_SECOND: usize = 100;
/// A window this sure it holds no speech is silence whatever the decoder makes of it.
const SURELY_NO_SPEECH: f64 = 0.8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Model files that are not in the folder.
    Missing(Vec<String>),
    /// The caller stopped it.
    Canceled,
    /// The model does not know this language.
    Language(String),
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(files) => write!(
                f,
                "The speech recognition model is not installed (missing {}).",
                files.join(", ")
            ),
            Self::Canceled => f.write_str("Transcription was canceled."),
            Self::Language(language) => write!(
                f,
                "The speech recognition model does not know the language \"{language}\"."
            ),
            Self::Failed(reason) => write!(f, "Transcription failed: {reason}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<candle_core::Error> for Error {
    fn from(error: candle_core::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// One word as heard, with its time in the audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub start_us: u64,
    pub end_us: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    /// The language the model listened for, given or detected; `None` for English-only models.
    pub language: Option<String>,
    pub words: Vec<Word>,
}

impl Transcript {
    /// The words as written: spaced, or run together in a language written without spaces.
    pub fn text(&self) -> String {
        let gap = if spaced(self.language.as_deref()) {
            " "
        } else {
            ""
        };
        self.words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(gap)
    }
}

/// The model files `dir` lacks.
pub fn missing(dir: &Path) -> Vec<String> {
    FILES
        .iter()
        .filter(|file| !dir.join(file).is_file())
        .map(|file| (*file).to_owned())
        .collect()
}

/// Languages that are not written with spaces between words: each character group is a word.
const UNSPACED: [&str; 6] = ["zh", "ja", "th", "lo", "my", "yue"];

/// Whether `language` puts spaces between words; English-only models give `None`.
pub fn spaced(language: Option<&str>) -> bool {
    !language.is_some_and(|code| UNSPACED.contains(&code))
}

pub struct Model {
    whisper: model::Whisper,
    config: Config,
    tokenizer: Tokenizer,
    filters: Vec<f32>,
    device: Device,
    /// (decoder layer, head) pairs whose cross-attention follows the audio.
    heads: Vec<(usize, usize)>,
    sot: u32,
    eot: u32,
    transcribe: u32,
    no_timestamps: u32,
    no_speech: Option<u32>,
    /// Language codes and their tokens; empty for English-only models.
    languages: Vec<(String, u32)>,
    /// Tokens never written as text.
    suppress: Vec<u32>,
    /// Tokens not allowed first: a lone space and the end of text.
    blank: Vec<u32>,
}

impl Model {
    /// Loads a model folder holding [`FILES`], on the CPU.
    pub fn load(dir: &Path) -> Result<Self, Error> {
        let missing = missing(dir);
        if !missing.is_empty() {
            return Err(Error::Missing(missing));
        }
        let read = |file: &str| {
            std::fs::read(dir.join(file)).map_err(|e| Error::Failed(format!("{file}: {e}")))
        };
        let json = |file: &str| -> Result<serde_json::Value, Error> {
            serde_json::from_slice(&read(file)?).map_err(|e| Error::Failed(format!("{file}: {e}")))
        };
        let config: Config = serde_json::from_value(json("config.json")?)
            .map_err(|e| Error::Failed(format!("config.json: {e}")))?;
        let generation = json("generation_config.json")?;
        let tokenizer = Tokenizer::from_bytes(read("tokenizer.json")?)
            .map_err(|e| Error::Failed(format!("tokenizer.json: {e}")))?;
        let device = Device::Cpu;
        let vb =
            VarBuilder::from_buffered_safetensors(read("model.safetensors")?, m::DTYPE, &device)?;
        let whisper = model::Whisper::load(&vb, &config)?;

        let token = |name: &str| {
            tokenizer
                .token_to_id(name)
                .ok_or_else(|| Error::Failed(format!("the tokenizer has no {name}")))
        };
        let (sot, eot) = (token(m::SOT_TOKEN)?, token(m::EOT_TOKEN)?);
        let (transcribe, no_timestamps) =
            (token(m::TRANSCRIBE_TOKEN)?, token(m::NO_TIMESTAMPS_TOKEN)?);
        let no_speech = m::NO_SPEECH_TOKENS
            .iter()
            .find_map(|name| tokenizer.token_to_id(name));
        let mut languages: Vec<(String, u32)> = Vec::new();
        if generation["is_multilingual"].as_bool().unwrap_or(true) {
            languages = tokenizer
                .get_vocab(true)
                .into_iter()
                .filter_map(|(name, id)| {
                    let code = name.strip_prefix("<|")?.strip_suffix("|>")?;
                    ((2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase()))
                        .then(|| (code.to_owned(), id))
                })
                .collect();
            languages.sort_by_key(|(_, id)| *id);
        }
        let heads = generation["alignment_heads"]
            .as_array()
            .map(|pairs| {
                pairs
                    .iter()
                    .filter_map(|p| Some((p[0].as_u64()? as usize, p[1].as_u64()? as usize)))
                    .collect::<Vec<_>>()
            })
            .filter(|heads| !heads.is_empty())
            .unwrap_or_else(|| {
                // Without a list, every head of the later half of the decoder, as OpenAI does.
                (config.decoder_layers / 2..config.decoder_layers)
                    .flat_map(|layer| {
                        (0..config.decoder_attention_heads).map(move |head| (layer, head))
                    })
                    .collect()
            });
        let mut suppress = config.suppress_tokens.clone();
        suppress.extend(eot + 1..config.vocab_size as u32);
        let mut blank = tokenizer
            .encode(" ", false)
            .map(|e| e.get_ids().to_vec())
            .unwrap_or_default();
        blank.push(eot);
        Ok(Self {
            filters: mel_filters(config.num_mel_bins),
            whisper,
            tokenizer,
            device,
            heads,
            sot,
            eot,
            transcribe,
            no_timestamps,
            no_speech,
            languages,
            suppress,
            blank,
            config,
        })
    }

    /// Whether the model hears languages other than English.
    pub fn multilingual(&self) -> bool {
        !self.languages.is_empty()
    }

    /// The words in `audio`, 16 kHz mono, in `language` (a code such as "es" or "pt-BR"; `None`
    /// detects it from the first 30 seconds). `keep_going` hears the fraction done between steps
    /// and stops the work by returning `false`.
    pub fn transcribe(
        &mut self,
        audio: &[f32],
        language: Option<&str>,
        keep_going: &mut dyn FnMut(f64) -> bool,
    ) -> Result<Transcript, Error> {
        let content = audio.len() * MEL_PER_SECOND / m::SAMPLE_RATE;
        let mut padded = audio.to_vec();
        padded.extend(std::iter::repeat_n(0.0, m::N_SAMPLES));
        let mel = m::audio::pcm_to_mel(&self.config, &padded, &self.filters);
        let frames = mel.len() / self.config.num_mel_bins;
        let mel = Tensor::from_vec(mel, (1, self.config.num_mel_bins, frames), &self.device)?;

        let mut language = self.language_token(language)?;
        let mut words = Vec::new();
        let mut seek = 0;
        while seek < content {
            let done = seek as f64 / content as f64;
            if !keep_going(done) {
                return Err(Error::Canceled);
            }
            let window = (content - seek).min(m::N_FRAMES);
            let features = self
                .whisper
                .encoder
                .forward(&mel.narrow(2, seek, m::N_FRAMES)?)?;
            if language.is_none() && self.multilingual() {
                language = Some(self.detect(&features)?);
            }
            let mut sot = vec![self.sot];
            if let Some((_, token)) = &language {
                sot.extend([*token, self.transcribe]);
            }
            let decoded = self.decode_with_fallback(&features, &sot, &mut || keep_going(done))?;
            let (decoded, trusted) = decoded;
            // OpenAI's rule, and a stricter one: silence, tones and noise score far higher than
            // speech, and often decode confidently into "you" or "bye".
            let silent = decoded.no_speech > SURELY_NO_SPEECH
                || (decoded.no_speech > m::NO_SPEECH_THRESHOLD
                    && decoded.avg_logprob < m::LOGPROB_THRESHOLD);
            let mut heard = if silent || !trusted || decoded.text.is_empty() {
                Vec::new()
            } else {
                let spaced = spaced(language.as_ref().map(|(code, _)| code.as_str()));
                self.time_words(&features, &sot, &decoded.text, window, spaced)?
            };
            let per_frame = m::SAMPLE_RATE / MEL_PER_SECOND;
            let span = &audio[seek * per_frame..((seek + window) * per_frame).min(audio.len())];
            timing::start_at_sound(&mut heard, timing::sound_begins(span));
            let offset = seek as f64 / MEL_PER_SECOND as f64;
            let next = timing::next_seek(seek, window, content, &mut heard);
            words.extend(heard.into_iter().map(|(text, start, end)| {
                let micros = |s: f64| ((offset + s) * 1e6).round() as u64;
                Word {
                    text,
                    start_us: micros(start),
                    end_us: micros(end.max(start)),
                }
            }));
            seek = next;
        }
        keep_going(1.0);
        Ok(Transcript {
            language: language.map(|(code, _)| code),
            words,
        })
    }

    /// The token for `language`; `None` to detect it, or for English-only models given English.
    fn language_token(&self, language: Option<&str>) -> Result<Option<(String, u32)>, Error> {
        let Some(asked) = language else {
            return Ok(None);
        };
        let primary = asked
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if !self.multilingual() {
            return if primary == "en" {
                Ok(None)
            } else {
                Err(Error::Language(asked.to_owned()))
            };
        }
        self.languages
            .iter()
            .find(|(code, _)| *code == primary)
            .cloned()
            .map(Some)
            .ok_or_else(|| Error::Language(asked.to_owned()))
    }

    /// The most likely language of the window, from the token after start-of-transcript.
    fn detect(&mut self, features: &Tensor) -> Result<(String, u32), Error> {
        let input = Tensor::new(&[self.sot], &self.device)?.unsqueeze(0)?;
        let ys = self
            .whisper
            .decoder
            .forward(&input, features, true, false)?;
        let logits = self.logits_at(&ys, 0)?;
        self.languages
            .iter()
            .max_by(|a, b| logits[a.1 as usize].total_cmp(&logits[b.1 as usize]))
            .cloned()
            .ok_or_else(|| Error::Failed("no languages to detect".into()))
    }

    fn logits_at(&self, ys: &Tensor, at: usize) -> Result<Vec<f32>, Error> {
        Ok(self
            .whisper
            .decoder
            .final_linear(&ys.i((..1, at..=at))?)?
            .i(0)?
            .i(0)?
            .to_vec1()?)
    }

    /// Decodes greedily, then at rising temperatures while the text repeats itself or the model is
    /// unsure, unless the window is silence. Also says whether the result is worth keeping: not
    /// when every temperature still repeated or stayed unsure.
    fn decode_with_fallback(
        &mut self,
        features: &Tensor,
        sot: &[u32],
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<(Decoded, bool), Error> {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut last = None;
        for temperature in m::TEMPERATURES {
            let decoded = self.decode(features, sot, temperature, &mut seed, keep_going)?;
            let text = self
                .tokenizer
                .decode(&decoded.text, true)
                .map_err(|e| Error::Failed(e.to_string()))?;
            let repeats = compression_ratio(&text) > m::COMPRESSION_RATIO_THRESHOLD;
            let unsure = decoded.avg_logprob < m::LOGPROB_THRESHOLD;
            let silent = decoded.no_speech > m::NO_SPEECH_THRESHOLD;
            if silent || !(repeats || unsure) {
                return Ok((decoded, true));
            }
            last = Some(decoded);
        }
        last.map(|decoded| (decoded, false))
            .ok_or_else(|| Error::Failed("nothing was decoded".into()))
    }

    fn decode(
        &mut self,
        features: &Tensor,
        sot: &[u32],
        temperature: f64,
        seed: &mut u64,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<Decoded, Error> {
        let mut tokens: Vec<u32> = sot.iter().copied().chain([self.no_timestamps]).collect();
        let prompt = tokens.len();
        let (mut sum_logprob, mut no_speech) = (0.0, 0.0);
        for step in 0..MAX_TOKENS {
            if !keep_going() {
                return Err(Error::Canceled);
            }
            let input = Tensor::new(tokens.as_slice(), &self.device)?.unsqueeze(0)?;
            let ys = self
                .whisper
                .decoder
                .forward(&input, features, step == 0, false)?;
            if step == 0
                && let Some(token) = self.no_speech
            {
                no_speech = f64::from(softmax(&self.logits_at(&ys, 0)?)[token as usize]);
            }
            let mut logits = self.logits_at(&ys, tokens.len() - 1)?;
            let first: &[u32] = if step == 0 { &self.blank } else { &[] };
            for &id in self.suppress.iter().chain(first) {
                if let Some(logit) = logits.get_mut(id as usize) {
                    *logit = f32::NEG_INFINITY;
                }
            }
            let next = if temperature > 0.0 {
                sample(&logits, temperature as f32, seed)
            } else {
                argmax(&logits)
            };
            sum_logprob += f64::from(log_softmax_at(&logits, next));
            if next == self.eot as usize {
                break;
            }
            tokens.push(next as u32);
        }
        let text = tokens.split_off(prompt);
        Ok(Decoded {
            avg_logprob: sum_logprob / (text.len() + 1) as f64,
            text,
            no_speech,
        })
    }

    /// Times each word of `text` within the window by dynamic time warping over the alignment
    /// heads' cross-attention: (word, start, end) in seconds from the window's start.
    fn time_words(
        &mut self,
        features: &Tensor,
        sot: &[u32],
        text: &[u32],
        window: usize,
        spaced: bool,
    ) -> Result<Vec<(String, f64, f64)>, Error> {
        let tokens: Vec<u32> = sot
            .iter()
            .copied()
            .chain([self.no_timestamps])
            .chain(text.iter().copied())
            .chain([self.eot])
            .collect();
        let input = Tensor::new(tokens.as_slice(), &self.device)?.unsqueeze(0)?;
        self.whisper.decoder.forward(&input, features, true, true)?;
        let frames = window.div_ceil(2).max(1);
        let rows = tokens.len();
        let mut matrix = vec![vec![0f32; frames]; rows];
        let share = 1.0 / self.heads.len() as f32;
        for &(layer, head) in &self.heads {
            let Some(weights) = self.whisper.decoder.cross_attention(layer) else {
                continue;
            };
            let weights: Vec<Vec<f32>> = weights.i((0, head))?.narrow(1, 0, frames)?.to_vec2()?;
            let weights = median_filter(&timing::standardize(weights), 7);
            for (row, values) in matrix.iter_mut().zip(weights) {
                for (cell, value) in row.iter_mut().zip(values) {
                    *cell += value * share;
                }
            }
        }
        // Rows from no-timestamps to the last text token: each predicts the next token.
        let cost: Vec<Vec<f32>> = matrix[sot.len()..rows - 1]
            .iter()
            .map(|row| row.iter().map(|v| -v).collect())
            .collect();
        let path = dtw(&cost);
        let starts = timing::jump_times(&path, cost.len(), FRAMES_PER_SECOND);
        let pieces = timing::pieces(text, |ids| {
            self.tokenizer.decode(ids, false).unwrap_or_default()
        });
        Ok(timing::words(&pieces, &starts, spaced))
    }
}

struct Decoded {
    text: Vec<u32>,
    avg_logprob: f64,
    no_speech: f64,
}

fn argmax(logits: &[f32]) -> usize {
    logits
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(i, _)| i)
}

fn softmax(logits: &[f32]) -> Vec<f32> {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let exp: Vec<f32> = logits.iter().map(|l| (l - max).exp()).collect();
    let sum: f32 = exp.iter().sum();
    exp.into_iter().map(|e| e / sum).collect()
}

fn log_softmax_at(logits: &[f32], at: usize) -> f32 {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|l| (l - max).exp()).sum();
    logits[at] - max - sum.ln()
}

/// Draws a token from the logits at `temperature`, with a xorshift generator, so decoding is
/// repeatable for the same audio.
fn sample(logits: &[f32], temperature: f32, seed: &mut u64) -> usize {
    let scaled: Vec<f32> = logits.iter().map(|l| l / temperature).collect();
    let probs = softmax(&scaled);
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    let mut target = (*seed >> 40) as f32 / (1u64 << 24) as f32;
    for (i, p) in probs.iter().enumerate() {
        target -= p;
        if target <= 0.0 {
            return i;
        }
    }
    argmax(logits)
}

/// How much smaller zlib makes the text: high for text that repeats itself.
pub fn compression_ratio(text: &str) -> f64 {
    use std::io::Write;
    if text.is_empty() {
        return 0.0;
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let compressed = encoder
        .write_all(text.as_bytes())
        .and_then(|()| encoder.finish())
        .map_or(1, |bytes| bytes.len());
    text.len() as f64 / compressed.max(1) as f64
}

/// Slaney-style mel filters as librosa makes them for Whisper (`n_fft` 400, 16 kHz),
/// `[mels][201]`.
fn mel_filters(mels: usize) -> Vec<f32> {
    let (rate, n_fft) = (m::SAMPLE_RATE as f64, m::N_FFT);
    let bins = n_fft / 2 + 1;
    let hz_to_mel = |f: f64| {
        if f < 1000.0 {
            3.0 * f / 200.0
        } else {
            15.0 + 27.0 * (f / 1000.0).ln() / 6.4f64.ln()
        }
    };
    let mel_to_hz = |m: f64| {
        if m < 15.0 {
            200.0 * m / 3.0
        } else {
            1000.0 * (6.4f64.ln() * (m - 15.0) / 27.0).exp()
        }
    };
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(rate / 2.0));
    let points: Vec<f64> = (0..mels + 2)
        .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (mels + 1) as f64))
        .collect();
    let mut out = vec![0f32; mels * bins];
    for i in 0..mels {
        let (low, centre, high) = (points[i], points[i + 1], points[i + 2]);
        let norm = 2.0 / (high - low);
        for bin in 0..bins {
            let hz = bin as f64 * rate / n_fft as f64;
            let weight = ((hz - low) / (centre - low))
                .min((high - hz) / (high - centre))
                .max(0.0);
            out[i * bins + bin] = (weight * norm) as f32;
        }
    }
    out
}

#[cfg(test)]
mod tests;

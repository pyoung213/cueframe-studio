//! Transcribes 16 kHz mono WAVs with candle's Whisper, greedy, no timestamps, and prints one JSON
//! line per file: text, seconds of audio, seconds to load and to transcribe.
use std::time::Instant;

use candle_core::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config, audio, model::Whisper};
use tokenizers::Tokenizer;

/// Slaney-style mel filters as librosa makes them (`n_fft` 400, 16 kHz), `[mels][201]`.
fn mel_filters(mels: usize) -> Vec<f32> {
    let (sr, n_fft) = (16_000.0f64, 400usize);
    let bins = n_fft / 2 + 1;
    let hz_to_mel = |f: f64| {
        if f < 1000.0 { 3.0 * f / 200.0 } else { 15.0 + 27.0 * (f / 1000.0).ln() / 6.4f64.ln() }
    };
    let mel_to_hz = |m: f64| {
        if m < 15.0 { 200.0 * m / 3.0 } else { 1000.0 * (6.4f64.ln() * (m - 15.0) / 27.0).exp() }
    };
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(sr / 2.0));
    let points: Vec<f64> = (0..mels + 2).map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (mels + 1) as f64)).collect();
    let mut out = vec![0f32; mels * bins];
    for i in 0..mels {
        let (a, b, c) = (points[i], points[i + 1], points[i + 2]);
        let norm = 2.0 / (c - a);
        for k in 0..bins {
            let f = k as f64 * sr / n_fft as f64;
            let w = ((f - a) / (b - a)).min((c - f) / (c - b)).max(0.0);
            out[i * bins + k] = (w * norm) as f32;
        }
    }
    out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("model dir"));
    let device = match args.next().as_deref() {
        Some("metal") => Device::new_metal(0)?,
        _ => Device::Cpu,
    };
    let language = args.next().filter(|l| l != "-");
    let files: Vec<String> = args.collect();

    let started = Instant::now();
    let config: Config = serde_json::from_slice(&std::fs::read(dir.join("config.json"))?)?;
    let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| e.to_string())?;
    let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], m::DTYPE, &device)? };
    let mut model = Whisper::load(&vb, config.clone())?;
    let filters = mel_filters(config.num_mel_bins);
    let token = |t: &str| tokenizer.token_to_id(t).ok_or(format!("no token {t}"));
    let mut prompt = vec![token(m::SOT_TOKEN)?];
    if let Some(language) = &language {
        prompt.push(token(&format!("<|{language}|>"))?);
    }
    prompt.extend([token(m::TRANSCRIBE_TOKEN)?, token(m::NO_TIMESTAMPS_TOKEN)?]);
    let eot = token(m::EOT_TOKEN)?;
    let load_s = started.elapsed().as_secs_f64();

    for file in files {
        let reader = hound::WavReader::open(&file)?;
        let spec = reader.spec();
        assert_eq!((spec.sample_rate, spec.channels), (16_000, 1), "{file}");
        let pcm: Vec<f32> = reader.into_samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
        let started = Instant::now();
        let mel = audio::pcm_to_mel(&config, &pcm, &filters);
        let frames = mel.len() / config.num_mel_bins;
        let mel = Tensor::from_vec(mel, (1, config.num_mel_bins, frames), &device)?;
        let mel = mel.narrow(2, 0, frames.min(m::N_FRAMES))?;
        let features = model.encoder.forward(&mel, true)?;
        let mut tokens = prompt.clone();
        for i in 0..224 {
            let input = Tensor::new(tokens.as_slice(), &device)?.unsqueeze(0)?;
            let ys = model.decoder.forward(&input, &features, i == 0)?;
            let (_, len, _) = ys.dims3()?;
            let logits = model.decoder.final_linear(&ys.i((..1, len - 1..))?)?.i(0)?.i(0)?;
            let next = logits.argmax(0)?.to_scalar::<u32>()?;
            if next == eot {
                break;
            }
            tokens.push(next);
        }
        let text = tokenizer.decode(&tokens[prompt.len()..], true).map_err(|e| e.to_string())?;
        let line = serde_json::json!({
            "file": file,
            "text": text.trim(),
            "audio_s": pcm.len() as f64 / 16_000.0,
            "load_s": load_s,
            "transcribe_s": started.elapsed().as_secs_f64(),
        });
        println!("{line}");
    }
    Ok(())
}

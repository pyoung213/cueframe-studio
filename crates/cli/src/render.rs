//! Joins synthesized takes and gaps into one narration file, shifting pitch per take.

use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

/// Fade at each take's edges so joins never click.
const EDGE_FADE_MS: f32 = 5.0;
const MAX_TAKES: usize = 500;

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Piece {
    Take {
        wav: PathBuf,
        #[serde(default)]
        pitch_semitones: f32,
    },
    Silence {
        silence_ms: u32,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pieces: Vec<Piece>,
    out: PathBuf,
}

pub fn read_mono(path: &PathBuf) -> Result<(Vec<f32>, u32), String> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let spec = reader.spec();
    let channels = usize::from(spec.channels.max(1));
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect::<Result<_, _>>()
        }
    }
    .map_err(|e| format!("Could not decode {}: {e}", path.display()))?;
    let mono = samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    Ok((mono, spec.sample_rate))
}

fn fade_edges(samples: &mut [f32], sample_rate: u32) {
    let fade = ((EDGE_FADE_MS / 1000.0 * sample_rate as f32) as usize).min(samples.len() / 2);
    for i in 0..fade {
        let gain = i as f32 / fade as f32;
        samples[i] *= gain;
        let last = samples.len() - 1 - i;
        samples[last] *= gain;
    }
}

pub fn run(request: Request) -> Result<Value, String> {
    if request.pieces.len() > MAX_TAKES {
        return Err("A narration holds up to 500 takes.".into());
    }
    let mut takes = Vec::new();
    let mut sample_rate = None;
    for piece in &request.pieces {
        if let Piece::Take {
            wav,
            pitch_semitones,
        } = piece
        {
            let (mut audio, rate) = read_mono(wav)?;
            if *sample_rate.get_or_insert(rate) != rate {
                return Err("Every take must have the same sample rate.".into());
            }
            if *pitch_semitones != 0.0 {
                audio = cueframe_audio::pitch::shift(&audio, rate as f32, *pitch_semitones)
                    .map_err(|e| e.to_string())?;
            }
            fade_edges(&mut audio, rate);
            takes.push(audio);
        }
    }
    let sample_rate = sample_rate.ok_or("A narration needs at least one spoken take.")?;
    let mut output = Vec::new();
    let mut takes = takes.into_iter();
    for piece in &request.pieces {
        match piece {
            Piece::Take { .. } => output.extend(takes.next().expect("one decoded take per piece")),
            Piece::Silence { silence_ms } => {
                if *silence_ms > 10_000 {
                    return Err("A gap lasts at most 10 seconds.".into());
                }
                output.resize(
                    output.len() + (*silence_ms as usize * sample_rate as usize / 1000),
                    0.0,
                );
            }
        }
    }
    write_mono(&request.out, &output, sample_rate)?;
    Ok(
        json!({ "duration_s": output.len() as f64 / f64::from(sample_rate), "sample_rate": sample_rate }),
    )
}

/// Writes float32 mono, the format every command here produces.
pub fn write_mono(path: &PathBuf, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)
        .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    for sample in samples {
        writer.write_sample(*sample).map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())
}

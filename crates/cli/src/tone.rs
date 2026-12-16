//! Runs a voice file through the hidden chain behind a track's tone knobs.

use crate::render::{read_mono, write_mono};
use cueframe_audio::{Chain, tone::voice_chain};
use cueframe_core::Tone;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    input: PathBuf,
    out: PathBuf,
    tone: Tone,
}

pub fn run(request: Request) -> Result<Value, String> {
    let spec = voice_chain(&request.tone).map_err(|e| e.to_string())?;
    let (audio, sample_rate) = read_mono(&request.input)?;
    if audio.is_empty() {
        return Err(format!("{} has no audio.", request.input.display()));
    }
    let mut chain = Chain::new(&spec, sample_rate as f32).map_err(|e| e.to_string())?;
    let frames: Vec<[f32; 2]> = audio.iter().map(|&s| [s, s]).collect();
    let toned: Vec<f32> = chain
        .render(&frames)
        .into_iter()
        .map(|[left, _]| left)
        .collect();
    write_mono(&request.out, &toned, sample_rate)?;
    Ok(
        json!({ "duration_s": toned.len() as f64 / f64::from(sample_rate), "sample_rate": sample_rate }),
    )
}

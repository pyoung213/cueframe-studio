//! `cueframe`: the studio's rules for other processes. The voice engine calls it.
//!
//! Each command reads one JSON object on stdin and writes one JSON object on stdout.
//! Failures exit with status 1 and a JSON `{"error": "..."}` on stdout.

use cueframe_core::Performance;
use cueframe_core::performance::{Abilities, Cue, Style};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::process::ExitCode;

mod mcp;
mod render;
mod tone;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    FromText(String),
    StyleRange {
        start: usize,
        end: usize,
        style: Style,
    },
    InsertCue {
        at: usize,
        cue: Cue,
    },
    RemoveCue {
        index: usize,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditRequest {
    #[serde(default)]
    performance: Option<Performance>,
    edit: Edit,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompileRequest {
    performance: Performance,
    abilities: Abilities,
}

/// Checks a tone, or gives the voice default when there is none.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToneRequest {
    #[serde(default)]
    tone: Option<cueframe_core::Tone>,
}

fn run(command: &str, input: &str) -> Result<Value, String> {
    let parse_error = |e: serde_json::Error| format!("Bad request: {e}");
    match command {
        "performance-edit" => {
            let request: EditRequest = serde_json::from_str(input).map_err(parse_error)?;
            let mut performance = request.performance.unwrap_or_default();
            match request.edit {
                Edit::FromText(text) => {
                    performance = Performance::from_text(&text);
                    performance.validate()
                }
                Edit::StyleRange { start, end, style } => {
                    performance.style_range(start, end, style)
                }
                Edit::InsertCue { at, cue } => performance.insert_cue(at, cue),
                Edit::RemoveCue { index } => performance.remove_cue(index),
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({ "performance": performance, "text": performance.plain_text() }))
        }
        "performance-compile" => {
            let request: CompileRequest = serde_json::from_str(input).map_err(parse_error)?;
            let compiled = request
                .performance
                .compile(&request.abilities)
                .map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(compiled).map_err(|e| e.to_string())?)
        }
        "narration-render" => render::run(serde_json::from_str(input).map_err(parse_error)?),
        "tone" => {
            let request: ToneRequest = serde_json::from_str(input).map_err(parse_error)?;
            let tone = request.tone.unwrap_or(cueframe_core::Tone::VOICE);
            tone.validate().map_err(|e| e.to_string())?;
            // f32 → JSON widens to f64 noise (0.2 → 0.2000000029…); print the f32's own digits.
            let clean = |v: f32| v.to_string().parse::<f64>().unwrap_or(f64::from(v));
            Ok(json!({ "tone": {
                "warmth": clean(tone.warmth),
                "clarity": clean(tone.clarity),
                "air": clean(tone.air),
                "evenness": clean(tone.evenness),
            } }))
        }
        "tone-render" => tone::run(serde_json::from_str(input).map_err(parse_error)?),
        other => Err(format!(
            "Unknown command {other:?}. Use performance-edit, performance-compile, narration-render, tone, tone-render or mcp."
        )),
    }
}

fn main() -> ExitCode {
    let command = std::env::args().nth(1).unwrap_or_default();
    if command == "mcp" {
        return match mcp::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{error}");
                ExitCode::FAILURE
            }
        };
    }
    let mut input = String::new();
    let result = std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|e| format!("Could not read the request: {e}"))
        .and_then(|_| run(&command, &input));
    match result {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!("{}", json!({ "error": error }));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;

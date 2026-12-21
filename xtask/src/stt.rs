//! `cargo x stt-check`: on-device transcription against the reference passages in
//! `fixtures/speech`. Speaks each with macOS `say`, joins the English ones twice over into a
//! recording longer than one 30-second window, transcribes everything with `cueframe-stt`, and
//! fails on too many wrong words, a wrongly detected language, or words timed out of place.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{command, root, run};

const MODEL: &str = "whisper-base";
const MODEL_FILES: [&str; 4] = [
    "config.json",
    "tokenizer.json",
    "model.safetensors",
    "generation_config.json",
];
const RATE: usize = 48_000;
const PAUSE_S: f64 = 1.5;

struct Passage {
    id: String,
    language: String,
    voice: String,
    text: String,
}

pub fn check(model: Option<PathBuf>) -> Result<()> {
    if !cfg!(target_os = "macos") {
        bail!("The reference passages are spoken with macOS `say`; run this on a Mac.");
    }
    let work = root().join("target/stt-check");
    std::fs::create_dir_all(&work)?;
    let model = match model {
        Some(dir) => dir,
        None => download(&work.join(MODEL))?,
    };
    let passages = read_passages()?;
    let mut english = Vec::new();
    for passage in &passages {
        let file = work.join(format!("{}.wav", passage.id));
        run(command(
            "say",
            &[
                "-v",
                &passage.voice,
                "-o",
                &file.to_string_lossy(),
                "--file-format=WAVE",
                "--data-format=LEI16@48000",
                &passage.text,
            ],
        ))?;
        if passage.language == "en" {
            english.push(read_wav(&file)?);
        }
    }
    // A pause, then every English passage twice over with a pause after each: longer than two
    // windows, and the first word comes after silence, as in a take that starts quietly.
    let mut long = vec![0; (PAUSE_S * RATE as f64) as usize];
    let mut starts = Vec::new();
    for samples in english.iter().chain(&english) {
        starts.push(long.len() as f64 / RATE as f64);
        long.extend_from_slice(samples);
        long.extend(std::iter::repeat_n(0, (PAUSE_S * RATE as f64) as usize));
    }
    let long_file = work.join("long.wav");
    write_wav(&long_file, &long)?;

    let mut failures = Vec::new();
    let mut languages: Vec<&str> = passages.iter().map(|p| p.language.as_str()).collect();
    languages.dedup();
    for language in languages {
        let chosen: Vec<&Passage> = passages.iter().filter(|p| p.language == language).collect();
        let files: Vec<PathBuf> = chosen
            .iter()
            .map(|p| work.join(format!("{}.wav", p.id)))
            .collect();
        for asked in [language, "-"] {
            for (passage, heard) in chosen.iter().zip(transcribe(&model, asked, &files)?) {
                let label = format!("{} ({}, asked {asked})", passage.id, passage.language);
                report(&label, &passage.text, &heard, &mut failures);
                if heard["language"].as_str() != Some(language) {
                    failures.push(format!("{label}: heard as {}", heard["language"]));
                }
            }
        }
    }
    let reference: Vec<&str> = passages
        .iter()
        .filter(|p| p.language == "en")
        .map(|p| p.text.as_str())
        .collect();
    let reference = [reference.clone(), reference].concat().join(" ");
    let heard = transcribe(&model, "en", &[long_file])?.remove(0);
    report("joined, 30 s windows", &reference, &heard, &mut failures);
    let words = heard["words"].as_array().cloned().unwrap_or_default();
    for (index, start) in starts.iter().enumerate() {
        let found = words.iter().any(|w| {
            let at = w["start_us"].as_f64().unwrap_or(-1.0) / 1e6;
            (start - 0.1..=start + 0.6).contains(&at)
        });
        if !found {
            failures.push(format!(
                "joined: no word starts passage {} at {start:.2} s",
                index + 1
            ));
        }
    }
    nothing_heard(&model, &work, &mut failures)?;
    if failures.is_empty() {
        println!("All passages heard and timed within limits.");
        Ok(())
    } else {
        bail!("{}", failures.join("\n"))
    }
}

/// Silence and hiss have no words in them; Whisper tends to invent "you" or digits.
fn nothing_heard(model: &Path, work: &Path, failures: &mut Vec<String>) -> Result<()> {
    let (silence, noise) = (work.join("silence.wav"), work.join("noise.wav"));
    write_wav(&silence, &vec![0; 3 * RATE])?;
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let hiss: Vec<i16> = (0..3 * RATE)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 48) as i16) / 20
        })
        .collect();
    write_wav(&noise, &hiss)?;
    for heard in transcribe(model, "-", &[silence, noise])? {
        let file = heard["file"].as_str().unwrap_or("").to_owned();
        let text = heard["text"].as_str().unwrap_or("");
        println!("{file}: {text:?}");
        if !text.is_empty() {
            failures.push(format!("{file}: heard {text:?} where nothing was said"));
        }
    }
    Ok(())
}

/// Prints one result line and notes what is out of bounds: word error rate over 5% for English or
/// 25% otherwise, or words that run backwards or past the end of the audio.
fn report(label: &str, reference: &str, heard: &Value, failures: &mut Vec<String>) {
    let text = heard["text"].as_str().unwrap_or("");
    let rate = word_error_rate(reference, text);
    let audio = heard["audio_s"].as_f64().unwrap_or(0.0);
    let seconds = heard["transcribe_s"].as_f64().unwrap_or(0.0);
    println!(
        "{label}: WER {:.1}%, {audio:.1} s in {seconds:.1} s (×{:.2})\n    {text}",
        rate * 100.0,
        seconds / audio.max(0.001)
    );
    let limit = if heard["language"] == "en" {
        0.05
    } else {
        0.25
    };
    if rate > limit {
        failures.push(format!(
            "{label}: WER {:.1}% over {:.0}%",
            rate * 100.0,
            limit * 100.0
        ));
    }
    let mut last = 0.0;
    for word in heard["words"].as_array().into_iter().flatten() {
        let (start, end) = (
            word["start_us"].as_f64().unwrap_or(0.0) / 1e6,
            word["end_us"].as_f64().unwrap_or(0.0) / 1e6,
        );
        if start < last || end < start || end > audio + 0.1 {
            failures.push(format!("{label}: {word} is out of order or past the end"));
            break;
        }
        last = start;
    }
}

/// Edit distance between the two texts' words over the reference's length, ignoring case and
/// punctuation.
fn word_error_rate(reference: &str, heard: &str) -> f64 {
    let words = |text: &str| -> Vec<String> {
        text.split_whitespace()
            .map(|w| {
                w.chars()
                    .filter(|c| c.is_alphanumeric() || *c == '\'')
                    .flat_map(char::to_lowercase)
                    .collect::<String>()
            })
            .filter(|w| !w.is_empty())
            .collect()
    };
    let (want, got) = (words(reference), words(heard));
    let mut row: Vec<usize> = (0..=got.len()).collect();
    for (i, a) in want.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, b) in got.iter().enumerate() {
            let replaced = previous + usize::from(a != b);
            previous = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[got.len()] as f64 / want.len().max(1) as f64
}

fn transcribe(model: &Path, language: &str, files: &[PathBuf]) -> Result<Vec<Value>> {
    let mut args = vec![
        "run".to_owned(),
        "--release".into(),
        "--quiet".into(),
        "--package".into(),
        "cueframe-stt".into(),
        "--example".into(),
        "transcribe".into(),
        "--".into(),
        model.to_string_lossy().into_owned(),
        language.into(),
    ];
    args.extend(files.iter().map(|f| f.to_string_lossy().into_owned()));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = command("cargo", &args)
        .output()
        .context("running the transcribe example")?;
    if !output.status.success() {
        bail!(
            "transcribe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).context("reading a transcript"))
        .collect()
}

/// The model folder, fetched from Hugging Face's `openai/whisper-base` when files are missing.
fn download(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for file in MODEL_FILES {
        let target = dir.join(file);
        if target.is_file() {
            continue;
        }
        let partial = dir.join(format!("{file}.part"));
        println!("==> downloading {MODEL}/{file}");
        run(command(
            "curl",
            &[
                "-fL",
                "--progress-bar",
                "-o",
                &partial.to_string_lossy(),
                &format!("https://huggingface.co/openai/{MODEL}/resolve/main/{file}"),
            ],
        ))?;
        std::fs::rename(&partial, &target)?;
    }
    Ok(dir.to_path_buf())
}

fn read_passages() -> Result<Vec<Passage>> {
    let file = root().join("fixtures/speech/reference.txt");
    std::fs::read_to_string(&file)
        .with_context(|| format!("reading {}", file.display()))?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let parts: Vec<&str> = line.splitn(4, '|').collect();
            let [id, language, voice, text] = parts[..] else {
                bail!("{line}: expected id|language|voice|text");
            };
            Ok(Passage {
                id: id.into(),
                language: language.into(),
                voice: voice.into(),
                text: text.into(),
            })
        })
        .collect()
}

/// The 16-bit samples of a mono WAV file.
fn read_wav(path: &Path) -> Result<Vec<i16>> {
    let bytes = std::fs::read(path)?;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[at + 4..at + 8].try_into()?) as usize;
        if &bytes[at..at + 4] == b"data" {
            let data = &bytes[at + 8..(at + 8 + size).min(bytes.len())];
            return Ok(data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect());
        }
        at += 8 + size + size % 2;
    }
    bail!("{} has no audio data", path.display())
}

fn write_wav(path: &Path, samples: &[i16]) -> Result<()> {
    let data = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&(RATE as u32).to_le_bytes());
    bytes.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn word_error_rate_ignores_case_and_punctuation() {
        assert!(super::word_error_rate("Open the menu.", "open the menu").abs() < 1e-9);
        let rate = super::word_error_rate("try it again", "try again now");
        assert!((rate - 2.0 / 3.0).abs() < 1e-9, "{rate}");
    }
}

//! Transcribes WAV files with a model folder and prints one JSON line per file: the language,
//! the text, every word with its times, and how long it took. Used by `cargo x stt-check`.
//!
//! `cargo run --release -p cueframe-stt --example transcribe -- <model dir> <language|-> <wav>...`

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().ok_or("model folder")?);
    let language = args.next().filter(|l| l != "-");
    let started = std::time::Instant::now();
    let mut model = cueframe_stt::Model::load(&dir)?;
    let load_s = started.elapsed().as_secs_f64();
    for file in args {
        let mut reader = hound::WavReader::open(&file)?;
        let spec = reader.spec();
        let channels = usize::from(spec.channels);
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Int => reader
                .samples::<i32>()
                .map(|s| s.map(|s| s as f32 / (1u32 << (spec.bits_per_sample - 1)) as f32))
                .collect::<Result<_, _>>()?,
            hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        };
        let mono: Vec<f32> = samples
            .chunks(channels)
            .map(|c| c.iter().sum::<f32>() / channels as f32)
            .collect();
        let audio = cueframe_stt::resample(&mono, spec.sample_rate);
        let started = std::time::Instant::now();
        let heard = model.transcribe(&audio, language.as_deref(), &mut |_| true)?;
        let words: Vec<_> = heard
            .words
            .iter()
            .map(|w| serde_json::json!({ "word": w.text, "start_us": w.start_us, "end_us": w.end_us }))
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "file": file, "language": heard.language, "text": heard.text(), "words": words,
                "audio_s": audio.len() as f64 / 16_000.0, "load_s": load_s,
                "transcribe_s": started.elapsed().as_secs_f64(),
            })
        );
    }
    Ok(())
}

use super::*;
use serde_json::json;

fn call(command: &str, request: Value) -> Result<Value, String> {
    run(command, &request.to_string())
}

#[test]
fn edits_chain_through_json_and_failures_explain_themselves() {
    let made = call("performance-edit", json!({"edit": {"from_text": "I tried. It failed."}})).unwrap();
    let styled = call(
        "performance-edit",
        json!({"performance": made["performance"], "edit": {"style_range": {"start": 9, "end": 19, "style": {"emotion": "sad", "pitch_semitones": -1.0}}}}),
    )
    .unwrap();
    let cued = call("performance-edit", json!({"performance": styled["performance"], "edit": {"insert_cue": {"at": 9, "cue": {"cue": "breath"}}}})).unwrap();
    assert_eq!(cued["text"], "I tried. It failed.");
    assert_eq!(cued["performance"]["parts"][1], json!({"kind": "cue", "cue": "breath"}));
    let removed = call("performance-edit", json!({"performance": cued["performance"], "edit": {"remove_cue": {"index": 1}}})).unwrap();
    assert_eq!(removed["performance"], styled["performance"]);

    let err = call("performance-edit", json!({"performance": made["performance"], "edit": {"style_range": {"start": 0, "end": 99, "style": {}}}})).unwrap_err();
    assert!(err.contains("Select some words"), "{err}");
    assert!(call("performance-edit", json!({"edit": {"from_text": ""}})).is_err());
    assert!(call("performance-edit", json!({"edit": {"shout": true}})).unwrap_err().starts_with("Bad request"));
    assert!(call("nope", json!({})).unwrap_err().contains("Unknown command"));
}

#[test]
fn compile_reports_takes_and_what_the_engine_cannot_do() {
    let made = call("performance-edit", json!({"edit": {"from_text": "Ha. Fine."}})).unwrap();
    let cued = call("performance-edit", json!({"performance": made["performance"], "edit": {"insert_cue": {"at": 3, "cue": {"cue": "cough"}}}})).unwrap();
    let out = call("performance-compile", json!({"performance": cued["performance"], "abilities": {"instruct": true}})).unwrap();
    assert_eq!(out["unsupported"], json!(["cough"]));
    assert_eq!(out["takes"], json!([{"kind": "speak", "text": "Ha. Fine.", "pitch_semitones": 0.0}]));
}

fn write_tone(path: &std::path::Path, rate: u32, seconds: f32) {
    let spec = hound::WavSpec { channels: 2, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..(rate as f32 * seconds) as usize {
        let s = ((std::f32::consts::TAU * 220.0 * i as f32 / rate as f32).sin() * 8_000.0) as i16;
        writer.write_sample(s).unwrap();
        writer.write_sample(s).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn render_joins_takes_and_gaps_at_the_takes_rate() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, out) = (dir.path().join("a.wav"), dir.path().join("b.wav"), dir.path().join("out.wav"));
    write_tone(&a, 24_000, 0.5);
    write_tone(&b, 24_000, 0.25);
    let result = call(
        "narration-render",
        json!({"pieces": [{"wav": a, "pitch_semitones": 0}, {"silence_ms": 350}, {"wav": b, "pitch_semitones": 3}], "out": out}),
    )
    .unwrap();
    assert_eq!(result["sample_rate"], 24_000);
    assert!((result["duration_s"].as_f64().unwrap() - 1.1).abs() < 1e-3);

    let mut reader = hound::WavReader::open(&out).unwrap();
    assert_eq!((reader.spec().channels, reader.spec().sample_rate), (1, 24_000));
    let samples: Vec<f32> = reader.samples::<f32>().map(Result::unwrap).collect();
    assert_eq!(samples.len(), 26_400);
    assert_eq!(samples[0], 0.0, "edges fade in");
    let gap = &samples[12_000..12_000 + 8_400];
    assert!(gap.iter().all(|s| *s == 0.0), "the breath gap is silent");
    let peak = samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!((peak - 8_000.0 / 32_768.0).abs() < 0.02);
}

#[test]
fn render_refuses_mixed_rates_missing_files_and_no_speech() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, out) = (dir.path().join("a.wav"), dir.path().join("b.wav"), dir.path().join("out.wav"));
    write_tone(&a, 24_000, 0.1);
    write_tone(&b, 44_100, 0.1);
    let err = call("narration-render", json!({"pieces": [{"wav": a}, {"wav": b}], "out": out})).unwrap_err();
    assert!(err.contains("same sample rate"));
    assert!(call("narration-render", json!({"pieces": [{"wav": dir.path().join("missing.wav")}], "out": out})).unwrap_err().contains("Could not read"));
    assert!(call("narration-render", json!({"pieces": [{"silence_ms": 100}], "out": out})).unwrap_err().contains("at least one spoken take"));
    assert!(!out.exists(), "nothing is written on failure");
}

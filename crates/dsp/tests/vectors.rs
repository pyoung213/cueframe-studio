use dsp::dynamics::TruePeak;
use dsp::taper::gain_to_db;
use serde::Deserialize;
use std::{f64::consts::TAU, fs, path::PathBuf};

const FLOOR_DBFS: f32 = -120.0;
const FLOOR_AMPLITUDE: f32 = 1e-6;
const CLIP_THRESHOLD: f32 = 0.999;
const SETTLE_FRAMES: usize = 1_000;

#[derive(Deserialize)]
struct Expectation {
    value: f32,
    tolerance_db: f32,
}

impl Expectation {
    fn check(&self, measured: f32, what: &str, id: &str) {
        assert!(
            (measured - self.value).abs() <= self.tolerance_db,
            "{id} {what}: measured {measured}, expected {} ± {}",
            self.value,
            self.tolerance_db
        );
    }
}

#[derive(Deserialize)]
struct Expected {
    peak_dbfs: Expectation,
    rms_dbfs: Expectation,
    clipped_samples: usize,
    true_peak_dbtp: Option<Expectation>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Component {
    Sine {
        frequency_hz: f64,
        amplitude: f64,
        phase_radians: f64,
    },
    Square {
        frequency_hz: f64,
        amplitude: f64,
    },
    Dc {
        amplitude: f64,
    },
    Impulse {
        frame: usize,
        amplitude: f64,
    },
}

impl Component {
    fn value(&self, frame: usize, sample_rate_hz: f64) -> f64 {
        let n = frame as f64;
        match *self {
            Self::Sine {
                frequency_hz,
                amplitude,
                phase_radians,
            } => amplitude * (TAU * frequency_hz * n / sample_rate_hz + phase_radians).sin(),
            Self::Square {
                frequency_hz,
                amplitude,
            } if (frequency_hz * n / sample_rate_hz).rem_euclid(1.0) < 0.5 => amplitude,
            Self::Square { amplitude, .. } => -amplitude,
            Self::Dc { amplitude } => amplitude,
            Self::Impulse {
                frame: at,
                amplitude,
            } if at == frame => amplitude,
            Self::Impulse { .. } => 0.0,
        }
    }
}

#[derive(Deserialize)]
struct Vector {
    schema_version: u32,
    id: String,
    sample_rate_hz: f64,
    frames: usize,
    components: Vec<Component>,
    expected: Expected,
}

impl Vector {
    fn render(&self) -> Vec<f32> {
        (0..self.frames)
            .map(|frame| {
                let sum: f64 = self
                    .components
                    .iter()
                    .map(|component| component.value(frame, self.sample_rate_hz))
                    .sum();
                sum as f32
            })
            .collect()
    }
}

fn vectors() -> Vec<Vector> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/vectors");
    let mut paths: Vec<PathBuf> = fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| {
            let text = fs::read_to_string(path).unwrap();
            serde_json::from_str(&text)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        })
        .collect()
}

fn dbfs(amplitude: f32) -> f32 {
    if amplitude > FLOOR_AMPLITUDE {
        gain_to_db(amplitude)
    } else {
        FLOOR_DBFS
    }
}

#[test]
fn every_vector_parses_with_a_known_schema() {
    let vectors = vectors();
    assert!(vectors.len() >= 10);
    assert!(vectors.iter().all(|vector| vector.schema_version == 1));
}

#[test]
fn peak_rms_and_clipping_match_every_vector() {
    for vector in vectors() {
        let samples = vector.render();
        let peak = samples.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
        let mean_square =
            samples.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>() / samples.len() as f64;
        let clipped = samples.iter().filter(|x| x.abs() >= CLIP_THRESHOLD).count();
        vector
            .expected
            .peak_dbfs
            .check(dbfs(peak), "peak", &vector.id);
        vector
            .expected
            .rms_dbfs
            .check(dbfs(mean_square.sqrt() as f32), "rms", &vector.id);
        assert_eq!(clipped, vector.expected.clipped_samples, "{}", vector.id);
    }
}

#[test]
fn true_peak_matches_every_vector_that_defines_it() {
    for vector in vectors() {
        let Some(expected) = &vector.expected.true_peak_dbtp else {
            continue;
        };
        let mut meter = TruePeak::new();
        let peak = vector
            .render()
            .into_iter()
            .enumerate()
            .map(|(frame, sample)| (frame, meter.interpolate(sample)))
            .filter(|(frame, _)| *frame >= SETTLE_FRAMES)
            .flat_map(|(_, phases)| phases)
            .fold(0.0_f32, |peak, x| peak.max(x.abs()));
        expected.check(dbfs(peak), "true peak", &vector.id);
    }
}

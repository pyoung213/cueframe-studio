//! Visual observations: frames sampled across a range by [`compose`], compared in small grey
//! thumbnails, to find stretches where the picture does not change (a loading screen, a hold) and
//! abrupt changes (cuts). It runs off the playback loop, reports with confidence values and
//! changes nothing; gaps are skipped and stills are marked, since a hold may be intentional.

use crate::compose::{self, Shot};
use crate::jobs::Progress;
use crate::video::VideoInfo;
use cueframe_core::{Micros, Project};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

const SIZE: (u32, u32) = (64, 36);
/// The most frames one analysis samples.
pub const MAX_SAMPLES: u64 = 600;

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Time between samples.
    pub interval_us: Micros,
    /// Mean change (0–1) below which two samples are the same picture.
    pub still_below: f32,
    /// Mean change (0–1) above which a step is an abrupt change.
    pub cut_above: f32,
    /// Shortest unchanged stretch worth reporting.
    pub min_static_us: Micros,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interval_us: 250_000,
            still_below: 0.01,
            cut_above: 0.2,
            min_static_us: 1_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The picture stays the same.
    Static,
    /// The picture changes all at once between two samples.
    Cut,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Observation {
    pub kind: Kind,
    pub start_us: Micros,
    pub end_us: Micros,
    /// 0–1: how far past the threshold the evidence is.
    pub confidence: f32,
    /// A still picture on the timeline, often an intentional hold.
    pub still: bool,
}

/// One sample: its time, and its shot and grey pixels unless it falls in a gap.
pub type Sample = (Micros, Option<(Shot, Vec<u8>)>);

fn change(a: &[u8], b: &[u8]) -> f32 {
    let total: u64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u64::from(x.abs_diff(*y)))
        .sum();
    total as f32 / (a.len().max(1) as f32 * 255.0)
}

/// Turns samples into observations.
pub fn compare(samples: &[Sample], settings: &Settings) -> Vec<Observation> {
    let mut found = Vec::new();
    // The unchanged stretch being followed: its start, last time, summed change and steps, still.
    let mut run: Option<(Micros, Micros, f32, u32, bool)> = None;
    let close = |run: &mut Option<(Micros, Micros, f32, u32, bool)>, found: &mut Vec<_>| {
        if let Some((start, end, sum, steps, still)) = run.take()
            && end - start >= settings.min_static_us
        {
            let mean = sum / steps.max(1) as f32;
            found.push(Observation {
                kind: Kind::Static,
                start_us: start,
                end_us: end,
                confidence: (1.0 - mean / settings.still_below).clamp(0.0, 1.0),
                still,
            });
        }
    };
    // How much the picture changes between each pair of samples; `None` next to a gap.
    let steps: Vec<Option<f32>> = samples
        .windows(2)
        .map(|pair| match (&pair[0].1, &pair[1].1) {
            (Some((_, a)), Some((_, b))) => Some(change(a, b)),
            _ => None,
        })
        .collect();
    for (index, pair) in samples.windows(2).enumerate() {
        let ((t0, a), (t1, b)) = (&pair[0], &pair[1]);
        let (Some((shot_a, _)), Some((shot_b, _)), Some(step)) = (a, b, steps[index]) else {
            close(&mut run, &mut found);
            continue;
        };
        // A cut stands out from the motion around it: busy footage changes every sample, a cut
        // changes far more than its neighbours do.
        let around = [index.checked_sub(1), Some(index + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| steps.get(i).copied().flatten())
            .fold(0f32, f32::max);
        let bar = settings.cut_above.max(2.0 * around);
        if step > bar {
            found.push(Observation {
                kind: Kind::Cut,
                start_us: *t0,
                end_us: *t1,
                confidence: ((step - bar) / (1.0 - settings.cut_above) * 2.0).clamp(0.05, 1.0),
                still: false,
            });
        }
        if step < settings.still_below {
            let still = matches!(shot_a, Shot::Still(..)) && matches!(shot_b, Shot::Still(..));
            run = Some(match run {
                Some((start, _, sum, steps, was)) => {
                    (start, *t1, sum + step, steps + 1, was && still)
                }
                None => (*t0, *t1, step, 1, still),
            });
        } else {
            close(&mut run, &mut found);
        }
    }
    close(&mut run, &mut found);
    found.sort_by_key(|o| (o.start_us, o.kind == Kind::Cut));
    found
}

/// Samples `range` of `project` and compares the frames.
pub fn analyze(
    project: &Project,
    dir: &Path,
    videos: &HashMap<Uuid, Arc<VideoInfo>>,
    (from, to): (Micros, Micros),
    settings: &Settings,
    progress: &Progress,
) -> Result<Vec<Observation>, String> {
    let interval = settings
        .interval_us
        .max((to.saturating_sub(from)).div_ceil(MAX_SAMPLES))
        .max(10_000);
    let count = to.saturating_sub(from).div_ceil(interval);
    let mut samples: Vec<Sample> = Vec::new();
    for n in 0..count {
        if progress.canceled() {
            return Err("Canceled.".into());
        }
        let t = from + n * interval;
        let shot = compose::shot_at(project, videos, t).ok_or("A video is still being read.")?;
        let pixels = match shot {
            Shot::Empty => None,
            _ => match samples.last() {
                Some((_, Some((last, grey)))) if *last == shot => Some(grey.clone()),
                _ => {
                    let frame = compose::render(shot, project, dir, videos, SIZE)?;
                    Some(
                        frame
                            .rgba
                            .chunks(4)
                            .map(|p| {
                                ((u16::from(p[0]) * 2 + u16::from(p[1]) * 5 + u16::from(p[2])) / 8)
                                    as u8
                            })
                            .collect(),
                    )
                }
            },
        };
        samples.push((t, pixels.map(|grey| (shot, grey))));
        progress.set((n + 1) as f64 / count as f64);
    }
    Ok(compare(&samples, settings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Asset, AssetKind, Clip, Media};

    const S: Micros = 1_000_000;

    #[test]
    fn a_known_fixture_shows_its_loading_hold_and_both_cuts() {
        let dir = std::env::temp_dir().join(format!("cueframe-visual-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("media")).unwrap();
        // 1.5 s of busy Game of Life cells, 2.5 s of flat grey, then 1 s of colour bars.
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/static-and-cut.mp4");
        std::fs::copy(&fixture, dir.join("media").join("v.mp4")).unwrap();
        let mut project = Project::new("Visual");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Screen".into(),
                kind: AssetKind::Video,
                file: "v.mp4".into(),
                duration_us: Some(5 * S),
                sound: None,
            })
            .unwrap();
        let track = project.tracks[0].id;
        project
            .insert_clip(track, Media::Video, Clip::new(asset, 0, 0, 5 * S))
            .unwrap();
        let videos = HashMap::from([(asset, Arc::new(crate::video::probe(&fixture).unwrap()))]);
        let settings = Settings {
            interval_us: 100_000,
            ..Settings::default()
        };
        let found = analyze(
            &project,
            &dir,
            &videos,
            (0, 5 * S),
            &settings,
            &Progress::default(),
        )
        .unwrap();
        let holds: Vec<_> = found.iter().filter(|o| o.kind == Kind::Static).collect();
        assert_eq!(holds.len(), 1, "{found:?}");
        let hold = holds[0];
        assert!(hold.start_us.abs_diff(3 * S / 2) <= 100_000, "{hold:?}");
        assert!(hold.end_us.abs_diff(4 * S) <= 200_000, "{hold:?}");
        assert!(hold.confidence > 0.5 && !hold.still);
        let cuts: Vec<_> = found.iter().filter(|o| o.kind == Kind::Cut).collect();
        assert_eq!(cuts.len(), 2, "{found:?}");
        assert!(cuts[0].end_us.abs_diff(3 * S / 2) <= 100_000);
        assert!(cuts[1].end_us.abs_diff(4 * S) <= 100_000);
        assert!(
            cuts.iter()
                .all(|c| c.confidence > 0.0 && c.confidence <= 1.0)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gaps_are_skipped_and_stills_are_marked_as_holds() {
        let still = Shot::Still(Uuid::nil(), cueframe_core::camera::Framing::default());
        let grey = |v: u8| Some((still, vec![v; 16]));
        let samples: Vec<Sample> = vec![
            (0, grey(10)),
            (S, grey(10)),
            (2 * S, grey(10)),
            (3 * S, None),
            (4 * S, grey(200)),
            (9 * S / 2, grey(200)),
        ];
        let found = compare(&samples, &Settings::default());
        assert_eq!(
            found,
            vec![Observation {
                kind: Kind::Static,
                start_us: 0,
                end_us: 2 * S,
                confidence: 1.0,
                still: true,
            }],
            "no cut across the gap, and the short hold after it is not reported"
        );
    }
}

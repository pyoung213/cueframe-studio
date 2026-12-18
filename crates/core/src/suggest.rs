//! Cut suggestions: long silent pauses and loading screens worth removing, found from the sound
//! and picture analyses. Suggestions only; nothing changes until someone applies their commands.
use crate::{Command, Media, Micros, Project};
use serde::Serialize;

/// Silence shorter than this is pacing, not a pause.
pub const MIN_PAUSE_US: Micros = 1_000_000;
/// Kept on each side of a cut so speech and actions keep their breath.
pub const PADDING_US: Micros = 250_000;
/// Cuts shorter than this are not worth suggesting.
pub const MIN_CUT_US: Micros = 500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Silence with no picture, or picture that does not matter here.
    Pause,
    /// Silence over a picture that does not change and is not a deliberate still.
    Loading,
}

/// What the analyses found, at timeline times.
#[derive(Clone, Debug, Default)]
pub struct Evidence {
    /// Silent stretches of the mix.
    pub quiet: Vec<(Micros, Micros)>,
    /// Stretches where the picture does not change, and whether each is a deliberate still.
    pub unchanged: Vec<(Micros, Micros, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub start_us: Micros,
    pub end_us: Micros,
    pub reason: Reason,
    /// The silent stretch the cut sits in, before padding.
    pub quiet_us: (Micros, Micros),
    pub description: String,
}

/// `spans` with every part of `holes` removed; both sorted or not, result sorted.
fn subtract(spans: &[(Micros, Micros)], holes: &[(Micros, Micros)]) -> Vec<(Micros, Micros)> {
    let mut holes = holes.to_vec();
    holes.sort_unstable();
    let mut out = Vec::new();
    for &(start, end) in spans {
        let mut at = start;
        for &(hole_start, hole_end) in &holes {
            if hole_end <= at || hole_start >= end {
                continue;
            }
            if hole_start > at {
                out.push((at, hole_start));
            }
            at = at.max(hole_end);
        }
        if at < end {
            out.push((at, end));
        }
    }
    out.sort_unstable();
    out
}

fn overlaps((a, b): (Micros, Micros), (c, d): (Micros, Micros)) -> bool {
    a < d && c < b
}

impl Project {
    /// Times anyone is heard saying a word, on unmuted tracks with word timings.
    fn spoken_spans(&self) -> Vec<(Micros, Micros)> {
        self.tracks
            .iter()
            .filter(|t| t.kind.media() == Media::Audio && !t.muted)
            .flat_map(|t| &t.clips)
            .filter_map(|clip| self.spoken(clip))
            .flat_map(|spoken| spoken.words.into_iter().map(|w| (w.start_us, w.end_us)))
            .collect()
    }

    fn picture_spans(&self) -> Vec<(Micros, Micros)> {
        self.tracks
            .iter()
            .filter(|t| t.kind.media() == Media::Video)
            .flat_map(|t| &t.clips)
            .map(|c| (c.start_us, c.end_us()))
            .collect()
    }

    /// Long pauses and loading screens to cut, earliest first. A cut stays inside a silent
    /// stretch, never touches a spoken word or a deliberate still, and never removes a moment
    /// where the picture changes (a silent click or scroll). Each keeps [`PADDING_US`] each side.
    pub fn suggest_cuts(&self, evidence: &Evidence) -> Vec<Suggestion> {
        let quiet: Vec<_> = evidence
            .quiet
            .iter()
            .copied()
            .filter(|(s, e)| e - s >= MIN_PAUSE_US)
            .collect();
        let held: Vec<_> = evidence
            .unchanged
            .iter()
            .filter(|u| u.2)
            .map(|u| (u.0, u.1))
            .collect();
        let unchanged: Vec<_> = evidence.unchanged.iter().map(|u| (u.0, u.1)).collect();
        // Picture that moves: covered by a clip but not unchanged.
        let moving = subtract(&self.picture_spans(), &unchanged);
        let mut protected = self.spoken_spans();
        protected.extend(held);
        protected.extend(moving);
        let mut found = Vec::new();
        for &stretch in &quiet {
            for (start, end) in subtract(&[stretch], &protected) {
                // Padding only where the piece meets something kept, so a cut never eats into it.
                let (start, end) = (start + PADDING_US, end.saturating_sub(PADDING_US));
                if end <= start || end - start < MIN_CUT_US {
                    continue;
                }
                let loading = unchanged.iter().any(|&u| overlaps(u, (start, end)));
                let reason = if loading {
                    Reason::Loading
                } else {
                    Reason::Pause
                };
                let seconds = (end - start) as f64 / 1e6;
                let description = match reason {
                    Reason::Loading => {
                        format!("{seconds:.1} s of silence over an unchanging picture")
                    }
                    Reason::Pause => format!("{seconds:.1} s pause with nothing said"),
                };
                found.push(Suggestion {
                    start_us: start,
                    end_us: end,
                    reason,
                    quiet_us: stretch,
                    description,
                });
            }
        }
        found
    }

    /// One batch that removes the chosen cuts and closes the gaps, latest first so earlier
    /// times stay valid.
    pub fn cut_commands(suggestions: &[Suggestion]) -> Vec<Command> {
        let mut cuts: Vec<_> = suggestions.iter().map(|s| (s.start_us, s.end_us)).collect();
        cuts.sort_unstable_by(|a, b| b.cmp(a));
        cuts.into_iter()
            .map(|(start_us, end_us)| Command::RippleDelete {
                start_us,
                end_us,
                tracks: None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{Alignment, Timing, Word};
    use crate::{Asset, AssetKind, Clip};
    use uuid::Uuid;

    const S: Micros = 1_000_000;

    #[test]
    fn long_silences_become_padded_cuts_that_spare_words_stills_and_silent_actions() {
        let mut project = Project::new("Suggest");
        let (voice, picture) = (project.tracks[1].id, project.tracks[0].id);
        let (take, screen) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, kind) in [(take, AssetKind::Audio), (screen, AssetKind::Video)] {
            project
                .add_asset(Asset {
                    id,
                    name: "a".into(),
                    kind,
                    file: format!("{id}"),
                    duration_us: Some(30 * S),
                    sound: None,
                })
                .unwrap();
        }
        project
            .insert_clip(voice, Media::Audio, Clip::new(take, 0, 0, 20 * S))
            .unwrap();
        project
            .insert_clip(picture, Media::Video, Clip::new(screen, 0, 0, 20 * S))
            .unwrap();
        // One word at 2.8–3.2 s, though the analysis heard the whole 2–6 s as quiet.
        let word = Word {
            start: 0,
            end: 5,
            timing: Timing::Heard {
                start_us: 2_800_000,
                end_us: 3_200_000,
            },
        };
        project.alignments.insert(
            take,
            Alignment {
                text: "Hello".into(),
                fingerprint: String::new(),
                words: vec![word],
            },
        );
        let evidence = Evidence {
            quiet: vec![
                (2 * S, 6 * S),
                (8 * S, 12 * S),
                (13 * S, 13 * S + 800_000),
                (14 * S, 19 * S),
            ],
            // 2–12 s the screen waits, except the deliberate still at 16–19 s; 12–16 s it moves.
            unchanged: vec![(2 * S, 12 * S, false), (16 * S, 19 * S, true)],
        };
        let found = project.suggest_cuts(&evidence);
        let spans: Vec<_> = found
            .iter()
            .map(|s| (s.start_us, s.end_us, s.reason))
            .collect();
        assert_eq!(
            spans,
            vec![
                // After the word, padded both sides; the 0.8 s before it is too short to cut.
                (3_450_000, 6 * S - 250_000, Reason::Loading),
                (8 * S + 250_000, 12 * S - 250_000, Reason::Loading),
            ],
            "0.8 s silence is pacing; 14–16 s the picture moves; 16–19 s is a deliberate still"
        );
        assert!(found[0].description.contains("unchanging picture"));

        // Without a picture the same silence is a plain pause.
        let mut sound_only = project.clone();
        sound_only.tracks[0].clips.clear();
        assert!(
            sound_only
                .suggest_cuts(&Evidence {
                    unchanged: vec![],
                    ..evidence.clone()
                })
                .iter()
                .all(|s| s.reason == Reason::Pause)
        );

        // Applying the chosen cuts is one batch that removes exactly their length.
        let before = project.duration_us();
        let removed: Micros = found.iter().map(|s| s.end_us - s.start_us).sum();
        let mut cut = project.clone();
        for command in Project::cut_commands(&found) {
            cut.apply(command).unwrap();
        }
        assert_eq!(cut.duration_us(), before - removed);
        assert_eq!(
            project.suggest_cuts(&evidence),
            found,
            "suggesting changes nothing"
        );
    }
}

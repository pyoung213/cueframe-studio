//! Suggested camera moves from a window capture's clicks and the narration over them.
//!
//! Clicks close together in time and place become one target, so the camera holds still
//! through a burst of clicks instead of chasing each. A move starts early enough to have
//! arrived by the first click, holds past the last, and keeps holding while the narration
//! spoken over it carries on to the end of its phrase. Moves never overlap one another or a
//! move already on the clip. Without recorded clicks nothing is suggested: the person adds
//! focus by hand rather than the editor inventing a target.
use serde::Serialize;
use uuid::Uuid;

use crate::camera::Focus;
use crate::capture::{CaptureEvents, Kind, MAX_EVENTS};
use crate::{Command, EditError, Micros, Project, TrackKind, invalid};

/// Clicks this close in time…
pub const MERGE_US: Micros = 1_500_000;
/// …and place (fraction of the canvas) are one target.
pub const MERGE_DISTANCE: f64 = 0.2;
/// The move starts this long before the first click: easing in takes 0.6 s.
pub const ANTICIPATE_US: Micros = 800_000;
/// It holds at least this long after the last click.
pub const HOLD_US: Micros = 1_200_000;
/// Narration keeps a move held at most this long after its last click.
pub const MAX_HOLD_US: Micros = 6_000_000;
/// A silence this long ends a phrase.
pub const PAUSE_US: Micros = 400_000;
pub const ZOOM: f64 = 1.8;
/// The shortest move camera focus accepts.
const SHORTEST_US: Micros = 300_000;

/// One suggested move and why.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Suggested {
    pub command: Command,
    /// Clicks it covers.
    pub clicks: usize,
    /// Whether narration held it past its last click.
    pub held_for_words: bool,
}

struct Target {
    first: Micros,
    last: Micros,
    sum: (f64, f64),
    count: usize,
}

impl Target {
    fn centre(&self) -> (f64, f64) {
        (
            self.sum.0 / self.count as f64,
            self.sum.1 / self.count as f64,
        )
    }
}

impl Project {
    /// Timeline spans of narration words, in order, with whether each ends a sentence.
    fn narration_words(&self) -> Vec<(Micros, Micros, bool)> {
        let mut words: Vec<(Micros, Micros, bool)> = self
            .tracks
            .iter()
            .filter(|t| matches!(t.kind, TrackKind::Narration | TrackKind::Recording) && !t.muted)
            .flat_map(|t| &t.clips)
            .filter_map(|clip| self.spoken(clip))
            .flat_map(|spoken| {
                let text = spoken.text.clone();
                spoken.words.into_iter().map(move |w| {
                    let after = text[w.end.min(text.len())..].trim_start();
                    (w.start_us, w.end_us, after.starts_with(['.', '!', '?']))
                })
            })
            .collect();
        words.sort_by_key(|w| w.0);
        words
    }

    /// Where the phrase spoken across `from..to` ends, if words are spoken there.
    fn phrase_end(words: &[(Micros, Micros, bool)], from: Micros, to: Micros) -> Option<Micros> {
        let first = words.iter().position(|w| w.1 > from && w.0 < to)?;
        let mut end = words[first].1;
        for pair in words[first..].windows(2) {
            let (word, next) = (pair[0], pair[1]);
            end = word.1;
            if word.2 || next.0 - word.1 > PAUSE_US {
                return Some(end);
            }
            end = next.1;
        }
        Some(end)
    }

    /// Camera moves for picture clip `clip` on `track` from its recording's `events`, as
    /// `camera_focus` commands that apply together. Empty when no click shows on the canvas.
    pub fn suggest_camera(
        &self,
        track: Uuid,
        clip: Uuid,
        events: &CaptureEvents,
    ) -> Result<Vec<Suggested>, EditError> {
        let lane = self.track(track)?;
        if lane.kind != TrackKind::Video {
            return invalid("Camera moves need a picture clip.");
        }
        let target = &lane.clips[lane.clip_index(clip)?];
        let (clip_start, clip_end) = (target.start_us, target.end_us());
        let (placed, _) = events.on_timeline(
            target,
            self.aspect.canvas(),
            clip_start,
            clip_end,
            MAX_EVENTS,
        );
        let mut targets: Vec<Target> = Vec::new();
        for event in placed.iter().filter(|e| e.kind == Kind::Click) {
            let Some([x, y]) = event.canvas else { continue };
            if let Some(last) = targets.last_mut() {
                let (cx, cy) = last.centre();
                let near = (x - cx).hypot(y - cy) <= MERGE_DISTANCE;
                if near && event.at_us - last.last <= MERGE_US {
                    last.last = event.at_us;
                    last.sum = (last.sum.0 + x, last.sum.1 + y);
                    last.count += 1;
                    continue;
                }
            }
            targets.push(Target {
                first: event.at_us,
                last: event.at_us,
                sum: (x, y),
                count: 1,
            });
        }
        let words = self.narration_words();
        let existing: Vec<(Micros, Micros)> = target
            .camera
            .iter()
            .map(|m| (target.timeline_at(m.start_us), target.timeline_at(m.end_us)))
            .collect();
        let mut suggested: Vec<Suggested> = Vec::new();
        let mut free_from = clip_start;
        for (index, aim) in targets.iter().enumerate() {
            let start = aim.first.saturating_sub(ANTICIPATE_US).max(free_from);
            let mut end = aim.last + HOLD_US;
            let spoken = Self::phrase_end(&words, start, aim.last + HOLD_US)
                .filter(|&e| e > end)
                .map(|e| e.min(aim.last + MAX_HOLD_US));
            end = end.max(spoken.unwrap_or(0));
            // Hand over to the next target in time for it to arrive by its first click.
            if let Some(next) = targets.get(index + 1) {
                end = end.min(
                    next.first
                        .saturating_sub(ANTICIPATE_US)
                        .max(aim.last + SHORTEST_US),
                );
            }
            end = end.min(clip_end);
            let clashes = existing.iter().any(|&(s, e)| s < end && e > start);
            if end < start + SHORTEST_US || clashes {
                continue;
            }
            let (cx, cy) = aim.centre();
            let size = 1.0 / ZOOM;
            let focus = Focus {
                x: (cx - size / 2.0).clamp(0.0, 1.0 - size),
                y: (cy - size / 2.0).clamp(0.0, 1.0 - size),
                width: size,
                height: size,
            };
            suggested.push(Suggested {
                command: Command::CameraFocus {
                    track,
                    clip,
                    focus,
                    zoom: ZOOM,
                    dim: 0.0,
                    start_us: start,
                    end_us: end,
                },
                clicks: aim.count,
                held_for_words: spoken.is_some_and(|e| e > aim.last + HOLD_US),
            });
            free_from = end;
        }
        // Whatever is suggested must apply as it stands.
        let mut check = self.clone();
        check
            .apply_batch(suggested.iter().map(|s| s.command.clone()))
            .map_err(|e| e.error)?;
        Ok(suggested)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{Alignment, Timing, Word};
    use crate::capture::Point;
    use crate::{Asset, AssetKind, Clip, Media};

    const S: Micros = 1_000_000;

    fn click(t: f64, x: f64, y: f64) -> Point {
        Point {
            t_us: (t * 1e6) as Micros,
            x,
            y,
        }
    }

    #[allow(clippy::too_many_lines)]
    #[test]
    fn bursts_of_clicks_become_one_early_move_held_through_the_phrase() {
        let mut project = Project::new("Demo");
        let (picture, voice) = (project.tracks[0].id, project.tracks[1].id);
        let (shot, read) = (Uuid::new_v4(), Uuid::new_v4());
        for (id, kind) in [(shot, AssetKind::Video), (read, AssetKind::Audio)] {
            project
                .add_asset(Asset {
                    id,
                    name: "a".into(),
                    kind,
                    file: format!("{id}"),
                    duration_us: Some(60 * S),
                    sound: None,
                })
                .unwrap();
        }
        let clip = project
            .insert_clip(picture, Media::Video, Clip::new(shot, 0, 0, 30 * S))
            .unwrap();
        project
            .insert_clip(voice, Media::Audio, Clip::new(read, 0, 0, 30 * S))
            .unwrap();
        // "Open the menu and choose reports. Then save." — words 2.0–5.6 s, pause, 9–9.5 s.
        let text = "Open the menu and choose reports. Then save.";
        let spans = [
            (0, 4, 2.0),
            (5, 8, 2.6),
            (9, 13, 3.2),
            (14, 17, 3.8),
            (18, 24, 4.4),
            (25, 32, 5.0),
            (34, 38, 9.0),
            (39, 43, 9.3),
        ];
        let words = spans
            .iter()
            .map(|&(start, end, at)| Word {
                start,
                end,
                timing: Timing::Heard {
                    start_us: (at * 1e6) as Micros,
                    end_us: (at * 1e6) as Micros + 500_000,
                },
            })
            .collect();
        project.alignments.insert(
            read,
            Alignment {
                text: text.into(),
                fingerprint: "test".into(),
                words,
            },
        );
        let events = CaptureEvents {
            version: 1,
            frame: [1920, 1080],
            unavailable: vec!["keys".into()],
            cursor: Vec::new(),
            // A burst of three nearby clicks at 2–3 s, then one far away at 12 s.
            clicks: vec![
                click(2.0, 0.3, 0.3),
                click(2.5, 0.32, 0.31),
                click(3.0, 0.29, 0.3),
                click(12.0, 0.8, 0.8),
            ],
        };
        let found = project.suggest_camera(picture, clip, &events).unwrap();
        assert_eq!(found.len(), 2, "the burst is one target");
        let Command::CameraFocus {
            start_us,
            end_us,
            focus,
            ..
        } = found[0].command
        else {
            panic!()
        };
        assert_eq!(found[0].clicks, 3);
        assert_eq!(
            start_us,
            2 * S - ANTICIPATE_US,
            "arrives by the first click"
        );
        assert_eq!(end_us, 5_500_000, "holds to the end of “reports.”");
        assert!(found[0].held_for_words);
        assert!(
            (focus.x + focus.width / 2.0 - 0.3033).abs() < 1e-3,
            "{focus:?}"
        );
        let Command::CameraFocus {
            start_us, end_us, ..
        } = found[1].command
        else {
            panic!()
        };
        assert_eq!(
            (start_us, end_us),
            (12 * S - ANTICIPATE_US, 12 * S + HOLD_US)
        );
        assert!(!found[1].held_for_words, "nothing is said then");

        // Applying them is one change; suggesting again skips the moves now there.
        project
            .apply_batch(found.into_iter().map(|s| s.command))
            .unwrap();
        assert_eq!(project.tracks[0].clips[0].camera.len(), 2);
        assert_eq!(
            project.suggest_camera(picture, clip, &events).unwrap(),
            vec![]
        );

        // No clicks: nothing invented.
        let quiet = CaptureEvents {
            clicks: Vec::new(),
            ..events
        };
        project.tracks[0].clips[0].camera.clear();
        assert_eq!(
            project.suggest_camera(picture, clip, &quiet).unwrap(),
            vec![]
        );
    }

    #[test]
    fn clicks_close_in_time_but_far_apart_hand_over_without_overlapping() {
        let mut project = Project::new("Hand over");
        let picture = project.tracks[0].id;
        let shot = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: shot,
                name: "s".into(),
                kind: AssetKind::Video,
                file: "s.mov".into(),
                duration_us: Some(20 * S),
                sound: None,
            })
            .unwrap();
        let clip = project
            .insert_clip(picture, Media::Video, Clip::new(shot, 0, 0, 20 * S))
            .unwrap();
        let events = CaptureEvents {
            version: 1,
            frame: [1920, 1080],
            unavailable: vec!["keys".into()],
            cursor: Vec::new(),
            clicks: vec![click(2.0, 0.1, 0.1), click(3.0, 0.9, 0.9)],
        };
        let found = project.suggest_camera(picture, clip, &events).unwrap();
        assert_eq!(found.len(), 2);
        let span = |s: &Suggested| match s.command {
            Command::CameraFocus {
                start_us, end_us, ..
            } => (start_us, end_us),
            _ => unreachable!(),
        };
        let ((_, first_end), (second_start, _)) = (span(&found[0]), span(&found[1]));
        assert!(first_end <= second_start, "{first_end} {second_start}");
    }
}

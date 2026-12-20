//! What a clip says. A take's words and cues are timed once, against its audio file (see
//! [`crate::align`]); a clip plays a window of that file, so its words are the ones whose middle
//! falls inside the window and its cues the ones whose moment does. Trims, splits, ripples and
//! moves therefore never duplicate or lose a word: every word of a take belongs to at most one of
//! the clips cut from it, and nothing has to be copied or rewritten when they are edited.

use crate::align::Timing;
use crate::performance::{Cue, Part};
use crate::{Clip, Micros, Project};
use uuid::Uuid;

/// A word a clip says, by byte range in the take's text, at timeline times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpokenWord {
    pub start: usize,
    pub end: usize,
    pub start_us: Micros,
    pub end_us: Micros,
    /// False when the time was estimated or borrowed from a neighbour.
    pub heard: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    /// The take's whole text; words index into it.
    pub text: String,
    pub words: Vec<SpokenWord>,
    /// Performance cues the clip plays, at timeline times.
    pub cues: Vec<(Micros, Cue)>,
}

impl Spoken {
    /// The words joined as they appear in the text.
    pub fn transcript(&self) -> String {
        self.words
            .iter()
            .map(|w| &self.text[w.start..w.end])
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Source times for every word: heard or estimated times, and untimed words at the edge of the
/// nearest timed word before them (or after, at the start). `None` when nothing is timed.
fn source_times(words: &[crate::align::Word]) -> Option<Vec<(Micros, Micros, bool)>> {
    let first = words.iter().find_map(|w| w.timing.range())?;
    let mut last = first.0;
    let mut times = Vec::with_capacity(words.len());
    for word in words {
        times.push(match word.timing {
            Timing::Heard { start_us, end_us } => {
                last = end_us;
                (start_us, end_us, true)
            }
            Timing::Uncertain { start_us, end_us } => {
                last = end_us;
                (start_us, end_us, false)
            }
            Timing::Unavailable => (last, last, false),
        });
    }
    Some(times)
}

impl Project {
    /// The words and cues `clip` plays, from its take's word timings. `None` when the take has
    /// no timings to go by; the clip's whole script, if it has one, is then all that is known.
    pub fn spoken(&self, clip: &Clip) -> Option<Spoken> {
        let alignment = self.alignments.get(&clip.asset_id)?;
        let times = source_times(&alignment.words)?;
        let (from, to) = (clip.source_in_us, clip.source_in_us + clip.source_len());
        let inside = |t: Micros| t >= from && t < to;
        let place = |t: Micros| clip.timeline_at(t.clamp(from, to)).min(clip.end_us());
        let words = alignment
            .words
            .iter()
            .zip(&times)
            .filter(|(_, (start, end, _))| inside(start + (end - start) / 2))
            .map(|(word, &(start, end, heard))| SpokenWord {
                start: word.start,
                end: word.end,
                start_us: place(start),
                end_us: place(end),
                heard,
            })
            .collect();
        let mut cues = Vec::new();
        let script = clip
            .performance
            .as_ref()
            .filter(|p| p.plain_text() == alignment.text);
        if let Some(performance) = script {
            // A cue happens where the text before it ends: after the last word that ends at or
            // before it, or at the first word when it comes before all of them.
            let mut offset = 0;
            for part in &performance.parts {
                match part {
                    Part::Text { text, .. } => offset += text.len(),
                    Part::Cue { cue } => {
                        let at = alignment
                            .words
                            .iter()
                            .zip(&times)
                            .take_while(|(w, _)| w.end <= offset)
                            .last()
                            .map(|(_, t)| t.1)
                            .or_else(|| times.first().map(|t| t.0));
                        if let Some(at) = at.filter(|&t| inside(t)) {
                            cues.push((place(at), *cue));
                        }
                    }
                }
            }
        }
        Some(Spoken {
            text: alignment.text.clone(),
            words,
            cues,
        })
    }

    /// The sentence of `clip` holding its `word`th word, as word indices and the timeline range
    /// to cut: from halfway through the silence before it (or the clip's start) to halfway
    /// through the silence after it (or the clip's end). Refused when any of its words, or the
    /// words beside its cuts, have only estimated times, so nothing is cut by guesswork.
    pub fn sentence_range(
        &self,
        clip: &Clip,
        word: usize,
    ) -> Result<(usize, usize, Micros, Micros), crate::EditError> {
        let ambiguous = || {
            crate::EditError::Invalid(
                "Some of these words have estimated times. Select the range on the timeline instead."
                    .into(),
            )
        };
        let spoken = self.spoken(clip).ok_or_else(ambiguous)?;
        let words = &spoken.words;
        if word >= words.len() {
            return Err(crate::EditError::Invalid(
                "Choose a word in this clip.".into(),
            ));
        }
        // A sentence ends at a word followed by a full stop, question or exclamation mark.
        let ends = |i: usize| {
            let after = words.get(i + 1).map_or(spoken.text.len(), |w| w.start);
            spoken.text[words[i].end..after]
                .chars()
                .any(|c| matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？'))
        };
        let mut first = word;
        while first > 0 && !ends(first - 1) {
            first -= 1;
        }
        let mut last = word;
        while last + 1 < words.len() && !ends(last) {
            last += 1;
        }
        let (start, end) = self.phrase_range(clip, first, last)?;
        Ok((first, last, start, end))
    }

    pub fn phrase_range(
        &self,
        clip: &Clip,
        first: usize,
        last: usize,
    ) -> Result<(Micros, Micros), crate::EditError> {
        let ambiguous = || {
            crate::EditError::Invalid(
                "Estimated boundaries. Time the words again before cutting.".into(),
            )
        };
        let spoken = self.spoken(clip).ok_or_else(ambiguous)?;
        let words = &spoken.words;
        if first > last || last >= words.len() {
            return Err(ambiguous());
        }
        let around = first.saturating_sub(1)..=(last + 1).min(words.len() - 1);
        if words[around].iter().any(|w| !w.heard) {
            return Err(ambiguous());
        }
        let start = match first.checked_sub(1) {
            Some(before) => {
                words[before].end_us
                    + (words[first].start_us.saturating_sub(words[before].end_us)) / 2
            }
            None => clip.start_us,
        };
        let end = match words.get(last + 1) {
            Some(after) => {
                words[last].end_us + (after.start_us.saturating_sub(words[last].end_us)) / 2
            }
            None => clip.end_us(),
        };
        Ok((start, end))
    }

    /// What every clip cut from `asset` says, in timeline order.
    pub fn spoken_by_asset(&self, asset: Uuid) -> Vec<(Uuid, Spoken)> {
        let mut found: Vec<_> = self
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .filter(|c| c.asset_id == asset)
            .filter_map(|c| self.spoken(c).map(|s| (c.id, c.start_us, s)))
            .collect();
        found.sort_by_key(|f| f.1);
        found.into_iter().map(|(id, _, s)| (id, s)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{Alignment, Heard, align};
    use crate::{Asset, AssetKind, Command, Direction, Media, Performance};

    const MS: Micros = 1_000;
    const S: Micros = 1_000_000;

    /// A narration take "one two three four five six" with a pause cue after "three", each word
    /// 400 ms with 100 ms between, placed at 10 s on the timeline from 1 s into its file.
    fn take() -> (Project, Uuid, Uuid) {
        let mut project = Project::new("Words");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: "take.wav".into(),
                duration_us: Some(5 * S),
                sound: None,
            })
            .unwrap();
        let mut performance = Performance::from_text("one two three ");
        performance.parts.push(Part::Cue {
            cue: Cue::Pause { ms: 500 },
        });
        performance.parts.push(Part::Text {
            text: "four five six".into(),
            style: crate::performance::Style::default(),
        });
        let text = performance.plain_text();
        let heard: Vec<Heard> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, word)| Heard {
                word: word.into(),
                start_us: S + i as Micros * 500 * MS,
                end_us: S + i as Micros * 500 * MS + 400 * MS,
            })
            .collect();
        let words = align(&text, &heard);
        project
            .set_alignment(
                asset,
                Alignment {
                    text,
                    fingerprint: "f".into(),
                    words,
                },
            )
            .unwrap();
        let narration = project.tracks[1].id;
        let mut clip = Clip::new(asset, 10 * S, S, 3 * S);
        clip.performance = Some(performance);
        let id = project.insert_clip(narration, Media::Audio, clip).unwrap();
        (project, narration, id)
    }

    fn said(project: &Project, asset: Uuid) -> Vec<String> {
        project
            .spoken_by_asset(asset)
            .into_iter()
            .map(|(_, s)| s.transcript())
            .filter(|t| !t.is_empty())
            .collect()
    }

    fn cues(project: &Project, asset: Uuid) -> usize {
        project
            .spoken_by_asset(asset)
            .iter()
            .map(|(_, s)| s.cues.len())
            .sum()
    }

    #[test]
    fn a_clip_says_its_window_at_timeline_times() {
        let (project, narration, clip) = take();
        let asset = project.tracks[1].clips[0].asset_id;
        let spoken = project
            .spoken(
                project
                    .track(narration)
                    .unwrap()
                    .clips
                    .iter()
                    .find(|c| c.id == clip)
                    .unwrap(),
            )
            .unwrap();
        assert_eq!(spoken.transcript(), "one two three four five six");
        // "one" is 0–400 ms into the window, which starts 1 s into the file, at 10 s.
        assert_eq!(
            (spoken.words[0].start_us, spoken.words[0].end_us),
            (10 * S, 10 * S + 400 * MS)
        );
        // The pause follows "three", which ends 1.4 s into the window.
        assert_eq!(spoken.cues, [(10 * S + 1_400 * MS, Cue::Pause { ms: 500 })]);
        assert_eq!(cues(&project, asset), 1);
    }

    #[test]
    fn splits_trims_and_ripples_neither_duplicate_nor_lose_words_or_cues() {
        let (mut project, narration, clip) = take();
        let asset = project.tracks[1].clips[0].asset_id;
        let before = project.clone();
        // Split mid-word: "three" runs 11.0–11.4 s; its middle is at 11.2 s.
        let right = project.split_clip(narration, clip, 11_100 * MS).unwrap();
        assert_eq!(said(&project, asset), ["one two", "three four five six"]);
        assert_eq!(cues(&project, asset), 1, "the cue stays with three");
        let right_clip = project
            .track(narration)
            .unwrap()
            .clips
            .iter()
            .find(|c| c.id == right)
            .unwrap();
        assert_eq!(
            project.spoken(right_clip).unwrap().words[0].start_us,
            11_100 * MS,
            "clamped to the cut"
        );
        project.split_clip(narration, right, 11_300 * MS).unwrap();
        assert_eq!(said(&project, asset), ["one two", "three", "four five six"]);
        assert_eq!(cues(&project, asset), 1);

        // Ripple-delete 11.45–11.95 s: all of "four" (11.5–11.9 s) goes, the pause after
        // "three" (at 11.4 s) stays, and the rest close up.
        project
            .apply(Command::RippleDelete {
                start_us: 11_450 * MS,
                end_us: 11_950 * MS,
                tracks: None,
            })
            .unwrap();
        let now = said(&project, asset);
        assert_eq!(now.join(" "), "one two three five six", "{now:?}");
        assert_eq!(
            cues(&project, asset),
            1,
            "the cue after three survives: {now:?}"
        );
        // Ripple-delete across the cut between "two" and "three": only silence goes.
        project
            .apply(Command::RippleDelete {
                start_us: 10_950 * MS,
                end_us: 11_150 * MS,
                tracks: None,
            })
            .unwrap();
        assert_eq!(said(&project, asset).join(" "), "one two three five six");
        assert_eq!(cues(&project, asset), 1);

        // Trimming the first clip's head drops "one" and nothing else.
        let first = project.track(narration).unwrap().clips[0].clone();
        project
            .apply(Command::Trim {
                track: narration,
                clip: first.id,
                start_us: first.start_us + 450 * MS,
                end_us: first.end_us(),
            })
            .unwrap();
        assert_eq!(said(&project, asset).join(" "), "two three five six");

        // Undo is going back to the earlier project: the whole take again, once.
        assert_eq!(said(&before, asset), ["one two three four five six"]);
        assert_eq!(cues(&before, asset), 1);
    }

    #[test]
    fn untimed_takes_say_nothing_derived_and_untimed_words_travel_with_a_neighbour() {
        let (mut project, narration, clip) = take();
        let asset = project.tracks[1].clips[0].asset_id;
        let mut alignment = project.alignments[&asset].clone();
        alignment.words[3].timing = Timing::Unavailable; // "four"
        project.set_alignment(asset, alignment).unwrap();
        project.split_clip(narration, clip, 11_450 * MS).unwrap();
        assert_eq!(said(&project, asset), ["one two three four", "five six"]);
        project.alignments.clear();
        let only = &project.track(narration).unwrap().clips[0];
        assert_eq!(project.spoken(only), None);
    }

    #[test]
    fn schema_8_halves_that_copied_the_whole_script_say_their_own_words_once_timed() {
        let (mut project, narration, clip) = take();
        let asset = project.tracks[1].clips[0].asset_id;
        let alignment = project.alignments[&asset].clone();
        project.alignments.clear();
        project.split_clip(narration, clip, 11_100 * MS).unwrap();
        let mut old = serde_json::to_value(&project).unwrap();
        old["schema_version"] = 8.into();
        let halves = old["tracks"][1]["clips"].as_array().unwrap();
        assert_eq!(halves.len(), 2);
        assert_eq!(
            halves[0]["performance"], halves[1]["performance"],
            "copied script"
        );
        let mut opened = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(said(&opened, asset).is_empty(), "untimed until aligned");
        opened.set_alignment(asset, alignment).unwrap();
        assert_eq!(said(&opened, asset), ["one two", "three four five six"]);
    }

    /// A two-sentence take with a picture over it, linked to nothing.
    fn two_sentences() -> (Project, Uuid, Uuid, Uuid) {
        let mut project = Project::new("Cut");
        let asset = Uuid::new_v4();
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: "take.wav".into(),
                duration_us: Some(4 * S),
                sound: None,
            })
            .unwrap();
        let text = "First one. Second one!".to_owned();
        let heard: Vec<Heard> = ["First", "one.", "Second", "one!"]
            .iter()
            .enumerate()
            .map(|(i, w)| Heard {
                word: (*w).into(),
                start_us: i as Micros * S,
                end_us: i as Micros * S + S / 2,
            })
            .collect();
        let words = align(&text, &heard);
        project
            .set_alignment(
                asset,
                Alignment {
                    text,
                    fingerprint: "f".into(),
                    words,
                },
            )
            .unwrap();
        let narration = project.tracks[1].id;
        let clip = project
            .insert_clip(narration, Media::Audio, Clip::new(asset, 0, 0, 4 * S))
            .unwrap();
        let video = project.tracks[0].id;
        project
            .insert_clip(video, Media::Video, Clip::new(Uuid::new_v4(), 0, 0, 4 * S))
            .unwrap();
        (project, asset, narration, clip)
    }

    #[test]
    fn sentence_retake_keeps_the_other_audio_and_cues_or_changes_nothing() {
        use crate::{ClipAt, Speaker, TurnTiming};
        let (mut project, asset, track, clip) = two_sentences();
        let role = Speaker::new("Host".into(), Some("voice".into()));
        project.set_speaker(role.clone()).unwrap();
        let mut original = Performance::from_text("First one. Second one!");
        original.insert_cue(17, Cue::Breath).unwrap();
        let line = &mut project.track_mut(track).unwrap().clips[0];
        line.speaker_id = Some(role.id);
        line.performance = Some(original);
        let selection = project.sentence(ClipAt { track, clip }, 0).unwrap();
        assert_eq!(selection.script.plain_text(), "First one.");
        let before = project.clone();
        let replacement = Asset {
            id: Uuid::new_v4(),
            name: "Replacement".into(),
            file: "new.wav".into(),
            duration_us: Some(2 * S),
            kind: AssetKind::Audio,
            sound: None,
        };
        let replace = |project: &mut Project, timing| {
            project.replace_sentence(
                &selection,
                replacement.clone(),
                (Performance::from_text("Changed."), Direction::default()),
                "voice".into(),
                timing,
            )
        };
        assert!(replace(&mut project, TurnTiming::Keep).is_err());
        assert_eq!(project, before);
        replace(&mut project, TurnTiming::Ripple).unwrap();
        let clips = &project.track(track).unwrap().clips;
        assert_eq!(clips[0].speaker_id, Some(role.id));
        assert_eq!(clips[1].asset_id, asset);
        assert_eq!(clips[1].source_in_us, 1_750 * MS);
        assert_eq!(clips[1].start_us, 2 * S);
        assert_eq!(cues(&project, asset), 1);
        assert!(replace(&mut project, TurnTiming::Ripple).is_err());
    }

    #[test]
    fn aligned_phrase_on_a_split_fast_source_preserves_timing_and_curves() {
        use crate::{ClipAt, GainPoint, TurnTiming};
        let (mut project, asset, track, clip) = two_sentences();
        let right = project.split_clip(track, clip, 750 * MS).unwrap();
        let line = &mut project.track_mut(track).unwrap().clips[1];
        line.speed = 2.;
        line.duration_us /= 2;
        line.automation = vec![
            GainPoint {
                source_us: 0,
                level: 0.,
                bend: 0.4,
            },
            GainPoint {
                source_us: 4 * S,
                level: 1.,
                bend: 0.,
            },
        ];
        let at = ClipAt { track, clip: right };
        let phrase = project.phrase(at, 1, 1).unwrap();
        assert_eq!(phrase.script.plain_text(), "Second");
        let duration = phrase.end_us - phrase.start_us;
        assert_eq!(duration, 500 * MS);
        let replacement = Asset {
            id: Uuid::new_v4(),
            kind: AssetKind::Audio,
            name: "New".into(),
            file: "next.wav".into(),
            duration_us: Some(525 * MS),
            sound: None,
        };
        let before = project.clone();
        let apply = |project: &mut Project, fit| {
            project.replace_sentence(
                &phrase.fit(fit),
                replacement.clone(),
                (phrase.script.clone(), Direction::default()),
                "Ryan".into(),
                TurnTiming::Keep,
            )
        };
        assert!(apply(&mut project, 100 * MS).is_err());
        assert_eq!(project, before);
        apply(&mut project, duration).unwrap();
        let clips = &project.track(track).unwrap().clips;
        assert_eq!(clips[2].speed, 1.05);
        assert_eq!(clips[2].automation.last().unwrap().source_us, 525 * MS);
        assert_eq!(clips[3].start_us, phrase.end_us);
        assert_eq!(clips[3].asset_id, asset);
        assert_eq!(
            project.spoken(&clips[3]).unwrap().words[0].start_us,
            1_875 * MS
        );
        assert_eq!(project.tracks[0], before.tracks[0]);
    }

    #[test]
    fn pause_moves_only_later_words_on_the_voice_lane() {
        let (mut project, asset, track, clip) = two_sentences();
        let at = crate::ClipAt { track, clip };
        let before = project.clone();
        assert!(project.change_pause(at, 0, 6 * S).is_err());
        assert_eq!(project, before);
        project.change_pause(at, 0, 200 * MS).unwrap();
        let said = project.spoken_by_asset(asset);
        assert_eq!(said[1].1.words[0].start_us, 700 * MS);
        assert_eq!(said[1].1.words[2].end_us, 3_200 * MS);
        assert_eq!(project.tracks[0], before.tracks[0]);
    }

    #[test]
    fn deleting_a_sentence_cuts_words_sound_and_picture_together() {
        let (mut project, asset, narration, clip) = two_sentences();
        let before = project.clone();
        let line = project.track(narration).unwrap().clips[0].clone();
        assert_eq!(line.id, clip);
        // "Second" (word 2) is in the second sentence: it starts halfway between "one." (ends
        // 1.5 s) and "Second" (2 s) and runs to the clip's end.
        assert_eq!(
            project.sentence_range(&line, 2).unwrap(),
            (2, 3, 1_750 * MS, 4 * S)
        );
        assert_eq!(
            project.sentence_range(&line, 0).unwrap(),
            (0, 1, 0, 1_750 * MS)
        );
        let (_, _, start, end) = project.sentence_range(&line, 3).unwrap();
        project
            .apply(Command::RippleDelete {
                start_us: start,
                end_us: end,
                tracks: None,
            })
            .unwrap();
        assert_eq!(said(&project, asset), ["First one"]);
        assert_eq!(
            project.tracks[0].clips[0].duration_us,
            1_750 * MS,
            "picture cut too"
        );
        // Keeping the gap leaves later work where it was.
        let mut kept = before.clone();
        let (_, _, start, end) = kept.sentence_range(&line, 0).unwrap();
        kept.apply(Command::LiftRange {
            start_us: start,
            end_us: end,
        })
        .unwrap();
        assert_eq!(said(&kept, asset), ["Second one"]);
        assert_eq!(kept.tracks[1].clips[0].start_us, 1_750 * MS);
        assert_eq!(kept.duration_us(), 4 * S);
        assert_eq!(
            said(&before, asset),
            ["First one Second one"],
            "undo is the earlier project"
        );
    }

    #[test]
    fn estimated_words_ask_for_a_manual_selection() {
        let (mut project, asset, narration, _) = two_sentences();
        let mut alignment = project.alignments[&asset].clone();
        alignment.words[1].timing = Timing::Uncertain {
            start_us: S,
            end_us: S + S / 2,
        };
        project.set_alignment(asset, alignment).unwrap();
        let line = project.track(narration).unwrap().clips[0].clone();
        assert!(project.sentence_range(&line, 0).is_err());
        assert!(
            project.sentence_range(&line, 2).is_err(),
            "the cut borders an estimated word"
        );
        assert!(project.sentence_range(&line, 9).is_err());
    }

    #[test]
    fn moving_a_range_reorders_lines_and_keeps_scenes_whole() {
        let (mut project, asset, narration, clip) = two_sentences();
        project.split_clip(narration, clip, 1_750 * MS).unwrap();
        project
            .apply(Command::AddScene {
                name: "All".into(),
                start_us: 0,
                end_us: 4 * S,
                id: None,
            })
            .unwrap();
        // Move the second sentence before the first.
        project
            .apply(Command::MoveRange {
                start_us: 1_750 * MS,
                end_us: 4 * S,
                to_us: 0,
            })
            .unwrap();
        assert_eq!(said(&project, asset), ["Second one", "First one"]);
        assert_eq!(project.duration_us(), 4 * S);
        assert_eq!(
            (project.scenes[0].start_us, project.scenes[0].end_us),
            (0, 4 * S)
        );
        assert_eq!(project.tracks[0].clips.len(), 2, "picture moved with it");
        // A range crossing a scene edge is refused.
        project
            .apply(Command::SplitScene {
                scene: project.scenes[0].id,
                at_us: 2 * S,
                right: None,
            })
            .unwrap();
        assert!(
            project
                .apply(Command::MoveRange {
                    start_us: S,
                    end_us: 3 * S,
                    to_us: 4 * S
                })
                .is_err()
        );
        assert!(
            project
                .apply(Command::MoveRange {
                    start_us: S,
                    end_us: 3 * S,
                    to_us: 2 * S
                })
                .is_err(),
            "the destination is inside the range"
        );
    }
}

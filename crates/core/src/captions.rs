//! Captions from timed words. Cues are grouped from what each speech clip says (see
//! [`crate::spoken`]): a new cue starts at a new speaker or take, after a sentence, after a pause,
//! or when the cue would run past two lines or six seconds. A correction is stored against the
//! words a cue covers (take, text range and word count), not its time, so it survives edits
//! elsewhere on the timeline; once a cut or retake changes those words, the correction no longer
//! matches any cue and is reported as stale instead of being shown on the wrong words.

use crate::{EditError, Micros, Project, TrackKind};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use uuid::Uuid;

/// Characters per caption line, and lines per cue.
pub const LINE_CHARS: usize = 42;
pub const MAX_LINES: usize = 2;
const MAX_CUE_US: Micros = 6_000_000;
const PAUSE_US: Micros = 700_000;

/// How burned-in captions look. Off unless turned on; presets stay restrained.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub burn_in: bool,
    pub preset: Preset,
    pub position: Position,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// White text with a soft dark edge.
    #[default]
    Clean,
    /// White text on a translucent dark box.
    Boxed,
    /// Boxed and a size larger, for small screens.
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    #[default]
    Bottom,
    Top,
}

impl Style {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The cue on screen at `t`: the latest one to start among those running at `t`.
pub fn cue_at(cues: &[Cue], t: Micros) -> Option<&Cue> {
    cues.iter()
        .filter(|c| c.start_us <= t && t < c.end_us)
        .max_by_key(|c| c.start_us)
}

/// Which words a cue covers: a take, a byte range of its text and how many words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CueKey {
    pub asset: Uuid,
    pub start: usize,
    pub end: usize,
    pub words: usize,
}

/// A person's wording for the cue with `key`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    pub key: CueKey,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Cue {
    pub key: CueKey,
    pub start_us: Micros,
    pub end_us: Micros,
    pub speaker: Option<String>,
    /// Lines separated by `\n`.
    pub text: String,
    pub corrected: bool,
    /// Some of its words have estimated times.
    pub estimated: bool,
}

struct Placed {
    asset: Uuid,
    speaker: Option<Uuid>,
    start: usize,
    end: usize,
    start_us: Micros,
    end_us: Micros,
    shown: String,
    sentence_end: bool,
    heard: bool,
}

fn opening(c: char) -> bool {
    matches!(
        c,
        '"' | '“' | '‘' | '(' | '[' | '¿' | '¡' | '«' | '„' | '「' | '『'
    )
}

fn closing(c: char) -> bool {
    matches!(
        c,
        '.' | ','
            | '!'
            | '?'
            | ';'
            | ':'
            | '…'
            | '"'
            | '”'
            | '’'
            | ')'
            | ']'
            | '»'
            | '。'
            | '、'
            | '！'
            | '？'
            | '」'
            | '』'
    )
}

/// Greedy lines of at most [`LINE_CHARS`] characters; a longer word gets a line of its own.
fn wrap(words: &[&str]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in words {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= LINE_CHARS => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push((*word).to_owned()),
        }
    }
    lines
}

impl Project {
    /// The caption cues in timeline order, with corrections applied, and the corrections that no
    /// longer match any cue.
    pub fn captions(&self) -> (Vec<Cue>, Vec<&Correction>) {
        let placed = self.placed_words();

        let mut groups: Vec<Vec<&Placed>> = Vec::new();
        for word in &placed {
            let fits = groups.last().is_some_and(|group| {
                let last = group[group.len() - 1];
                let mut shown: Vec<&str> = group.iter().map(|w| w.shown.as_str()).collect();
                shown.push(&word.shown);
                last.asset == word.asset
                    && last.speaker == word.speaker
                    && !last.sentence_end
                    && word.start > last.start
                    && word.start_us.saturating_sub(last.end_us) < PAUSE_US
                    && word.end_us.saturating_sub(group[0].start_us) <= MAX_CUE_US
                    && wrap(&shown).len() <= MAX_LINES
            });
            if fits {
                groups.last_mut().expect("checked").push(word);
            } else {
                groups.push(vec![word]);
            }
        }
        let mut used = std::collections::HashSet::new();
        let cues = groups
            .into_iter()
            .map(|group| {
                let (first, last) = (group[0], group[group.len() - 1]);
                let key = CueKey {
                    asset: first.asset,
                    start: first.start,
                    end: last.end,
                    words: group.len(),
                };
                let correction = self.caption_corrections.iter().find(|c| c.key == key);
                if correction.is_some() {
                    used.insert(key);
                }
                let shown: Vec<&str> = group.iter().map(|w| w.shown.as_str()).collect();
                Cue {
                    key,
                    start_us: first.start_us,
                    end_us: last.end_us.max(first.start_us + 1_000),
                    speaker: first
                        .speaker
                        .and_then(|id| self.cast.iter().find(|s| s.id == id))
                        .map(|s| s.name.clone()),
                    text: correction.map_or_else(|| wrap(&shown).join("\n"), |c| c.text.clone()),
                    corrected: correction.is_some(),
                    estimated: group.iter().any(|word| !word.heard),
                }
            })
            .collect();
        let stale = self
            .caption_corrections
            .iter()
            .filter(|c| !used.contains(&c.key))
            .collect();
        (cues, stale)
    }

    /// Takes heard on the speech tracks that have no timed words, so no captions, in time order.
    pub fn untimed_speech(&self) -> Vec<Uuid> {
        let speech = |t: &&crate::Track| {
            matches!(t.kind, TrackKind::Narration | TrackKind::Recording) && !t.muted
        };
        let tracks = self.tracks.iter().filter(speech);
        let mut clips: Vec<_> = tracks
            .flat_map(|t| &t.clips)
            .filter(|clip| self.spoken(clip).is_none())
            .map(|clip| (clip.start_us, clip.asset_id))
            .collect();
        clips.sort_unstable();
        let mut seen = std::collections::HashSet::new();
        clips.retain(|(_, asset)| seen.insert(*asset));
        clips.into_iter().map(|(_, asset)| asset).collect()
    }

    /// Every word of every audible speech clip, with the punctuation shown around it, in time
    /// order.
    fn placed_words(&self) -> Vec<Placed> {
        let mut placed: Vec<Placed> = Vec::new();
        for track in self
            .tracks
            .iter()
            .filter(|t| matches!(t.kind, TrackKind::Narration | TrackKind::Recording) && !t.muted)
        {
            for clip in &track.clips {
                let Some(spoken) = self.spoken(clip) else {
                    continue;
                };
                let Some(alignment) = self.alignments.get(&clip.asset_id) else {
                    continue;
                };
                let text = alignment.text.as_str();
                let all = &alignment.words;
                for word in &spoken.words {
                    let index = all.iter().position(|w| w.start == word.start);
                    let next = index
                        .and_then(|i| all.get(i + 1))
                        .map_or(text.len(), |w| w.start);
                    let before = index
                        .and_then(|i| i.checked_sub(1))
                        .map_or(0, |i| all[i].end);
                    // Opening marks touching a word lead it; everything else between two words
                    // (closing marks, dashes, ampersands) trails the first.
                    let lead = |gap: &str| -> usize {
                        gap.chars()
                            .rev()
                            .take_while(|c| opening(*c))
                            .map(char::len_utf8)
                            .sum()
                    };
                    let gap_before = &text[before..word.start];
                    let gap_after = &text[word.end..next];
                    let own_lead = &gap_before[gap_before.len() - lead(gap_before)..];
                    let trail = gap_after[..gap_after.len() - lead(gap_after)].trim();
                    placed.push(Placed {
                        asset: clip.asset_id,
                        speaker: clip.speaker_id.or(track.speaker_id),
                        start: word.start,
                        end: word.end,
                        start_us: word.start_us,
                        end_us: word.end_us,
                        heard: word.heard,
                        sentence_end: trail
                            .chars()
                            .any(|c| matches!(c, '.' | '!' | '?' | '…' | '。' | '！' | '？')),
                        shown: format!(
                            "{own_lead}{}{}{trail}",
                            &text[word.start..word.end],
                            if trail.starts_with(|c: char| closing(c)) || trail.is_empty() {
                                ""
                            } else {
                                " "
                            }
                        ),
                    });
                }
            }
        }
        placed.sort_by_key(|p| (p.start_us, p.end_us));
        placed
    }

    /// Sets or, with `None`, clears the wording of the cue covering `key`'s words.
    pub(crate) fn correct_caption(
        &mut self,
        key: CueKey,
        text: Option<String>,
    ) -> Result<(), EditError> {
        self.caption_corrections.retain(|c| c.key != key);
        if let Some(text) = text {
            let correction = Correction {
                key,
                text: text.trim().to_owned(),
            };
            validate_correction(self, &correction)?;
            self.caption_corrections.push(correction);
        }
        Ok(())
    }

    pub(crate) fn validate_captions(&self) -> Result<(), EditError> {
        self.caption_corrections
            .iter()
            .try_for_each(|c| validate_correction(self, c))
    }
}

fn validate_correction(project: &Project, correction: &Correction) -> Result<(), EditError> {
    let text = &correction.text;
    let lines_ok = !text.trim().is_empty()
        && text.chars().count() <= 500
        && text.lines().all(|line| !line.trim().is_empty());
    if !lines_ok {
        return Err(EditError::Invalid(
            "A caption needs some words, up to 500 characters, with no empty lines.".into(),
        ));
    }
    if project.asset(correction.key.asset).is_none() || correction.key.start > correction.key.end {
        return Err(EditError::Invalid(
            "That caption's words are missing.".into(),
        ));
    }
    Ok(())
}

/// Microseconds to `HH:MM:SS` plus milliseconds after `separator`, rounded to the nearest
/// millisecond.
fn stamp(us: Micros, separator: char) -> String {
    let ms = (us + 500) / 1_000;
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1_000 % 60,
        ms % 1_000
    )
}

/// `SubRip`: numbered cues, comma milliseconds, speaker names left out.
pub fn srt(cues: &[Cue]) -> String {
    let mut out = String::new();
    for (n, cue) in cues.iter().enumerate() {
        let _ = write!(
            out,
            "{}\n{} --> {}\n{}\n\n",
            n + 1,
            stamp(cue.start_us, ','),
            stamp(cue.end_us, ','),
            cue.text
        );
    }
    out
}

/// `WebVTT`: dot milliseconds, speakers as voice spans, `&`, `<` and `>` escaped.
pub fn vtt(cues: &[Cue]) -> String {
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        let voice = cue
            .speaker
            .as_deref()
            .map(|name| format!("<v {}>", escape(name)))
            .unwrap_or_default();
        let _ = write!(
            out,
            "{} --> {}\n{voice}{}\n\n",
            stamp(cue.start_us, '.'),
            stamp(cue.end_us, '.'),
            escape(&cue.text)
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::{Alignment, Heard, align};
    use crate::{Asset, AssetKind, Clip, Command, Media, Speaker};

    const MS: Micros = 1_000;
    const S: Micros = 1_000_000;

    /// One take per speaker: each word 300 ms with 100 ms between, from `at` on the timeline.
    fn speak(project: &mut Project, track: Uuid, speaker: Uuid, text: &str, at: Micros) -> Uuid {
        let asset = Uuid::new_v4();
        let count = crate::align::words(text).len() as Micros;
        project
            .add_asset(Asset {
                id: asset,
                name: "Take".into(),
                kind: AssetKind::Audio,
                file: format!("{asset}.wav"),
                duration_us: Some(count * 400 * MS + S),
                sound: None,
            })
            .unwrap();
        let heard: Vec<Heard> = crate::align::words(text)
            .iter()
            .enumerate()
            .map(|(i, (_, _, w))| Heard {
                word: w.clone(),
                start_us: i as Micros * 400 * MS + 1_500,
                end_us: i as Micros * 400 * MS + 300 * MS + 1_500,
            })
            .collect();
        let words = align(text, &heard);
        project
            .set_alignment(
                asset,
                Alignment {
                    text: text.into(),
                    fingerprint: "f".into(),
                    words,
                },
            )
            .unwrap();
        let mut clip = Clip::new(asset, at, 0, count * 400 * MS);
        clip.speaker_id = Some(speaker);
        project.insert_clip(track, Media::Audio, clip).unwrap();
        asset
    }

    fn project() -> (Project, Uuid, Uuid) {
        let mut project = Project::new("Captions");
        let ava = Speaker::new("Ava <host>".into(), None);
        let ben = Speaker::new("Ben".into(), None);
        let (a, b) = (ava.id, ben.id);
        project.set_speaker(ava).unwrap();
        project.set_speaker(ben).unwrap();
        let first = project.tracks[1].id;
        let second = project.add_track(TrackKind::Narration, "Ben").unwrap();
        let ava_take = speak(
            &mut project,
            first,
            a,
            "Welcome to the café, où l'on parle «français» & English. Ready?",
            S,
        );
        let ben_take = speak(
            &mut project,
            second,
            b,
            "Yes — let's begin the long tour of the new dashboard features today.",
            6 * S,
        );
        (project, ava_take, ben_take)
    }

    fn reference(name: &str) -> String {
        std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../fixtures/captions")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn cues_match_reference_srt_and_webvtt() {
        let (project, _, _) = project();
        let (cues, stale) = project.captions();
        assert_eq!(stale, Vec::<&Correction>::new());
        assert_eq!(srt(&cues), reference("reference.srt"));
        assert_eq!(vtt(&cues), reference("reference.vtt"));
        assert_eq!(
            stamp(1_499, ','),
            "00:00:00,001",
            "half a millisecond rounds up"
        );
        assert_eq!(stamp(3_600_000_000 + 61_000_499, '.'), "01:01:01.000");
    }

    #[test]
    fn corrections_survive_edits_elsewhere_and_go_stale_when_their_words_change() {
        let (mut project, ava, ben) = project();
        let (cues, _) = project.captions();
        let welcome = cues.iter().find(|c| c.key.asset == ava).unwrap().key;
        let tour = cues.iter().find(|c| c.key.asset == ben).unwrap().key;
        for (key, text) in [(welcome, "Welcome to the café"), (tour, "Yes, let's begin")] {
            project
                .apply(Command::CaptionText {
                    key,
                    text: Some(text.into()),
                })
                .unwrap();
        }
        // Cutting time out between the speakers moves Ben earlier but keeps his words.
        project
            .apply(Command::RippleDelete {
                start_us: 5_500 * MS,
                end_us: 5_900 * MS,
                tracks: None,
            })
            .unwrap();
        let (cues, stale) = project.captions();
        assert!(
            cues.iter()
                .any(|c| c.key == tour && c.corrected && c.text == "Yes, let's begin")
        );
        assert!(cues.iter().any(|c| c.key == welcome && c.corrected));
        assert_eq!(stale, Vec::<&Correction>::new());
        // Cutting "the" out of Ava's first cue changes its words: that correction goes stale.
        project
            .apply(Command::RippleDelete {
                start_us: S + 800 * MS,
                end_us: S + 1_150 * MS,
                tracks: None,
            })
            .unwrap();
        let (cues, stale) = project.captions();
        assert!(cues.iter().all(|c| c.key != welcome));
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].key, welcome);
        assert!(
            cues.iter().any(|c| c.key == tour && c.corrected),
            "Ben's correction kept"
        );
        assert!(
            project
                .apply(Command::CaptionText {
                    key: tour,
                    text: Some("  \n ".into())
                })
                .is_err()
        );
    }
}

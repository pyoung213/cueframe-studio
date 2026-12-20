//! Word timings for speech: which span of a passage's text is heard when in its audio. Times are
//! relative to the start of the audio file, not the timeline, so they survive edits that move or
//! trim clips. An alignment belongs to one asset and records a fingerprint of the audio it was
//! made from; when the audio changes, the alignment no longer applies.

use crate::{EditError, Micros, Project};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A word a recogniser heard, with its time in the audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub word: String,
    pub start_us: Micros,
    pub end_us: Micros,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "timing", rename_all = "snake_case")]
pub enum Timing {
    /// The recogniser heard this word here.
    Heard { start_us: Micros, end_us: Micros },
    /// Estimated: heard as a different word, or placed between heard neighbours.
    Uncertain { start_us: Micros, end_us: Micros },
    /// No basis for a time.
    Unavailable,
}

impl Timing {
    pub fn range(self) -> Option<(Micros, Micros)> {
        match self {
            Self::Heard { start_us, end_us } | Self::Uncertain { start_us, end_us } => {
                Some((start_us, end_us))
            }
            Self::Unavailable => None,
        }
    }
}

/// One word of the text: its byte range and when it is spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    #[serde(flatten)]
    pub timing: Timing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alignment {
    /// The text the words index into.
    pub text: String,
    /// Identifies the audio the timings were measured on.
    pub fingerprint: String,
    pub words: Vec<Word>,
}

/// Silence between words at least this long counts as a pause.
pub const PAUSE_US: Micros = 250_000;
const MAX_WORDS: usize = 20_000;

/// The words of `text`: byte ranges and a comparable form. Letters, digits and marks join into
/// words, as do apostrophes and hyphens between them; everything else separates.
pub fn words(text: &str) -> Vec<(usize, usize, String)> {
    let mut found = Vec::new();
    let mut start = None;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(at, c)) in chars.iter().enumerate() {
        let joins = matches!(c, '\'' | '’' | '-')
            && start.is_some()
            && chars.get(i + 1).is_some_and(|&(_, n)| n.is_alphanumeric());
        if c.is_alphanumeric() || is_mark(c) || joins {
            start.get_or_insert(at);
        } else if let Some(from) = start.take() {
            found.push((from, at, comparable(&text[from..at])));
        }
    }
    if let Some(from) = start {
        found.push((from, text.len(), comparable(&text[from..])));
    }
    found
}

/// Combining marks, so a decomposed "é" stays one word.
pub(crate) fn is_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

fn comparable(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[derive(Clone, Copy)]
enum Step {
    Same,
    Changed,
    Missing,
    Extra,
}

/// Times each word of `text` from what was heard. Repeated words are told apart by order: the
/// match is the cheapest edit between the two word sequences. A word heard differently keeps
/// that time but is uncertain; a word not heard between two timed words gets an uncertain share
/// of the gap; words with no timed neighbour on one side are unavailable.
pub fn align(text: &str, heard: &[Heard]) -> Vec<Word> {
    let reference = words(text);
    // Split heard entries that hold several words, sharing their time by length.
    let mut tokens: Vec<(String, Micros, Micros)> = Vec::new();
    for h in heard {
        let parts = words(&h.word);
        let total: usize = parts.iter().map(|p| p.2.chars().count().max(1)).sum();
        let span = h.end_us.saturating_sub(h.start_us);
        let mut at = h.start_us;
        let mut used = 0;
        for (_, _, part) in parts {
            used += part.chars().count().max(1);
            let end = h.start_us + span * used as u64 / total.max(1) as u64;
            tokens.push((part, at, end));
            at = end;
        }
    }
    // Times never run backwards.
    let mut last = 0;
    for token in &mut tokens {
        token.1 = token.1.max(last);
        token.2 = token.2.max(token.1);
        last = token.2;
    }
    let (n, m) = (reference.len().min(MAX_WORDS), tokens.len().min(MAX_WORDS));
    let mut cost = vec![0u32; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in 0..=n {
        cost[at(i, 0)] = i as u32;
    }
    for j in 0..=m {
        cost[at(0, j)] = j as u32;
    }
    for i in 1..=n {
        for j in 1..=m {
            let same = reference[i - 1].2 == tokens[j - 1].0;
            cost[at(i, j)] = (cost[at(i - 1, j - 1)] + u32::from(!same))
                .min(cost[at(i - 1, j)] + 1)
                .min(cost[at(i, j - 1)] + 1);
        }
    }
    let mut steps = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        let here = cost[at(i, j)];
        if i > 0 && j > 0 {
            let same = reference[i - 1].2 == tokens[j - 1].0;
            if here == cost[at(i - 1, j - 1)] + u32::from(!same) {
                steps.push(if same { Step::Same } else { Step::Changed });
                i -= 1;
                j -= 1;
                continue;
            }
        }
        if i > 0 && here == cost[at(i - 1, j)] + 1 {
            steps.push(Step::Missing);
            i -= 1;
        } else {
            steps.push(Step::Extra);
            j -= 1;
        }
    }
    steps.reverse();
    let mut timed: Vec<Option<Timing>> = Vec::with_capacity(reference.len());
    let mut token = 0;
    for step in steps {
        match step {
            Step::Same | Step::Changed => {
                let (_, start_us, end_us) = tokens[token];
                token += 1;
                timed.push(Some(if matches!(step, Step::Same) {
                    Timing::Heard { start_us, end_us }
                } else {
                    Timing::Uncertain { start_us, end_us }
                }));
            }
            Step::Missing => timed.push(None),
            Step::Extra => token += 1,
        }
    }
    timed.resize(reference.len(), None);
    fill_gaps(&reference, &mut timed);
    reference
        .iter()
        .zip(timed)
        .map(|(&(start, end, _), timing)| Word {
            start,
            end,
            timing: timing.unwrap_or(Timing::Unavailable),
        })
        .collect()
}

/// Shares the silence between two timed words among the unheard words in it, by length.
fn fill_gaps(reference: &[(usize, usize, String)], timed: &mut [Option<Timing>]) {
    let mut i = 0;
    while i < timed.len() {
        if timed[i].is_some() {
            i += 1;
            continue;
        }
        let first = i;
        while i < timed.len() && timed[i].is_none() {
            i += 1;
        }
        let before = first
            .checked_sub(1)
            .and_then(|b| timed[b])
            .and_then(Timing::range);
        let after = timed.get(i).copied().flatten().and_then(Timing::range);
        let (Some((_, from)), Some((to, _))) = (before, after) else {
            continue;
        };
        let lengths: Vec<u64> = reference[first..i]
            .iter()
            .map(|w| w.2.chars().count().max(1) as u64)
            .collect();
        let total: u64 = lengths.iter().sum();
        let span = to.saturating_sub(from);
        let mut at = from;
        let mut used = 0;
        for (slot, length) in timed[first..i].iter_mut().zip(lengths) {
            used += length;
            let end = from + span * used / total;
            *slot = Some(Timing::Uncertain {
                start_us: at,
                end_us: end,
            });
            at = end;
        }
    }
}

impl Alignment {
    /// Gaps of at least [`PAUSE_US`] between timed words, in the audio's time.
    pub fn pauses(&self) -> Vec<(Micros, Micros)> {
        self.words
            .iter()
            .filter_map(|w| w.timing.range())
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[1].0.saturating_sub(pair[0].1) >= PAUSE_US)
            .map(|pair| (pair[0].1, pair[1].0))
            .collect()
    }

    fn validate(&self, duration_us: Option<Micros>) -> Result<(), EditError> {
        let mut text_end = 0;
        let mut time_end = 0;
        for word in &self.words {
            let spans = word.start < word.end
                && word.start >= text_end
                && self.text.is_char_boundary(word.start)
                && self.text.is_char_boundary(word.end)
                && word.end <= self.text.len();
            if !spans {
                return invalid("Word timings must cover the text in order.");
            }
            text_end = word.end;
            if let Some((start, end)) = word.timing.range() {
                if start < time_end || end < start || duration_us.is_some_and(|d| end > d) {
                    return invalid("Word times must run forward within the audio.");
                }
                time_end = end;
            }
        }
        Ok(())
    }
}

fn invalid<T>(message: &str) -> Result<T, EditError> {
    Err(EditError::Invalid(message.to_owned()))
}

impl Project {
    /// The word timings for `asset`, if they were measured on the audio with `fingerprint`.
    /// Timings measured on audio that has since been replaced are not returned.
    pub fn alignment(&self, asset: Uuid, fingerprint: &str) -> Option<&Alignment> {
        self.alignments
            .get(&asset)
            .filter(|a| a.fingerprint == fingerprint)
    }

    pub fn set_alignment(&mut self, asset: Uuid, alignment: Alignment) -> Result<(), EditError> {
        let duration = self
            .asset(asset)
            .ok_or_else(|| EditError::Invalid("This media is missing.".into()))?
            .duration_us;
        alignment.validate(duration)?;
        self.alignments.insert(asset, alignment);
        Ok(())
    }

    pub(crate) fn validate_alignments(&self) -> Result<(), EditError> {
        for (asset, alignment) in &self.alignments {
            let Some(found) = self.asset(*asset) else {
                return invalid("Word timings must belong to media in the library.");
            };
            alignment.validate(found.duration_us)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(list: &[(&str, Micros, Micros)]) -> Vec<Heard> {
        list.iter()
            .map(|&(word, start_us, end_us)| Heard {
                word: word.into(),
                start_us,
                end_us,
            })
            .collect()
    }

    fn spoken<'a>(text: &'a str, words: &[Word]) -> Vec<(&'a str, Option<(Micros, Micros)>)> {
        words
            .iter()
            .map(|w| (&text[w.start..w.end], w.timing.range()))
            .collect()
    }

    #[test]
    fn repeated_words_and_unicode_map_to_their_own_spans_in_order() {
        let text = "The café, the CAFÉ — naïve “ok”; don't stop 🎬 the end.";
        let words = align(
            text,
            &heard(&[
                (" The", 0, 100),
                (" cafe", 100, 400),
                (" the", 500, 600),
                (" café.", 600, 900),
                (" naïve", 1_000, 1_400),
                (" OK", 1_400, 1_600),
                (" don't", 1_700, 2_000),
                (" stop", 2_000, 2_300),
                (" the", 2_400, 2_500),
                (" end", 2_500, 2_900),
            ]),
        );
        assert_eq!(
            spoken(text, &words),
            [
                ("The", Some((0, 100))),
                ("café", Some((100, 400))),
                ("the", Some((500, 600))),
                ("CAFÉ", Some((600, 900))),
                ("naïve", Some((1_000, 1_400))),
                ("ok", Some((1_400, 1_600))),
                ("don't", Some((1_700, 2_000))),
                ("stop", Some((2_000, 2_300))),
                ("the", Some((2_400, 2_500))),
                ("end", Some((2_500, 2_900))),
            ]
        );
        // "cafe" was heard without its accent: kept, but uncertain.
        assert!(matches!(words[1].timing, Timing::Uncertain { .. }));
        assert!(matches!(words[3].timing, Timing::Heard { .. }));
        let mut last = 0;
        for word in &words {
            let (start, end) = word.timing.range().unwrap();
            assert!(start >= last && end >= start);
            last = end;
        }
    }

    #[test]
    fn unheard_words_are_estimated_between_neighbours_or_marked_unavailable() {
        let text = "well so then we go home now";
        // The recogniser missed "well so", "go" and "now", and heard "home" twice.
        let words = align(
            text,
            &heard(&[
                ("then", 1_000, 1_200),
                ("we", 1_300, 1_400),
                ("home", 2_000, 2_400),
                ("home", 2_400, 2_800),
            ]),
        );
        let timings: Vec<Timing> = words.iter().map(|w| w.timing).collect();
        assert_eq!(timings[0], Timing::Unavailable);
        assert_eq!(timings[1], Timing::Unavailable);
        assert_eq!(
            timings[4],
            Timing::Uncertain {
                start_us: 1_400,
                end_us: 2_000
            }
        );
        assert!(matches!(timings[5], Timing::Heard { .. }));
        assert!(
            matches!(timings[6], Timing::Uncertain { .. }),
            "the second home stands in"
        );
        assert_eq!(align("", &heard(&[("hi", 0, 1)])), vec![]);
        assert!(
            align("nothing heard", &[])
                .iter()
                .all(|w| w.timing == Timing::Unavailable)
        );
    }

    #[test]
    fn alignments_follow_their_audio_and_report_pauses() {
        let mut project = Project::new("Words");
        let asset = Uuid::new_v4();
        project
            .add_asset(crate::Asset {
                id: asset,
                name: "Take".into(),
                kind: crate::AssetKind::Audio,
                file: "take.wav".into(),
                duration_us: Some(3_000_000),
                sound: None,
            })
            .unwrap();
        let text = "one two three";
        let words = align(
            text,
            &heard(&[
                ("one", 0, 300_000),
                ("two", 400_000, 700_000),
                ("three", 1_200_000, 1_600_000),
            ]),
        );
        let alignment = Alignment {
            text: text.into(),
            fingerprint: "audio-1".into(),
            words,
        };
        assert_eq!(alignment.pauses(), [(700_000, 1_200_000)]);
        project.set_alignment(asset, alignment.clone()).unwrap();
        assert_eq!(project.alignment(asset, "audio-1"), Some(&alignment));
        assert_eq!(project.alignment(asset, "audio-2"), None, "replaced audio");
        let reread = Project::from_json(&project.to_json().unwrap()).unwrap();
        assert_eq!(reread.alignment(asset, "audio-1"), Some(&alignment));

        let mut past_end = alignment.clone();
        past_end.words[2].timing = Timing::Heard {
            start_us: 2_000_000,
            end_us: 4_000_000,
        };
        assert!(project.set_alignment(asset, past_end).is_err());
        let mut backwards = alignment;
        backwards.words.swap(0, 1);
        assert!(project.set_alignment(asset, backwards).is_err());
        assert!(
            project
                .set_alignment(
                    Uuid::new_v4(),
                    Alignment {
                        text: String::new(),
                        fingerprint: String::new(),
                        words: vec![],
                    }
                )
                .is_err()
        );
    }
}

//! What a project adds to a line when it is spoken: how words on its pronunciation list are said,
//! and how the line is delivered. The written line is never changed: Story, search and captions
//! keep it, the engine gets [`Direction::sent`], and the take remembers the direction it was made
//! with, so a later change can point out takes it would alter.

use crate::align::{self, Heard, Timing, Word};
use crate::performance::{Emotion, PITCH_RANGE, Part, Performance, Style};
use crate::{Clip, EditError, Micros, Project, invalid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_PRONUNCIATIONS: usize = 500;
pub const MAX_WORD_CHARS: usize = 100;
pub const MAX_SAY_CHARS: usize = 200;
pub const MAX_INSTRUCTION_CHARS: usize = 300;

/// A word, or a few words, and what the voice is given to read instead.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pronunciation {
    pub word: String,
    pub say: String,
    /// Only where the capitals match too.
    #[serde(default)]
    pub match_case: bool,
}

impl Pronunciation {
    fn validate(&self) -> Result<(), EditError> {
        let fits = |text: &str, most| {
            text.trim() == text
                && text.chars().any(char::is_alphanumeric)
                && text.chars().count() <= most
                && !text.chars().any(char::is_control)
        };
        if !fits(&self.word, MAX_WORD_CHARS) {
            return invalid("Write the word as it appears in the script, up to 100 characters.");
        }
        if !fits(&self.say, MAX_SAY_CHARS) {
            return invalid("Write how the word is said, up to 200 characters.");
        }
        Ok(())
    }

    /// Whether the two would claim the same words, leaving no way to tell which applies.
    fn clashes(&self, other: &Self) -> bool {
        self.match_case == other.match_case
            && if self.match_case {
                self.word == other.word
            } else {
                folded(&self.word) == folded(&other.word)
            }
    }
}

fn folded(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

/// How lines are delivered: prose direction for engines that follow it, and a feeling and pitch
/// under whatever a passage sets for itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delivery {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instruction: String,
    pub emotion: Emotion,
    pub pitch_semitones: f32,
}

impl Delivery {
    /// Starting points, by name. Their values are copied, then free to change.
    pub fn presets() -> [(&'static str, Self); 4] {
        let preset = |instruction: &str, emotion, pitch_semitones| Self {
            instruction: instruction.into(),
            emotion,
            pitch_semitones,
        };
        [
            (
                "Documentary",
                preset(
                    "Narrate like a documentary: measured, clear and unhurried.",
                    Emotion::Calm,
                    -1.0,
                ),
            ),
            (
                "Conversational",
                preset(
                    "Speak naturally, as if chatting with a friend.",
                    Emotion::Neutral,
                    0.0,
                ),
            ),
            (
                "Dramatic",
                preset(
                    "Build tension: deliberate, with weight on the important words.",
                    Emotion::Neutral,
                    -2.0,
                ),
            ),
            (
                "Instructional",
                preset(
                    "Teach clearly and patiently, at an even pace.",
                    Emotion::Neutral,
                    0.0,
                ),
            ),
        ]
    }

    /// The starting point these values still are, or "Custom".
    pub fn name(&self) -> &'static str {
        if self.is_plain() {
            return "None";
        }
        Self::presets()
            .iter()
            .find(|(_, preset)| preset == self)
            .map_or("Custom", |(name, _)| name)
    }

    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn validate(&self) -> Result<(), EditError> {
        if self.instruction.chars().count() > MAX_INSTRUCTION_CHARS {
            return invalid("Delivery direction holds up to 300 characters.");
        }
        if !PITCH_RANGE.contains(&self.pitch_semitones) {
            return invalid("Pitch goes from −6 to +6 semitones.");
        }
        Ok(())
    }

    /// A passage's own style over this delivery: its feeling wins, and its pitch adds, so an
    /// emphasized word still stands out.
    pub(crate) fn under(&self, style: Style) -> Style {
        Style {
            emotion: if style.emotion == Emotion::Neutral {
                self.emotion
            } else {
                style.emotion
            },
            pitch_semitones: (self.pitch_semitones + style.pitch_semitones)
                .clamp(*PITCH_RANGE.start(), *PITCH_RANGE.end()),
        }
    }
}

impl From<Style> for Delivery {
    fn from(style: Style) -> Self {
        Self {
            instruction: String::new(),
            emotion: style.emotion,
            pitch_semitones: style.pitch_semitones,
        }
    }
}

/// What the project added to one line: the pronunciations found in it and the delivery it got
/// from its speaker or the project. A line's own delivery stays in its [`Performance`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Direction {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pronunciations: Vec<Pronunciation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
}

/// Where a rule applies in the written words, in bytes.
struct Match<'a> {
    start: usize,
    end: usize,
    rule: &'a Pronunciation,
}

/// Finds whole-word matches from left to right, the longest rule first and one that minds
/// capitals before one that doesn't. What is said is never searched again, so rules cannot chain
/// or loop. A match that a cue falls inside is left as written.
fn matches<'a>(written: &Performance, rules: &'a [Pronunciation]) -> Vec<Match<'a>> {
    if rules.is_empty() {
        return Vec::new();
    }
    let text = written.plain_text();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let byte = |at: usize| chars.get(at).map_or(text.len(), |c| c.0);
    let mut cues = Vec::new();
    let mut offset = 0;
    for part in &written.parts {
        match part {
            Part::Text { text, .. } => offset += text.len(),
            Part::Cue { .. } => cues.push(offset),
        }
    }
    let mut order: Vec<(&Pronunciation, Vec<char>)> = rules
        .iter()
        .map(|r| (r, r.word.chars().collect()))
        .collect();
    order.sort_by_key(|(rule, word)| (std::cmp::Reverse(word.len()), !rule.match_case));
    let same = |rule: &Pronunciation, a: char, b: char| {
        a == b
            || a.is_whitespace() && b.is_whitespace()
            || !rule.match_case && a.to_lowercase().eq(b.to_lowercase())
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let hit = order.iter().find(|(rule, word)| {
            let end = at + word.len();
            end <= chars.len()
                && chars[at..end]
                    .iter()
                    .zip(word)
                    .all(|(&(_, c), &w)| same(rule, c, w))
                && whole(&chars, at, end)
                && !cues.iter().any(|&cue| cue > byte(at) && cue < byte(end))
        });
        if let Some((rule, word)) = hit {
            let end = at + word.len();
            found.push(Match {
                start: byte(at),
                end: byte(end),
                rule,
            });
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

/// Whether `start..end` isn't part of a longer word. Hyphens and apostrophes join words, except
/// in a possessive: “Siobhan's” holds “Siobhan”.
fn whole(chars: &[(usize, char)], start: usize, end: usize) -> bool {
    let letter = |at: Option<usize>| {
        at.and_then(|at| chars.get(at))
            .is_some_and(|&(_, c)| c.is_alphanumeric() || align::is_mark(c))
    };
    let joint = |at: Option<usize>| {
        at.and_then(|at| chars.get(at))
            .is_some_and(|&(_, c)| matches!(c, '-' | '\'' | '’'))
    };
    let before = start.checked_sub(1);
    let clear_before =
        !letter(Some(start)) || !(letter(before) || joint(before) && letter(start.checked_sub(2)));
    let possessive = chars.get(end).is_some_and(|c| c.1 != '-')
        && chars.get(end + 1).is_some_and(|c| matches!(c.1, 's' | 'S'))
        && !letter(Some(end + 2));
    let clear_after = !letter(end.checked_sub(1))
        || !letter(Some(end)) && (!(joint(Some(end)) && letter(Some(end + 1))) || possessive);
    clear_before && clear_after
}

impl Direction {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The line as the engine gets it. With nothing added it is the written line itself.
    pub fn sent(&self, written: &Performance) -> Performance {
        let mut sent = Self::said(written, &matches(written, &self.pronunciations));
        sent.delivery = written
            .delivery
            .clone()
            .or_else(|| self.delivery.clone())
            .filter(|delivery| !delivery.is_plain());
        sent
    }

    fn said(written: &Performance, found: &[Match]) -> Performance {
        let mut sent = written.clone();
        if found.is_empty() {
            return sent;
        }
        let mut from = 0;
        for part in &mut sent.parts {
            let Part::Text { text, .. } = part else {
                continue;
            };
            let to = from + text.len();
            let (mut out, mut at) = (String::new(), from);
            for hit in found.iter().filter(|m| m.start < to && m.end > from) {
                if hit.start >= from {
                    out.push_str(&text[at - from..hit.start - from]);
                    out.push_str(&hit.rule.say);
                }
                at = hit.end.min(to);
            }
            out.push_str(&text[at - from..]);
            *text = out;
            from = to;
        }
        sent.normalize();
        sent
    }

    /// Times the written words from what was heard. A word said another way takes the time of
    /// what was said for it when its own spelling wasn't heard.
    pub fn align(&self, written: &Performance, heard: &[Heard]) -> Vec<Word> {
        let text = written.plain_text();
        let mut words = align::align(&text, heard);
        let found = matches(written, &self.pronunciations);
        if found.is_empty() {
            return words;
        }
        let said = align::align(&Self::said(written, &found).plain_text(), heard);
        // How far what was said has run ahead of the writing, in bytes.
        let mut ahead = 0isize;
        for hit in &found {
            let start = hit.start.saturating_add_signed(ahead);
            let end = start + hit.rule.say.len();
            ahead += hit.rule.say.len() as isize - (hit.end - hit.start) as isize;
            let first = words.partition_point(|w| w.end <= hit.start);
            let last = words.partition_point(|w| w.start < hit.end);
            let heard_as_written = |w: &Word| matches!(w.timing, Timing::Heard { .. });
            if first == last || words[first..last].iter().all(heard_as_written) {
                continue;
            }
            let spoken: Vec<Timing> = said
                .iter()
                .filter(|w| w.end > start && w.start < end)
                .map(|w| w.timing)
                .collect();
            let times: Vec<_> = spoken.iter().filter_map(|t| t.range()).collect();
            let (Some(&(from, _)), Some(&(_, to))) = (times.first(), times.last()) else {
                continue;
            };
            // Never into the neighbours, whose times stand.
            let floor = words[..first].iter().rev().find_map(|w| w.timing.range());
            let ceiling = words[last..].iter().find_map(|w| w.timing.range());
            let from = from.max(floor.map_or(0, |t| t.1));
            let to = to.min(ceiling.map_or(Micros::MAX, |t| t.0));
            if from >= to {
                continue;
            }
            let sure =
                last - first == 1 && spoken.iter().all(|t| matches!(t, Timing::Heard { .. }));
            let total: usize = words[first..last].iter().map(|w| w.end - w.start).sum();
            let (mut used, mut at) = (0, from);
            for word in &mut words[first..last] {
                used += word.end - word.start;
                let end_us = from + (to - from) * used as u64 / total as u64;
                word.timing = if sure {
                    Timing::Heard {
                        start_us: at,
                        end_us,
                    }
                } else {
                    Timing::Uncertain {
                        start_us: at,
                        end_us,
                    }
                };
                at = end_us;
            }
        }
        words
    }
}

impl Project {
    /// What this project adds to `written` when `speaker` says it now. The speaker's own
    /// delivery, if one is set, takes the place of the project's.
    pub fn direction(&self, written: &Performance, speaker: Option<Uuid>) -> Direction {
        let found = matches(written, &self.pronunciations);
        let pronunciations = self
            .pronunciations
            .iter()
            .filter(|rule| found.iter().any(|hit| hit.rule == *rule))
            .cloned()
            .collect();
        let own = speaker
            .and_then(|id| self.cast.iter().find(|role| role.id == id))
            .map(|role| Delivery::from(role.delivery));
        let delivery = own
            .filter(|delivery| !delivery.is_plain())
            .unwrap_or_else(|| self.delivery.clone());
        Direction {
            pronunciations,
            delivery: (written.delivery.is_none() && !delivery.is_plain()).then_some(delivery),
        }
    }

    /// Whether a take was made before a change to the pronunciations or delivery that a new take
    /// of the same words would follow. Its sound stays as it is until someone makes that take.
    pub fn outdated(&self, clip: &Clip) -> bool {
        clip.performance
            .as_ref()
            .is_some_and(|written| self.direction(written, clip.speaker_id) != clip.direction)
    }

    /// How many takes on the timeline [`Self::outdated`] finds.
    pub fn outdated_takes(&self) -> usize {
        let clips = self.tracks.iter().flat_map(|track| &track.clips);
        clips.filter(|clip| self.outdated(clip)).count()
    }

    pub(crate) fn set_pronunciations(
        &mut self,
        pronunciations: Vec<Pronunciation>,
    ) -> Result<(), EditError> {
        check_pronunciations(&pronunciations)?;
        self.pronunciations = pronunciations;
        Ok(())
    }

    pub(crate) fn set_delivery(&mut self, delivery: Delivery) -> Result<(), EditError> {
        delivery.validate()?;
        self.delivery = delivery;
        Ok(())
    }

    pub(crate) fn validate_direction(&self) -> Result<(), EditError> {
        check_pronunciations(&self.pronunciations)?;
        self.delivery.validate()
    }
}

fn check_pronunciations(rules: &[Pronunciation]) -> Result<(), EditError> {
    if rules.len() > MAX_PRONUNCIATIONS {
        return invalid("A project holds up to 500 pronunciations.");
    }
    for (index, rule) in rules.iter().enumerate() {
        rule.validate()?;
        if rules[..index].iter().any(|other| rule.clashes(other)) {
            return Err(EditError::Invalid(format!(
                "“{}” is already on the list. Edit that entry instead.",
                rule.word
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "direction_tests.rs"]
mod tests;

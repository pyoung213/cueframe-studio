//! How a narration line should be performed: the words, cues such as a breath or a laugh
//! between them, and the emotion and pitch of each stretch. Compiles into the takes a
//! particular voice engine can actually perform, and reports anything it cannot.

use crate::{Delivery, EditError};
use serde::{Deserialize, Serialize};

pub const MAX_TEXT_CHARS: usize = 10_000;
pub const MAX_PARTS: usize = 500;
pub const PITCH_RANGE: std::ops::RangeInclusive<f32> = -6.0..=6.0;
pub const PAUSE_MS: std::ops::RangeInclusive<u32> = 50..=5_000;
/// What an engine that takes no prose calls unsupported in a delivery.
pub const INSTRUCTION: &str = "written direction";
/// A breath an engine cannot voice becomes a gap this long.
pub const BREATH_GAP_MS: u32 = 350;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emotion {
    #[default]
    Neutral,
    Happy,
    Sad,
    Angry,
    Excited,
    Calm,
    Surprised,
    Sarcastic,
    Whisper,
}

impl Emotion {
    /// Prose for engines that take a speaking instruction.
    fn instruction(self) -> Option<&'static str> {
        Some(match self {
            Self::Neutral => return None,
            Self::Happy => "Speak in a happy, warm tone.",
            Self::Sad => "Speak in a sad, subdued tone.",
            Self::Angry => "Speak in an angry, forceful tone.",
            Self::Excited => "Speak in an excited, energetic tone.",
            Self::Calm => "Speak in a calm, relaxed tone.",
            Self::Surprised => "Speak in a surprised tone.",
            Self::Sarcastic => "Speak in a sarcastic tone.",
            Self::Whisper => "Whisper softly.",
        })
    }

    /// The style tag an engine may perform instead.
    fn tag(self) -> Option<&'static str> {
        match self {
            Self::Happy => Some("happy"),
            Self::Angry => Some("angry"),
            Self::Surprised => Some("surprised"),
            Self::Sarcastic => Some("sarcastic"),
            Self::Whisper => Some("whispering"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub emotion: Emotion,
    /// Shift applied after synthesis, −6 to +6 semitones.
    pub pitch_semitones: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cue", rename_all = "snake_case")]
pub enum Cue {
    Breath,
    Pause { ms: u32 },
    Laugh,
    Chuckle,
    Sigh,
    Cough,
    Gasp,
    ClearThroat,
}

impl Cue {
    fn tag(self) -> Option<&'static str> {
        match self {
            Self::Breath => Some("breath"),
            Self::Pause { .. } => None,
            Self::Laugh => Some("laugh"),
            Self::Chuckle => Some("chuckle"),
            Self::Sigh => Some("sigh"),
            Self::Cough => Some("cough"),
            Self::Gasp => Some("gasp"),
            Self::ClearThroat => Some("clear throat"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Part {
    Text {
        text: String,
        #[serde(default)]
        style: Style,
    },
    Cue {
        #[serde(flatten)]
        cue: Cue,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Performance {
    pub parts: Vec<Part>,
    /// This line's own delivery, in place of its speaker's and the project's. Schema 32.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<Delivery>,
}

/// What an engine can perform, from Voicebox's engine capabilities.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Abilities {
    /// Bracket tags the engine performs, such as "laugh" or "angry".
    pub tags: Vec<String>,
    /// Whether the engine follows a prose speaking instruction.
    pub instruct: bool,
}

impl Abilities {
    fn performs(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }
}

/// One synthesis request, or a gap between requests.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Take {
    Speak {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        instruct: Option<String>,
        pitch_semitones: f32,
    },
    Silence {
        ms: u32,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Compiled {
    pub takes: Vec<Take>,
    /// Marks the engine cannot perform, named for the person, e.g. "cough", "sad".
    pub unsupported: Vec<String>,
}

fn invalid<T>(message: &str) -> Result<T, EditError> {
    Err(EditError::Invalid(message.to_owned()))
}

impl Performance {
    pub fn from_text(text: &str) -> Self {
        let mut performance = Self {
            parts: vec![Part::Text {
                text: text.to_owned(),
                style: Style::default(),
            }],
            delivery: None,
        };
        performance.normalize();
        performance
    }

    /// The words alone, as a transcript.
    pub fn plain_text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text, .. } => Some(text.as_str()),
                Part::Cue { .. } => None,
            })
            .collect()
    }

    fn text_chars(&self) -> usize {
        self.plain_text().chars().count()
    }

    pub fn validate(&self) -> Result<(), EditError> {
        if self.parts.len() > MAX_PARTS {
            return invalid("A line holds up to 500 marks and passages.");
        }
        let chars = self.text_chars();
        if chars == 0 || chars > MAX_TEXT_CHARS {
            return invalid("A line needs some words, up to 10,000 characters.");
        }
        if let Some(delivery) = &self.delivery {
            delivery.validate()?;
        }
        for part in &self.parts {
            match part {
                Part::Text { style, .. }
                    if !(style.pitch_semitones.is_finite()
                        && PITCH_RANGE.contains(&style.pitch_semitones)) =>
                {
                    return invalid("Pitch goes from −6 to +6 semitones.");
                }
                Part::Cue {
                    cue: Cue::Pause { ms },
                } if !PAUSE_MS.contains(ms) => {
                    return invalid("A pause lasts 50 ms to 5 s.");
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Splits text so that a boundary falls at `at` (a character offset into the words).
    /// Returns the index of the first part at or after the boundary.
    fn split_at(&mut self, at: usize) -> Result<usize, EditError> {
        let mut seen = 0;
        for index in 0..self.parts.len() {
            if seen == at {
                return Ok(index);
            }
            if let Part::Text { text, style } = &self.parts[index] {
                let len = text.chars().count();
                if at < seen + len {
                    let byte = text
                        .char_indices()
                        .nth(at - seen)
                        .map_or(text.len(), |(b, _)| b);
                    let (left, right) = (text[..byte].to_owned(), text[byte..].to_owned());
                    let style = *style;
                    self.parts[index] = Part::Text { text: left, style };
                    self.parts
                        .insert(index + 1, Part::Text { text: right, style });
                    return Ok(index + 1);
                }
                seen += len;
            }
        }
        if seen == at {
            Ok(self.parts.len())
        } else {
            invalid("That position is past the end of the line.")
        }
    }

    /// Gives the words from `start` to `end` (character offsets) one style.
    pub fn style_range(&mut self, start: usize, end: usize, style: Style) -> Result<(), EditError> {
        if start >= end || end > self.text_chars() {
            return invalid("Select some words in the line.");
        }
        let mut changed = self.clone();
        let first = changed.split_at(start)?;
        let last = changed.split_at(end)?;
        for part in &mut changed.parts[first..last] {
            if let Part::Text { style: s, .. } = part {
                *s = style;
            }
        }
        changed.normalize();
        changed.validate()?;
        *self = changed;
        Ok(())
    }

    /// Puts a cue at a character offset in the words.
    pub fn insert_cue(&mut self, at: usize, cue: Cue) -> Result<(), EditError> {
        if at > self.text_chars() {
            return invalid("That position is past the end of the line.");
        }
        let mut changed = self.clone();
        let index = changed.split_at(at)?;
        changed.parts.insert(index, Part::Cue { cue });
        changed.normalize();
        changed.validate()?;
        *self = changed;
        Ok(())
    }

    /// Removes the cue at `index` in [`Self::parts`]. Words are edited as text, not here.
    pub fn remove_cue(&mut self, index: usize) -> Result<(), EditError> {
        if !matches!(self.parts.get(index), Some(Part::Cue { .. })) {
            return invalid("There is no mark there.");
        }
        self.parts.remove(index);
        self.normalize();
        Ok(())
    }

    /// Merges neighbouring text of one style and drops empty text.
    pub(crate) fn normalize(&mut self) {
        let mut parts: Vec<Part> = Vec::with_capacity(self.parts.len());
        for part in self.parts.drain(..) {
            match (parts.last_mut(), part) {
                (_, Part::Text { text, .. }) if text.is_empty() => {}
                (
                    Some(Part::Text {
                        text: previous,
                        style: a,
                    }),
                    Part::Text { text, style: b },
                ) if *a == b => previous.push_str(&text),
                (_, part) => parts.push(part),
            }
        }
        self.parts = parts;
    }

    /// The takes to synthesize, in order, for an engine with these abilities.
    pub fn compile(&self, abilities: &Abilities) -> Result<Compiled, EditError> {
        self.validate()?;
        let mut out = Compiled::default();
        let base = self.delivery.clone().unwrap_or_default();
        let direction = base.instruction.trim();
        if !direction.is_empty() && !abilities.instruct {
            note(&mut out, INSTRUCTION);
        }
        let mut buffer: Option<(String, Style)> = None;
        let flush = |buffer: &mut Option<(String, Style)>, out: &mut Compiled| {
            if let Some((text, style)) = buffer.take().filter(|(text, _)| !text.trim().is_empty()) {
                let mut text = text.trim().to_owned();
                let mut instruct = None;
                if abilities.instruct {
                    let said: Vec<&str> = (!direction.is_empty())
                        .then_some(direction)
                        .into_iter()
                        .chain(style.emotion.instruction())
                        .collect();
                    instruct = (!said.is_empty()).then(|| said.join(" "));
                } else if let Some(tag) = style.emotion.tag().filter(|t| abilities.performs(t)) {
                    text = format!("[{tag}] {text}");
                } else if style.emotion != Emotion::Neutral {
                    note(out, &format!("{:?}", style.emotion).to_lowercase());
                }
                out.takes.push(Take::Speak {
                    text,
                    instruct,
                    pitch_semitones: style.pitch_semitones,
                });
            }
        };
        for part in &self.parts {
            match *part {
                Part::Text { ref text, style } => {
                    let style = base.under(style);
                    if buffer
                        .as_ref()
                        .is_some_and(|(_, current)| *current != style)
                    {
                        flush(&mut buffer, &mut out);
                    }
                    buffer
                        .get_or_insert_with(|| (String::new(), style))
                        .0
                        .push_str(text);
                }
                Part::Cue {
                    cue: Cue::Pause { ms },
                } => {
                    flush(&mut buffer, &mut out);
                    out.takes.push(Take::Silence { ms });
                }
                Part::Cue { cue } => {
                    let tag = cue.tag().expect("only pauses lack a tag");
                    if abilities.performs(tag) {
                        let (text, _) = buffer
                            .get_or_insert_with(|| (String::new(), base.under(Style::default())));
                        if !text.is_empty() && !text.ends_with(' ') {
                            text.push(' ');
                        }
                        text.push('[');
                        text.push_str(tag);
                        text.push_str("] ");
                    } else if cue == Cue::Breath {
                        flush(&mut buffer, &mut out);
                        out.takes.push(Take::Silence { ms: BREATH_GAP_MS });
                    } else {
                        note(&mut out, tag);
                    }
                }
            }
        }
        flush(&mut buffer, &mut out);
        Ok(out)
    }
}

fn note(out: &mut Compiled, name: &str) {
    if !out.unsupported.iter().any(|n| n == name) {
        out.unsupported.push(name.to_owned());
    }
}

#[cfg(test)]
#[path = "performance_tests.rs"]
mod tests;

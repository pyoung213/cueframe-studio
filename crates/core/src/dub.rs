//! Dubbed cuts. A cut forked from another can be made its version in another language: every
//! script line keeps the words it had, and counts as translated once its words differ. Original
//! takes, and their captions, stay on the timeline until a translated take replaces them, and an
//! untranslated line is never spoken again. Voices are mapped per speaker in the cut's own cast.

use crate::cast::Turn;
use crate::{EditError, Project, invalid};
use serde::Serialize;
use uuid::Uuid;

/// Something a dubbed cut still needs before it plays fully in its language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Gap {
    /// A line still has its original words.
    Untranslated { turn: Uuid },
    /// A speaker has no voice.
    NoVoice { speaker: Uuid },
    /// A speaker's voice is not in the library.
    MissingVoice { speaker: Uuid, voice: String },
    /// A speaker's voice speaks another language.
    OtherLanguage {
        speaker: Uuid,
        voice: String,
        language: String,
    },
}

impl Turn {
    /// Whether this line, in a dubbed cut, still has the words of the original language.
    pub fn is_untranslated(&self) -> bool {
        self.original
            .as_ref()
            .is_some_and(|original| original.plain_text() == self.performance.plain_text())
    }
}

/// A language tag such as "es", "fil" or "pt-BR": two or three lowercase letters, optionally a
/// region or script of two to eight letters or digits.
pub fn valid_language(tag: &str) -> bool {
    let (language, region) = tag.split_once('-').unwrap_or((tag, ""));
    (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_lowercase())
        && (!tag.contains('-')
            || ((2..=8).contains(&region.len())
                && region.bytes().all(|b| b.is_ascii_alphanumeric())))
}

/// Whether a voice that speaks `voice` can speak lines in `dub`: the same primary language.
pub fn speaks(voice: &str, dub: &str) -> bool {
    let primary = |tag: &str| {
        tag.split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    primary(voice) == primary(dub)
}

impl Project {
    /// Makes this cut the version in `language` of the cut it was forked from: each line keeps
    /// its original words, and every take stays where it is.
    pub(crate) fn make_dub(&mut self, language: &str) -> Result<(), EditError> {
        if !valid_language(language) {
            return invalid("Name the language with a code such as es, fr or pt-BR.");
        }
        if self.dub.is_some() {
            return invalid(
                "This cut is already dubbed; make another language from the original cut.",
            );
        }
        if self.turns.is_empty() {
            return invalid("This cut has no script lines to translate.");
        }
        for turn in &mut self.turns {
            turn.original = Some(turn.performance.clone());
        }
        self.dub = Some(language.to_owned());
        Ok(())
    }

    /// What this dubbed cut still needs, given the voice library as (ID, language) pairs; empty
    /// for a cut that is not dubbed.
    pub fn dub_gaps(&self, library: &[(&str, &str)]) -> Vec<Gap> {
        let Some(language) = &self.dub else {
            return Vec::new();
        };
        let mut gaps: Vec<Gap> = self
            .cast
            .iter()
            .filter(|speaker| self.turns.iter().any(|t| t.speaker_id == speaker.id))
            .filter_map(|speaker| {
                let Some(voice) = speaker.voice_id.clone() else {
                    return Some(Gap::NoVoice {
                        speaker: speaker.id,
                    });
                };
                match library.iter().find(|(id, _)| *id == voice) {
                    None => Some(Gap::MissingVoice {
                        speaker: speaker.id,
                        voice,
                    }),
                    Some((_, speaks_in)) if !speaks(speaks_in, language) => {
                        Some(Gap::OtherLanguage {
                            speaker: speaker.id,
                            voice,
                            language: (*speaks_in).to_owned(),
                        })
                    }
                    Some(_) => None,
                }
            })
            .collect();
        gaps.extend(
            self.turns
                .iter()
                .filter(|turn| turn.is_untranslated())
                .map(|turn| Gap::Untranslated { turn: turn.id }),
        );
        gaps
    }
}

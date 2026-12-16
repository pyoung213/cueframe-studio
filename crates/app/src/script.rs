//! The narration as the Direct view shows it: the words with each cue as an inline token,
//! and the map from a place in that view back to a place in the words.

use cueframe_core::Performance;
use cueframe_core::performance::{Cue, Emotion, Part};
use iced::advanced::text::Highlighter;
use std::ops::Range;

/// How a stretch of the Direct view is coloured.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Cue,
    Emotion(Emotion),
    Pitch,
}

#[derive(Debug)]
struct Piece {
    /// Byte range in the shown text.
    shown: Range<usize>,
    /// Character offset in the words where this piece starts.
    words_at: usize,
    /// The cue's index in the performance's parts, if this piece is a cue.
    cue: Option<usize>,
    mark: Option<Mark>,
}

#[derive(Debug, Default)]
pub struct Script {
    pub text: String,
    pieces: Vec<Piece>,
    words_len: usize,
}

pub fn cue_name(cue: Cue) -> String {
    match cue {
        Cue::Breath => "breath".into(),
        Cue::Pause { ms } => format!("pause {:.1} s", f64::from(ms) / 1000.0),
        Cue::Laugh => "laugh".into(),
        Cue::Chuckle => "chuckle".into(),
        Cue::Sigh => "sigh".into(),
        Cue::Cough => "cough".into(),
        Cue::Gasp => "gasp".into(),
        Cue::ClearThroat => "clear throat".into(),
    }
}

impl Script {
    pub fn new(performance: &Performance) -> Self {
        let mut script = Self::default();
        let mut words_at = 0;
        for (index, part) in performance.parts.iter().enumerate() {
            let start = script.text.len();
            let (cue, mark) = match part {
                Part::Text { text, style } => {
                    script.text.push_str(text);
                    words_at += text.chars().count();
                    let mark = if style.emotion != Emotion::Neutral {
                        Some(Mark::Emotion(style.emotion))
                    } else if style.pitch_semitones == 0.0 {
                        None
                    } else {
                        Some(Mark::Pitch)
                    };
                    (None, mark)
                }
                Part::Cue { cue } => {
                    script.text.push('[');
                    script.text.push_str(&cue_name(*cue));
                    script.text.push(']');
                    (Some(index), Some(Mark::Cue))
                }
            };
            let len = match part {
                Part::Text { text, .. } => text.chars().count(),
                Part::Cue { .. } => 0,
            };
            script.pieces.push(Piece {
                shown: start..script.text.len(),
                words_at: words_at - len,
                cue,
                mark,
            });
        }
        script.words_len = words_at;
        script
    }

    /// The character offset in the words for a byte offset in the shown text. Inside a cue
    /// token this is where the cue sits.
    pub fn words_offset(&self, shown: usize) -> usize {
        for piece in &self.pieces {
            if shown < piece.shown.end || (shown == piece.shown.end && piece.cue.is_none()) {
                if piece.cue.is_some() || shown <= piece.shown.start {
                    return piece.words_at;
                }
                let before = self.text.get(piece.shown.start..shown).unwrap_or("");
                return piece.words_at + before.chars().count();
            }
        }
        self.words_len
    }

    /// The byte offset in the shown text of a character offset in the words.
    pub fn shown_at(&self, words: usize) -> usize {
        for piece in self.pieces.iter().filter(|p| p.cue.is_none()) {
            let text = &self.text[piece.shown.clone()];
            if (piece.words_at..=piece.words_at + text.chars().count()).contains(&words) {
                let byte = text
                    .char_indices()
                    .nth(words - piece.words_at)
                    .map_or(text.len(), |(b, _)| b);
                return piece.shown.start + byte;
            }
        }
        self.text.len()
    }

    /// The cue a caret sits inside, or the first cue a selection touches.
    pub fn cue_at(&self, shown: Range<usize>) -> Option<usize> {
        self.pieces.iter().find_map(|piece| {
            let hit = if shown.is_empty() {
                piece.shown.start < shown.start && shown.start < piece.shown.end
            } else {
                piece.shown.start < shown.end && shown.start < piece.shown.end
            };
            piece.cue.filter(|_| hit)
        })
    }

    /// The marks on each line, as byte ranges within that line, for the highlighter.
    pub fn line_marks(&self) -> Vec<Vec<(Range<usize>, Mark)>> {
        let mut lines = vec![Vec::new()];
        let mut line_start = 0;
        let mut breaks = self.text.match_indices('\n').map(|(i, _)| i).peekable();
        for piece in &self.pieces {
            let mut start = piece.shown.start;
            loop {
                let end = match breaks.peek() {
                    Some(&b) if b < piece.shown.end => b,
                    _ => piece.shown.end,
                };
                if let (Some(mark), true) = (piece.mark, end > start) {
                    lines
                        .last_mut()
                        .expect("there is always a line")
                        .push((start - line_start..end - line_start, mark));
                }
                if end == piece.shown.end {
                    break;
                }
                breaks.next();
                line_start = end + 1;
                start = line_start;
                lines.push(Vec::new());
            }
        }
        lines
    }
}

/// Byte offset in `text` of an editor position (line, byte column).
pub fn shown_offset(text: &str, line: usize, column: usize) -> usize {
    let line_start: usize = text.split('\n').take(line).map(|l| l.len() + 1).sum();
    (line_start + column).min(text.len())
}

/// The editor position (line, byte column) of a byte offset in `text`.
pub fn position(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count(), before.len() - line_start)
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '\'' | '’' | '-')
}

/// Widens a selection of the words to whole words. A caret goes to the nearest word edge,
/// and after a word it also skips the punctuation, so a cue lands in "bug, [laugh]".
pub fn snap_to_words(words: &str, start: usize, end: usize) -> (usize, usize) {
    let chars: Vec<char> = words.chars().collect();
    let in_word = |i: usize| chars.get(i).is_some_and(|&c| word_char(c));
    let inside = |i: usize| i > 0 && in_word(i - 1) && in_word(i);
    let (mut left, mut right) = (start.min(chars.len()), end.min(chars.len()));
    while inside(left) {
        left -= 1;
    }
    if start == end {
        right = left.max(right);
        while inside(right) {
            right += 1;
        }
        let mut at = if start - left <= right - start {
            left
        } else {
            right
        };
        if at == right {
            while chars
                .get(at)
                .is_some_and(|&c| !c.is_whitespace() && !c.is_alphanumeric())
            {
                at += 1;
            }
        }
        return (at, at);
    }
    while inside(right) {
        right += 1;
    }
    (left, right)
}

/// Colours the Direct view from [`Script::line_marks`].
pub struct Marks {
    lines: Vec<Vec<(Range<usize>, Mark)>>,
    current: usize,
}

impl Highlighter for Marks {
    type Settings = Vec<Vec<(Range<usize>, Mark)>>;
    type Highlight = Mark;
    type Iterator<'a> = std::vec::IntoIter<(Range<usize>, Mark)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            lines: settings.clone(),
            current: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.lines.clone_from(settings);
        self.current = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.current = self.current.min(line);
    }

    fn highlight_line(&mut self, _line: &str) -> Self::Iterator<'_> {
        let marks = self.lines.get(self.current).cloned().unwrap_or_default();
        self.current += 1;
        marks.into_iter()
    }

    fn current_line(&self) -> usize {
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::performance::Style;

    fn sample() -> Performance {
        let mut p = Performance::from_text("Hi there.\nBye now");
        p.insert_cue(9, Cue::Laugh).unwrap();
        p.style_range(
            10,
            13,
            Style {
                emotion: Emotion::Sad,
                pitch_semitones: 0.0,
            },
        )
        .unwrap();
        p
    }

    #[test]
    fn shows_cues_inline_and_maps_back_to_the_words() {
        let script = Script::new(&sample());
        assert_eq!(script.text, "Hi there.[laugh]\nBye now");
        assert_eq!(script.words_offset(3), 3);
        // Anywhere in the token is where the cue sits; just after it is the next word.
        assert_eq!(script.words_offset(9), 9);
        assert_eq!(script.words_offset(12), 9);
        assert_eq!(script.words_offset(16), 9);
        assert_eq!(script.words_offset(17), 10);
        assert_eq!(script.words_offset(script.text.len()), 17);
    }

    #[test]
    fn finds_the_cue_under_a_caret_or_selection() {
        let script = Script::new(&sample());
        assert_eq!(script.cue_at(12..12), Some(1));
        assert_eq!(script.cue_at(9..9), None);
        assert_eq!(script.cue_at(5..11), Some(1));
        assert_eq!(script.cue_at(0..5), None);
    }

    #[test]
    fn marks_are_split_per_line() {
        let script = Script::new(&sample());
        let lines = script.line_marks();
        assert_eq!(lines[0], vec![(9..16, Mark::Cue)]);
        assert_eq!(lines[1], vec![(0..3, Mark::Emotion(Emotion::Sad))]);
    }

    #[test]
    fn editor_positions_become_byte_offsets() {
        let text = "Hi there.[laugh]\nBye now";
        assert_eq!(shown_offset(text, 0, 3), 3);
        assert_eq!(shown_offset(text, 1, 4), 21);
        assert_eq!(position(text, 21), (1, 4));
        assert_eq!(position(text, 3), (0, 3));
    }

    #[test]
    fn word_offsets_map_into_the_shown_text() {
        let script = Script::new(&sample());
        for words in [0, 3, 9, 10, 13, 17] {
            assert_eq!(script.words_offset(script.shown_at(words)), words);
        }
        assert_eq!(script.shown_at(10), 17);
    }

    #[test]
    fn selections_snap_to_whole_words() {
        let words = "Fix the bug, then ship it.";
        assert_eq!(snap_to_words(words, 5, 9), (4, 11));
        // A caret in a word goes to its nearer edge; after a word, past its comma.
        assert_eq!(snap_to_words(words, 1, 1), (0, 0));
        assert_eq!(snap_to_words(words, 10, 10), (12, 12));
        assert_eq!(snap_to_words(words, 12, 12), (12, 12));
        assert_eq!(snap_to_words("don't stop", 2, 2), (0, 0));
    }
}

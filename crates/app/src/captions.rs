//! The caption editor beside the preview: the cue on screen, its wording, how captions look and
//! what keeps some lines from having any. The cues and the look are the project's own; nothing
//! about grouping, timing or drawing is decided here.

use crate::{Message, Page, Studio, burn, style};
use cueframe_core::captions::{Correction, Cue, CueKey, Position, Preset, Style, cue_at};
use cueframe_core::{Command, Micros};
use iced::widget::{Space, button, column, container, row, text, text_editor};
use iced::{Alignment, Element, Length};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    Open,
    Close,
    Pick(CueKey, Micros),
    Write(text_editor::Action),
    Save,
    /// Back to the words as spoken.
    Spoken,
    /// Gives a stale correction's wording to the cue being edited.
    Reuse(CueKey),
    Drop(CueKey),
}

/// The cue being edited and what its words were when editing began.
struct Draft {
    key: CueKey,
    was: String,
    words: text_editor::Content,
}

impl Draft {
    fn new(cue: &Cue) -> Self {
        Self {
            key: cue.key,
            was: cue.text.clone(),
            words: text_editor::Content::with_text(&cue.text),
        }
    }

    fn text(&self) -> String {
        self.words.text().trim_end().to_owned()
    }

    fn changed(&self) -> bool {
        self.text() != self.was
    }
}

#[derive(Default)]
pub struct Editor {
    draft: Option<Draft>,
    /// Corrections whose words were cut or retaken.
    stale: Vec<Correction>,
    /// Takes heard in the cut that have no timed words, so no captions.
    untimed: Vec<Uuid>,
}

impl Studio {
    /// Reads the cues again when the project shown changed, and keeps the editor on the cue
    /// under the playhead unless its words are being changed.
    pub fn refresh_captions(&mut self) {
        let wanted = self.shown().caption_style.burn_in || self.captions.is_some();
        let key = self.shown_key();
        let missing = self.captions.as_ref().is_some_and(|e| e.draft.is_none());
        if wanted && (self.preview_cues.0 != key || missing) {
            let (cues, stale) = self.shown().captions();
            let stale: Vec<_> = stale.into_iter().cloned().collect();
            let untimed = self.shown().untimed_speech();
            self.preview_cues = (key, cues);
            if let Some(editor) = &mut self.captions {
                (editor.stale, editor.untimed) = (stale, untimed);
            }
        }
        let Some(editor) = &mut self.captions else {
            return;
        };
        let cues = &self.preview_cues.1;
        let here = cue_at(cues, self.playhead);
        let now = editor.draft.as_ref().and_then(|draft| {
            let cue = cues.iter().find(|cue| cue.key == draft.key)?;
            let on_screen = cue.start_us <= self.playhead && self.playhead < cue.end_us;
            (on_screen || here.is_none() || draft.changed()).then_some(cue)
        });
        let next = || cues.iter().find(|cue| cue.start_us >= self.playhead);
        match now.or(here).or_else(next).or(cues.last()) {
            Some(cue) => {
                let kept = editor.draft.as_ref();
                if kept.is_none_or(|draft| draft.key != cue.key || draft.was != cue.text) {
                    editor.draft = Some(Draft::new(cue));
                }
            }
            None => editor.draft = None,
        }
    }

    /// The caption drawn over the preview. While captions are edited it shows even if the video
    /// won't have it, with the words as typed so far.
    pub fn preview_caption(&self) -> Option<(String, Style)> {
        let set = self.shown().caption_style;
        let shown = Style {
            burn_in: set.burn_in || self.captions.is_some(),
            ..set
        };
        let words = burn::text_at(&self.preview_cues.1, shown, self.playhead)?;
        let cue = cue_at(&self.preview_cues.1, self.playhead).map(|cue| cue.key);
        let typed = self
            .captions
            .as_ref()
            .and_then(|editor| editor.draft.as_ref())
            .filter(|draft| Some(draft.key) == cue)
            .map(Draft::text);
        Some((typed.unwrap_or(words), shown))
    }

    pub fn caption_action(&mut self, action: Action) {
        match action {
            Action::Open => {
                self.page = Page::Editor;
                self.track_editor = None;
                self.adding_track = false;
                self.selected = None;
                self.group.clear();
                self.scene = None;
                self.captions.get_or_insert_default();
                self.refresh_captions();
                // Start with a caption in view rather than an empty picture.
                let first = self
                    .caption_key()
                    .filter(|_| self.preview_caption().is_none());
                let cue = self
                    .preview_cues
                    .1
                    .iter()
                    .find(|cue| Some(cue.key) == first);
                if let Some(at) = cue.map(|cue| cue.start_us) {
                    self.seek(at);
                }
            }
            Action::Close => {
                self.save_caption();
                self.captions = None;
            }
            Action::Pick(key, at) => {
                self.save_caption();
                let cue = self.preview_cues.1.iter().find(|cue| cue.key == key);
                if let (Some(editor), Some(cue)) = (&mut self.captions, cue)
                    && !editor.draft.as_ref().is_some_and(Draft::changed)
                {
                    editor.draft = Some(Draft::new(cue));
                }
                self.seek(at);
            }
            Action::Write(write) => {
                let editor = self.captions.as_mut();
                if let Some(draft) = editor.and_then(|editor| editor.draft.as_mut()) {
                    draft.words.perform(write);
                }
            }
            Action::Save => self.save_caption(),
            Action::Spoken => {
                if let Some(key) = self.caption_key() {
                    self.command(Command::CaptionText { key, text: None });
                }
            }
            Action::Drop(key) => {
                self.command(Command::CaptionText { key, text: None });
            }
            Action::Reuse(old) => self.reuse_caption(old),
        }
    }

    fn caption_key(&self) -> Option<CueKey> {
        Some(self.captions.as_ref()?.draft.as_ref()?.key)
    }

    /// Keeps the words typed for the cue, if any changed. Words that can't be a caption stay in
    /// the editor with the reason.
    pub fn save_caption(&mut self) {
        let editor = self.captions.as_ref();
        let draft = editor.and_then(|editor| editor.draft.as_ref());
        if let Some(draft) = draft.filter(|draft| draft.changed()) {
            let (key, text) = (draft.key, draft.text());
            let saved = self.command(Command::CaptionText {
                key,
                text: Some(text.clone()),
            });
            let editor = self.captions.as_mut();
            if let Some(draft) = editor.and_then(|editor| editor.draft.as_mut())
                && saved.is_some()
            {
                draft.was = text;
            }
        }
    }

    /// One edit, so undoing it brings the old correction back.
    fn reuse_caption(&mut self, old: CueKey) {
        let words = self.shown().caption_corrections.iter();
        let words = words.clone().find(|c| c.key == old).map(|c| c.text.clone());
        if let (Some(key), Some(words)) = (self.caption_key(), words)
            && !self.reviewing()
        {
            let moved = self.session.apply_batch(
                crate::session::Actor::Person,
                None,
                vec![
                    Command::CaptionText {
                        key: old,
                        text: None,
                    },
                    Command::CaptionText {
                        key,
                        text: Some(words),
                    },
                ],
            );
            if let Err(error) = moved {
                self.notice = Some(error.to_string());
            }
        }
    }

    /// Whether captions are drawn in the picture, their preset and position, each one shared
    /// command.
    pub fn caption_look(&self) -> Element<'_, Message> {
        let now = self.shown().caption_style;
        let chip = |name: &'static str, on: bool, style: Style| {
            button(text(name).size(12))
                .style(style::chip(on))
                .on_press(Message::TrackCommand(Command::CaptionStyle { style }))
        };
        let group = |name, chips: Vec<button::Button<'static, Message>>| {
            let start = row![container(style::label(name)).width(60)]
                .spacing(4)
                .align_y(Alignment::Center);
            chips.into_iter().fold(start, iced::widget::Row::push)
        };
        let burned = [("In the video", true), ("Files only", false)];
        let presets = [
            ("Clean", Preset::Clean),
            ("Boxed", Preset::Boxed),
            ("Large", Preset::Large),
        ];
        let places = [("Bottom", Position::Bottom), ("Top", Position::Top)];
        let burned = burned
            .map(|(name, burn_in)| chip(name, now.burn_in == burn_in, Style { burn_in, ..now }));
        let presets =
            presets.map(|(name, preset)| chip(name, now.preset == preset, Style { preset, ..now }));
        let places = places.map(|(name, position)| {
            chip(name, now.position == position, Style { position, ..now })
        });
        column![
            group("Show", burned.into()),
            group("Look", presets.into()),
            group("Place", places.into()),
        ]
        .spacing(6)
        .into()
    }

    /// The caption editor, in the inspector's place.
    pub fn captions_panel(&self) -> Option<iced::widget::Column<'_, Message>> {
        let editor = self.captions.as_ref()?;
        let cues = &self.preview_cues.1;
        let mut panel = column![style::heading("Captions")].spacing(14);
        if let Some(draft) = &editor.draft
            && let Some(at) = cues.iter().position(|cue| cue.key == draft.key)
        {
            panel = panel
                .push(self.cue_view(draft, at))
                .push(self.caption_look());
            if !self.shown().caption_style.burn_in {
                panel = panel.push(style::label(
                    "Shown here while you edit. The video won't have them; export them as a file.",
                ));
            }
        }
        for old in &editor.stale {
            panel = panel.push(stale_view(old, editor.draft.is_some()));
        }
        panel = panel.push(self.untimed_view(editor, cues.is_empty()));
        Some(panel)
    }

    fn cue_view<'a>(&'a self, draft: &'a Draft, at: usize) -> Element<'a, Message> {
        let cues = &self.preview_cues.1;
        let cue = &cues[at];
        let times = format!(
            "{} of {} · {} to {}",
            at + 1,
            cues.len(),
            style::time(cue.start_us),
            style::time(cue.end_us)
        );
        let go = |name, to: Option<&Cue>| {
            button(text(name).size(12))
                .style(style::ghost)
                .on_press_maybe(
                    to.map(|cue| Message::Captions(Action::Pick(cue.key, cue.start_us))),
                )
        };
        let times = row![
            container(style::label(times)).width(Length::Fill),
            go("Previous", at.checked_sub(1).map(|at| &cues[at])),
            go("Next", cues.get(at + 1)),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        let mut actions = row![
            button(text("Save").size(12))
                .style(style::primary)
                .on_press_maybe(draft.changed().then_some(Message::Captions(Action::Save)))
        ]
        .spacing(6);
        if cue.corrected {
            actions = actions.push(
                button(text("Use the spoken words").size(12))
                    .style(style::ghost)
                    .on_press(Message::Captions(Action::Spoken)),
            );
        }
        let mut view = column![
            times,
            text_editor(&draft.words)
                .id("caption-words")
                .on_action(|action| Message::Captions(Action::Write(action)))
                .height(72)
                .padding(10)
                .size(15)
                .style(style::editor),
            actions,
        ]
        .spacing(8);
        let alignment = self.shown().alignments.get(&cue.key.asset);
        let heard = self.fingerprints.get(&cue.key.asset);
        let changed = alignment
            .zip(heard)
            .is_some_and(|(alignment, now)| alignment.fingerprint != *now);
        if changed || cue.estimated {
            view = view
                .push(style::label(if changed {
                    "The audio changed, so these times may be wrong."
                } else {
                    "Some of these words have estimated times."
                }))
                .push(self.words_row(cue.key.asset));
        }
        view.into()
    }

    /// Lines that can't have captions yet, and the way to give them some.
    fn untimed_view(&self, editor: &Editor, empty: bool) -> Element<'_, Message> {
        let Some(first) = editor.untimed.first() else {
            if !empty {
                return Space::new().into();
            }
            let go = |name, page| {
                button(text(name).size(12))
                    .style(style::ghost)
                    .on_press(Message::Page(page))
            };
            return column![
                text("No captions yet").size(15),
                style::label(
                    "Captions come from spoken lines. Write narration, or record or import a voice."
                ),
                row![
                    go("Write narration", Page::Narration),
                    go("Import a voice", Page::Media)
                ]
                .spacing(6),
            ]
            .spacing(8)
            .into();
        };
        let project = self.shown();
        let name = project
            .asset(*first)
            .map_or("This line", |asset| asset.name.as_str());
        let others = editor.untimed.len() - 1;
        let name = match others {
            0 => name.to_owned(),
            1 => format!("{name}, and 1 more"),
            _ => format!("{name}, and {others} more"),
        };
        column![
            text(if empty {
                "No captions yet"
            } else {
                "Some lines have no captions"
            })
            .size(15),
            style::label("Captions need to know when each word is spoken."),
            text(name).size(13),
            self.words_row(*first),
        ]
        .spacing(8)
        .into()
    }

    /// The settings page's captions: how they look in this cut, and the way to see them.
    pub fn captions_settings(&self) -> Element<'_, Message> {
        column![
            text("Captions").size(14).font(style::BOLD),
            self.caption_look(),
            button(text("Edit over the picture").size(12))
                .style(style::ghost)
                .on_press(Message::Captions(Action::Open)),
            style::label("Made from timed words. Save them as SRT or WebVTT from Export."),
        ]
        .spacing(10)
        .into()
    }
}

/// A correction left over when its words were cut or retaken.
fn stale_view(old: &Correction, can_reuse: bool) -> Element<'_, Message> {
    let small = |name, action| {
        button(text(name).size(12))
            .style(style::ghost)
            .on_press_maybe(action)
    };
    let reuse = can_reuse.then_some(Message::Captions(Action::Reuse(old.key)));
    column![
        text(format!("“{}”", old.text.replace('\n', " "))).size(13),
        text("Its words were cut or retaken, so this correction isn't shown.")
            .size(12)
            .color(style::WARNING),
        row![
            small("Use on this caption", reuse),
            small("Remove", Some(Message::Captions(Action::Drop(old.key)))),
        ]
        .spacing(6),
    ]
    .spacing(4)
    .into()
}

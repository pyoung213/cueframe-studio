//! Saved effect chains in the rack: keep a track's sound under a name, hear another one on this
//! track, then apply it as one undo step. Hearing one only changes the monitor, never the project.

use crate::{Message, Studio, media, rack, store, style};
use cueframe_core::chains::SavedChain;
use cueframe_core::{Project, Track};
use iced::widget::{Space, button, column, row, scrollable, text, text_input};
use iced::{Alignment, Element, Length};
use std::borrow::Cow;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    Open,
    Close,
    Name(String),
    /// Saves the track's sound, or finishes a rename, under the typed name.
    Save,
    Hear(PathBuf),
    /// Switches what is heard between the chain and the track as it is.
    Original(bool),
    Apply,
    Cancel,
    Rename,
    Duplicate,
    Remove,
}

#[derive(Default)]
pub struct Shelf {
    saved: Vec<store::ChainFile>,
    trying: Option<Trying>,
    name: String,
    renaming: bool,
    removing: bool,
}

struct Trying {
    file: PathBuf,
    chain: SavedChain,
    original: bool,
}

impl Shelf {
    fn open() -> Self {
        Self {
            saved: store::chains(),
            ..Self::default()
        }
    }

    pub fn previews(&self) -> bool {
        self.trying.is_some()
    }
}

/// Refuses a chain the sound engine cannot run.
fn preflight(chain: &SavedChain) -> Result<(), String> {
    let Some(effects) = &chain.effects else {
        return Ok(());
    };
    cueframe_audio::tone::preset_chain(effects)
        .and_then(|spec| cueframe_audio::Chain::new(&spec, media::RATE as f32))
        .map(drop)
        .map_err(|error| error.to_string())
}

impl Studio {
    /// What playback plays: the project, with the chain being tried on its track or that track's
    /// recordings as they are.
    pub fn heard(&self) -> Cow<'_, Project> {
        if let Some(track) = self.track_editor.filter(|_| self.rack.original) {
            return Cow::Owned(self.as_recorded(self.shown(), track));
        }
        let trying = self.rack.chains.as_ref().and_then(|s| s.trying.as_ref());
        trying
            .filter(|trying| !trying.original)
            .and_then(|trying| {
                let track = self.track_editor?;
                self.shown().with_chain(track, &trying.chain).ok()
            })
            .map_or_else(|| Cow::Borrowed(self.shown()), Cow::Owned)
    }

    pub fn chain_action(&mut self, action: Action) {
        let Some(id) = self.track_editor else {
            return;
        };
        if matches!(action, Action::Open) {
            self.rack.chains = Some(Shelf::open());
            return;
        }
        let Some(kept) = &mut self.rack.chains else {
            return;
        };
        let removing = std::mem::take(&mut kept.removing);
        let previewed = kept.trying.as_ref();
        let done = match action {
            Action::Open => Ok(()),
            Action::Name(name) => {
                kept.name = name;
                Ok(())
            }
            Action::Close => {
                let heard = kept.previews();
                self.rack.chains = None;
                if heard {
                    self.restart();
                }
                Ok(())
            }
            Action::Cancel => {
                (kept.trying, kept.renaming) = (None, false);
                kept.name.clear();
                self.restart();
                Ok(())
            }
            Action::Original(original) => {
                if let Some(trying) = &mut kept.trying {
                    trying.original = original;
                }
                self.restart();
                Ok(())
            }
            Action::Rename => {
                kept.name = previewed.map_or_else(String::new, |t| t.chain.name.clone());
                kept.renaming = previewed.is_some();
                Ok(())
            }
            Action::Remove if !removing => {
                kept.removing = previewed.is_some();
                Ok(())
            }
            Action::Remove => self.remove_chain(),
            Action::Hear(file) => self.hear_chain(id, file),
            Action::Save => self.keep_chain(id),
            Action::Duplicate => self.duplicate_chain(),
            Action::Apply => self.use_chain(id),
        };
        if let Err(error) = done {
            self.notice = Some(error);
        }
    }

    /// The saved chain is read again, so what is heard and applied is what is on disk.
    fn hear_chain(&mut self, track: Uuid, file: PathBuf) -> Result<(), String> {
        let chain = store::read_chain(&file)
            .and_then(|chain| {
                self.shown()
                    .with_chain(track, &chain)
                    .map_err(|e| e.to_string())?;
                preflight(&chain)?;
                Ok(chain)
            })
            .map_err(|error| format!("{error} This track keeps its sound."))?;
        self.rack.dry = None;
        if let Some(kept) = &mut self.rack.chains {
            kept.trying = Some(Trying {
                file,
                chain,
                original: false,
            });
            kept.renaming = false;
            kept.name.clear();
        }
        self.restart();
        Ok(())
    }

    fn use_chain(&mut self, track: Uuid) -> Result<(), String> {
        let trying = self.rack.chains.as_mut().and_then(|s| s.trying.take());
        let Some(Trying { chain, .. }) = trying else {
            return Ok(());
        };
        preflight(&chain)?;
        let name = chain.name.clone();
        let chain = Box::new(chain);
        let applied = self.command(cueframe_core::Command::ApplyChain { track, chain });
        if applied.is_some() {
            self.rack.chains = None;
            self.notice = Some(format!("Applied “{name}”. Undo puts the old sound back."));
        } else {
            self.restart();
        }
        Ok(())
    }

    fn keep_chain(&mut self, track: Uuid) -> Result<(), String> {
        let Some(kept) = &mut self.rack.chains else {
            return Ok(());
        };
        if let (true, Some(trying)) = (kept.renaming, &mut kept.trying) {
            let renamed = SavedChain {
                name: kept.name.trim().to_owned(),
                ..trying.chain.clone()
            };
            store::save_chain(&renamed, Some(&trying.file))?;
            trying.chain = renamed;
        } else {
            let track = self.session.project().track(track);
            let chain = track
                .and_then(|track| SavedChain::of(track, &kept.name))
                .map_err(|e| e.to_string())?;
            store::save_chain(&chain, None)?;
        }
        kept.name.clear();
        kept.renaming = false;
        kept.saved = store::chains();
        Ok(())
    }

    fn duplicate_chain(&mut self) -> Result<(), String> {
        let Some(kept) = &mut self.rack.chains else {
            return Ok(());
        };
        let Some(trying) = &kept.trying else {
            return Ok(());
        };
        let taken = |name: &str| {
            let mut chains = kept.saved.iter().filter_map(|f| f.chain.as_ref().ok());
            chains.any(|chain| store::same_name(&chain.name, name))
        };
        let base: String = trying.chain.name.chars().take(50).collect();
        let name = (1..=kept.saved.len() + 1)
            .map(|n| {
                if n == 1 {
                    format!("{base} copy")
                } else {
                    format!("{base} copy {n}")
                }
            })
            .find(|name| !taken(name))
            .unwrap_or_default();
        let copy = SavedChain {
            name,
            ..trying.chain.clone()
        };
        store::save_chain(&copy, None)?;
        kept.saved = store::chains();
        Ok(())
    }

    fn remove_chain(&mut self) -> Result<(), String> {
        let Some(kept) = &mut self.rack.chains else {
            return Ok(());
        };
        let Some(trying) = &kept.trying else {
            return Ok(());
        };
        store::remove_chain(&trying.file)?;
        (kept.trying, kept.renaming) = (None, false);
        kept.name.clear();
        kept.saved = store::chains();
        self.restart();
        Ok(())
    }

    /// The saved chains, in the rack's place while they are open.
    pub(super) fn chains_view<'a>(&'a self, track: &'a Track) -> Option<Element<'a, Message>> {
        let kept = self.rack.chains.as_ref()?;
        let naming = kept.renaming && kept.trying.is_some();
        let header = row![
            button(text("‹ Rack").size(12))
                .style(style::ghost)
                .on_press(Message::Chains(Action::Close)),
            text(format!(
                "{} · Saved chains",
                style::fit(&track.name, 145., 14.)
            ))
            .font(style::BOLD)
            .size(14),
            Space::new().width(Length::Fill),
            text_input(
                if naming {
                    "New name"
                } else {
                    "Name this track's sound"
                },
                &kept.name
            )
            .on_input(|name| Message::Chains(Action::Name(name)))
            .on_submit(Message::Chains(Action::Save))
            .size(12)
            .padding(6)
            .width(220),
            button(text(if naming { "Rename" } else { "Save chain" }).size(12))
                .style(style::ghost)
                .on_press_maybe(
                    (!kept.name.trim().is_empty()).then_some(Message::Chains(Action::Save))
                ),
            crate::icon::Icon::Close.tool("Close rack", Message::TrackEditor(None)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut names = row![].spacing(6);
        let mut broken = column![].spacing(2);
        for saved in &kept.saved {
            match &saved.chain {
                Ok(chain) => {
                    let on = kept.trying.as_ref().is_some_and(|t| t.file == saved.file);
                    names = names.push(
                        button(text(&chain.name).size(12))
                            .padding([5, 9])
                            .style(style::chip(on))
                            .on_press(Message::Chains(Action::Hear(saved.file.clone()))),
                    );
                }
                Err(error) => {
                    let file = saved.file.file_name().unwrap_or_default();
                    broken = broken.push(style::label(format!(
                        "{} can't be used. {error}",
                        file.to_string_lossy()
                    )));
                }
            }
        }
        let list: Element<'_, Message> = if kept.saved.is_empty() {
            style::label("Nothing saved yet. Name this track's sound to use it again anywhere.")
        } else {
            scrollable(column![names.wrap().vertical_spacing(4), broken].spacing(6))
                .height(70)
                .width(Length::Fill)
                .into()
        };
        Some(column![header, list, tools(kept, track)].spacing(8).into())
    }
}

fn tools<'a>(kept: &'a Shelf, track: &'a Track) -> Element<'a, Message> {
    let Some(trying) = &kept.trying else {
        return style::label(
            "Pick a chain to hear it on this track. Nothing changes until you apply it.",
        );
    };
    let tool = |name: &'static str, action| {
        button(text(name).size(12))
            .style(style::ghost)
            .on_press(Message::Chains(action))
    };
    let side = |name: String, original: bool| {
        button(text(name).size(12))
            .padding([5, 9])
            .style(style::chip(trying.original == original))
            .on_press(Message::Chains(Action::Original(original)))
    };
    let name = style::fit(&trying.chain.name, 180., 12.);
    row![
        style::label("Hearing"),
        side(format!("{} now", style::fit(&track.name, 120., 12.)), true),
        side(format!("With “{name}”"), false),
        button(text("Apply").size(12))
            .style(style::primary)
            .on_press(Message::Chains(Action::Apply)),
        tool("Cancel", Action::Cancel),
        Space::new().width(Length::Fill),
        tool("Rename…", Action::Rename),
        tool("Duplicate", Action::Duplicate),
        tool(
            if kept.removing {
                "Remove for good?"
            } else {
                "Remove"
            },
            Action::Remove
        ),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// The rack's button that opens the saved chains.
pub fn opener<'a>() -> Element<'a, Message> {
    button(text("Chains").size(11))
        .style(style::chip(false))
        .on_press(Message::Chains(Action::Open))
        .into()
}

/// Whether the rack changes what the monitor plays.
pub fn monitors(rack: &rack::Rack) -> bool {
    rack.dry.is_some() || rack.original || rack.chains.as_ref().is_some_and(Shelf::previews)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, finished_cut};
    use cueframe_core::{Command, Effects, Preset, Stage};

    /// A cut whose narration has a sound of its own, with the rack open on `track`.
    fn desk(track: usize) -> Desk {
        let mut project = finished_cut();
        let mut effects = Effects::new(Preset::Broadcast);
        effects.move_stage(Stage::Limiter, 0);
        effects.toggle(Stage::Cleanup);
        let narration = project.tracks[1].id;
        project
            .apply(Command::TrackEffects {
                track: narration,
                effects: Some(effects),
            })
            .unwrap();
        let mut desk = Desk::new(project, iced::Size::new(1440., 900.));
        let id = desk.studio.session.project().tracks[track].id;
        desk.apply(vec![Message::TrackEditor(Some(id))]);
        desk.click("Chains");
        desk
    }

    #[test]
    fn a_chain_is_saved_heard_on_another_track_and_applied_once() {
        let mut first = desk(1);
        first.apply(vec![Message::Chains(Action::Name("Close mic".into()))]);
        first.click("Save chain");
        assert_eq!(first.studio.notice, None);
        first.apply(vec![
            Message::Chains(Action::Name("close MIC".into())),
            Message::Chains(Action::Save),
        ]);
        let notice = first.studio.notice.take().unwrap();
        assert!(notice.contains("already"), "{notice}");

        // Another project, opened later, on another voice track.
        let mut desk = desk(3);
        let before = desk.studio.session.project().clone();
        let revision = desk.studio.session.revision();
        desk.click("Close mic");
        let sound = |project: &Project, at: usize| {
            let track = &project.tracks[at];
            (track.effects.clone(), track.active_tone(), track.de_ess)
        };
        assert_eq!(sound(&desk.studio.heard(), 3), sound(&before, 1));
        desk.click("My Voice now");
        assert_eq!(*desk.studio.heard(), before);
        desk.click("With “Close mic”");
        desk.click("Cancel");
        assert_eq!(*desk.studio.heard(), before, "canceling leaves no trace");
        assert_eq!(desk.studio.session.revision(), revision);

        desk.click("Close mic");
        desk.key(iced::keyboard::key::Named::Escape);
        assert_eq!(*desk.studio.heard(), before, "Escape cancels too");
        desk.click("Close mic");
        desk.click("Apply");
        let applied = desk.studio.session.project().clone();
        assert_eq!(sound(&applied, 3), sound(&before, 1));
        desk.at("Edit");
        desk.apply(vec![Message::Undo]);
        assert_eq!(desk.studio.session.project(), &before, "one step");
        desk.apply(vec![Message::Redo]);

        // Renaming, copying and removing change the list, not the projects that used it.
        desk.click("Chains");
        desk.click("Close mic");
        desk.click("Duplicate");
        desk.at("Close mic copy");
        desk.click("Rename…");
        desk.apply(vec![
            Message::Chains(Action::Name("Booth".into())),
            Message::Chains(Action::Save),
        ]);
        desk.at("Booth");
        assert!(desk.find("Close mic").is_err());
        desk.click("Remove");
        desk.at("Booth");
        desk.click("Remove for good?");
        assert!(desk.find("Booth").is_err());
        assert_eq!(desk.studio.session.project(), &applied);

        // Music cannot take voice knobs, and a file from a newer app stays out of the mix.
        let music = applied.tracks[2].id;
        desk.apply(vec![Message::TrackEditor(Some(music))]);
        desk.click("Chains");
        desk.click("Close mic copy");
        let notice = desk.studio.notice.take().unwrap();
        assert!(notice.contains("voice track"), "{notice}");
        assert_eq!(*desk.studio.heard(), applied);
        let file = store::root().join("chains").join("later.json");
        std::fs::write(&file, r#"{"version":99,"name":"Later"}"#).unwrap();
        desk.apply(vec![Message::Chains(Action::Hear(file.clone()))]);
        let notice = desk.studio.notice.take().unwrap();
        assert!(notice.contains("newer version"), "{notice}");
        assert_eq!(*desk.studio.heard(), applied);
        for saved in store::chains() {
            store::remove_chain(&saved.file).unwrap();
        }
    }
}

//! Whether the work is on disk, and what to do when it isn't: the small status beside the
//! title, trying again, saving a copy elsewhere, and holding a close or a switch that would
//! lose changes.

use crate::{Message, Page, Studio, recovery, store, style};
use iced::widget::{button, column, container, row, text, tooltip};
use iced::{Alignment, Element, Length, Task};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub enum Action {
    Retry,
    Copy,
    CopyTo(Option<PathBuf>),
    Copied(u64, Result<PathBuf, String>),
    /// Goes on with the held close or switch, losing what isn't saved.
    Leave,
    Stay,
    /// Restores the recovery listed at this place.
    Restore(usize),
    Discard(usize),
}

#[derive(Default)]
pub struct Saving {
    /// The close or switch waiting for an answer.
    held: Option<Box<Message>>,
    /// The revision that was saved as a copy, so leaving it is safe.
    copied: Option<u64>,
    pub found: Vec<recovery::Found>,
}

impl Saving {
    /// Takes back the held close or switch. False when there is none.
    pub fn stay(&mut self) -> bool {
        self.held.take().is_some()
    }
}

/// Messages that put another project in this one's place, or end the app.
fn leaves(message: &Message) -> bool {
    matches!(
        message,
        Message::Close
            | Message::Relaunch
            | Message::OpenProject(_)
            | Message::CreateProject
            | Message::OpenCut(_)
            | Message::NewCut
            | Message::ShapeCut(_)
            | Message::DubCut
            | Message::Saving(Action::Restore(_))
    )
}

impl Studio {
    /// Holds a message that would lose unsaved changes, after one more try at saving them.
    pub fn hold_unsaved(&mut self, message: &Message) -> bool {
        if !leaves(message) {
            return false;
        }
        self.save_caption();
        self.session.finish_gesture();
        if self.session.saved().is_err() {
            self.session.retry_save();
        }
        let risk = self.risk(message);
        self.saving.held = risk.map(|_| Box::new(message.clone()));
        risk.is_some()
    }

    /// What going on would lose.
    fn risk(&self, message: &Message) -> Option<&'static str> {
        let ends = matches!(message, Message::Close | Message::Relaunch);
        let saved =
            self.session.saved().is_ok() || self.saving.copied == Some(self.session.revision());
        if !saved {
            Some("lose your latest changes")
        } else if self.take.is_some() {
            Some("lose the take you haven't placed")
        } else if self.dialogue.waiting() {
            Some("stop the lines still being spoken; they can be retried when you come back")
        } else if self.narration.waiting() {
            Some("stop the take being generated")
        } else if ends && self.delivery.running() {
            Some("stop the export")
        } else {
            None
        }
    }

    pub fn saving_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Retry => {
                self.session.retry_save();
                if self.session.saved().is_ok() {
                    return self.go_on();
                }
            }
            Action::Copy => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Save a copy in")
                            .pick_folder()
                            .await
                            .map(|folder| folder.path().to_path_buf())
                    },
                    |place| Message::Saving(Action::CopyTo(place)),
                );
            }
            Action::CopyTo(None) => {}
            Action::CopyTo(Some(place)) => {
                self.session.finish_gesture();
                let revision = self.session.revision();
                let dir = self.session.dir().to_path_buf();
                let project = self.session.project().clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            store::save_copy(&dir, &project, &place)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    move |copied| Message::Saving(Action::Copied(revision, copied)),
                );
            }
            Action::Copied(revision, Ok(place)) => {
                self.saving.copied = Some(revision);
                self.notice = Some(format!(
                    "Saved this cut and its media in {}.",
                    place.display()
                ));
                if revision == self.session.revision() {
                    return self.go_on();
                }
            }
            Action::Copied(_, Err(problem)) => self.notice = Some(problem),
            Action::Leave => return self.go_on(),
            Action::Stay => self.saving.held = None,
            Action::Restore(at) => {
                let Some(found) = self.saving.found.get(at).cloned() else {
                    return Task::none();
                };
                match found.restore() {
                    Ok(project) => {
                        store::remember(&found.dir, project.id);
                        let task = self.switch(found.dir, project);
                        self.notice = Some("Recovered. Check it before going on.".into());
                        return task;
                    }
                    Err(problem) => self.notice = Some(problem),
                }
            }
            Action::Discard(at) => {
                if at < self.saving.found.len() {
                    self.saving.found.remove(at).discard();
                }
            }
        }
        Task::none()
    }

    fn go_on(&mut self) -> Task<Message> {
        match self.saving.held.take() {
            Some(message) => self.handle(*message),
            None => Task::none(),
        }
    }

    /// One quiet word beside the title; only trouble takes a line of its own.
    pub fn saved_label(&self) -> Element<'_, Message> {
        let behind = self.session.revision() - self.session.durable();
        let (word, color, about) = match self.session.saved() {
            _ if self.session.adjusting() => {
                ("Saving…", style::MUTED, "Saves when you let go.".to_owned())
            }
            Ok(()) => (
                "Saved",
                style::MUTED,
                format!(
                    "Every change is saved as you make it. This is revision {}.",
                    self.session.durable()
                ),
            ),
            Err(_) => (
                "Not saved",
                style::DANGER,
                format!("{behind} changes since the last save."),
            ),
        };
        tooltip(
            text(word).size(11).color(color),
            text(about).size(12),
            tooltip::Position::Bottom,
        )
        .style(style::card)
        .into()
    }

    /// Why the last save failed and the ways out, until it works.
    pub fn unsaved_view(&self) -> Option<Element<'_, Message>> {
        let problem = self.session.saved().as_ref().err();
        let held = self.saving.held.as_ref();
        let risk = held.and_then(|held| Some((held, self.risk(held)?)));
        if problem.is_none() && risk.is_none() {
            return None;
        }
        let small = |name, look: fn(&iced::Theme, button::Status) -> button::Style, action| {
            button(text(name).size(12))
                .style(look)
                .on_press(Message::Saving(action))
        };
        let mut actions = row![].spacing(6);
        let mut said = String::new();
        if let Some(problem) = problem {
            said = format!("{}. ", problem.trim_end_matches('.'));
            actions = actions
                .push(small("Try again", style::primary, Action::Retry))
                .push(small("Save a copy…", style::ghost, Action::Copy));
        }
        if let Some((held, loss)) = risk {
            let ends = matches!(**held, Message::Close | Message::Relaunch);
            let (leave, what) = match (ends, problem) {
                (true, Some(_)) => ("Quit without saving", "Quitting"),
                (true, None) => ("Quit anyway", "Quitting"),
                (false, Some(_)) => ("Leave without saving", "Leaving"),
                (false, None) => ("Leave anyway", "Leaving"),
            };
            said = format!("{said}{what} now would {loss}.");
            actions = actions
                .push(small(leave, style::ghost, Action::Leave))
                .push(small("Stay", style::ghost, Action::Stay));
        }
        Some(
            row![
                text(said).size(12).color(style::DANGER).width(Length::Fill),
                actions
            ]
            .spacing(12)
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// Reads what can be recovered: every project's main cut, and all cuts of the open one.
    pub fn look_for_recoveries(&mut self) {
        let open = self.session.dir();
        let mains = self.projects.iter().map(|p| (p.dir.clone(), None));
        let cuts = store::cut_files(open)
            .into_iter()
            .map(|file| (open.to_path_buf(), Some(file)));
        self.saving.found = mains
            .chain(cuts)
            .filter_map(|(dir, file)| {
                let file = file.unwrap_or_else(|| store::main_file(&dir));
                recovery::look(&dir, &file)
            })
            .collect();
    }

    /// What can be recovered, shown before anything is restored.
    pub fn recoveries_view(&self) -> Option<Element<'_, Message>> {
        if self.saving.found.is_empty() || self.page != Page::Projects {
            return None;
        }
        let mut list = column![style::heading("Recover")].spacing(10);
        for (at, found) in self.saving.found.iter().enumerate() {
            let project = &found.project;
            let clips: usize = project.tracks.iter().map(|t| t.clips.len()).sum();
            let about = format!(
                "Saved {} · {} long · {clips} clips",
                style::ago(found.saved),
                style::time(project.duration_us())
            );
            let (why, restore) = match &found.damage {
                Some(_) => (
                    "Its file is damaged. This is the last complete save; the damaged file is kept.",
                    "Restore",
                ),
                None => (
                    "This save was interrupted. It opens as a separate cut; the current one stays.",
                    "Open as a cut",
                ),
            };
            let mut actions = row![
                button(text(restore).size(12))
                    .style(style::primary)
                    .on_press(Message::Saving(Action::Restore(at)))
            ]
            .spacing(6);
            if found.damage.is_none() {
                actions = actions.push(
                    button(text("Discard").size(12))
                        .style(style::ghost)
                        .on_press(Message::Saving(Action::Discard(at))),
                );
            }
            list = list.push(
                row![
                    column![
                        text(&project.title).size(14).font(style::BOLD),
                        style::label(about),
                        text(why).size(12),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    actions,
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        }
        Some(container(list).padding([12, 14]).style(style::card).into())
    }
}

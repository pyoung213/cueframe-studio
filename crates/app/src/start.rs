//! Where an edit begins: the projects, with the open one's versions under it, and the first
//! steps an empty project offers until something is on its timeline.

use crate::{Adjust, Message, Page, Studio, library, store, style, take};
use cueframe_core::{AssetKind, TrackKind};
use iced::widget::{
    Space, button, center, column, container, image, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Length, Task};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

/// How wide a project's kept picture is.
const COVER: u32 = 320;

#[derive(Clone, Debug)]
pub enum Action {
    /// Files are held over the window, or no longer are.
    Hover(bool),
    /// Opens Narration to write one line, or a script with speakers.
    Write {
        script: bool,
    },
    CoverKept,
}

#[derive(Default)]
pub struct Start {
    covers: HashMap<PathBuf, image::Handle>,
    /// The opening whose picture has been kept.
    covered: Option<u64>,
    dropping: bool,
}

impl Start {
    pub fn hovered_out(&mut self) {
        self.dropping = false;
    }
}

fn cover_file(dir: &std::path::Path) -> PathBuf {
    dir.join("cache").join("cover.png")
}

impl Studio {
    /// Reads the project list, and each project's kept picture. No media is opened.
    pub fn list_projects(&mut self) {
        self.projects = store::list();
        self.start.covers = self
            .projects
            .iter()
            .filter_map(|listed| {
                let bytes = std::fs::read(cover_file(&listed.dir)).ok()?;
                Some((listed.dir.clone(), image::Handle::from_bytes(bytes)))
            })
            .collect();
        self.cuts = store::cuts(self.session.dir());
        self.checkpoints = store::checkpoints(self.session.dir());
    }

    /// Keeps the first picture seen after opening a project, small, to know it by in the list.
    pub fn keep_cover(&mut self, frame: &crate::video::Frame) -> Task<Message> {
        let opened = self.session.opened();
        if self.start.covered == Some(opened) || self.blank() {
            return Task::none();
        }
        self.start.covered = Some(opened);
        let small = shrink(frame);
        let file = cover_file(self.session.dir());
        Task::perform(
            async move {
                // Only for looks: a project without one shows a plain card.
                let _ = tokio::task::spawn_blocking(move || {
                    let bytes = crate::video::png(&small)?;
                    crate::render::write_whole(&file, &bytes)
                })
                .await;
            },
            |()| Message::Start(Action::CoverKept),
        )
    }

    /// Nothing on the timeline yet.
    pub fn blank(&self) -> bool {
        self.shown().tracks.iter().all(|t| t.clips.is_empty())
    }

    /// Nothing made in it at all, so a new project can be this one.
    fn untouched(&self) -> bool {
        let project = self.session.project();
        self.blank()
            && project.assets.is_empty()
            && project.turns.is_empty()
            && project.scenes.is_empty()
            && self.cuts.len() <= 1
            && self.checkpoints.is_empty()
    }

    pub fn start_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Hover(over) => self.start.dropping = over,
            Action::Write { script } => {
                self.navigate(Page::Narration);
                self.narration.write_script(script);
            }
            Action::CoverKept => {}
        }
        Task::none()
    }

    pub fn create_project(&mut self) -> Task<Message> {
        let title = self.new_title.trim().to_owned();
        if self.untouched() {
            // The empty project already open is the new one; a second would only be litter.
            self.new_title.clear();
            self.page = Page::Editor;
            return if title.is_empty() {
                Task::none()
            } else {
                let named = self.update(Message::Adjust(Adjust::Title(title)));
                Task::batch([named, self.update(Message::AdjustDone)])
            };
        }
        let title = if title.is_empty() {
            "Untitled project"
        } else {
            &title
        };
        match store::create(title) {
            Ok((dir, project)) => {
                self.new_title.clear();
                self.switch(dir, project)
            }
            Err(error) => {
                self.notice = Some(error);
                Task::none()
            }
        }
    }

    /// The first steps, in the preview's place, the most useful one standing out.
    pub fn first_steps(&self) -> Element<'_, Message> {
        if self.start.dropping {
            return center(text("Drop to import").size(18).color(style::ACCENT))
                .style(|_| container::Style {
                    border: iced::Border::default()
                        .color(style::ACCENT)
                        .width(2)
                        .rounded(8),
                    ..container::Style::default()
                })
                .into();
        }
        let project = self.session.project();
        let sounds: Vec<_> = project.assets.iter().filter_map(|a| a.sound).collect();
        let imported = project.assets.iter().find(|a| !sounds.contains(&a.id));
        let (next, also) = if let Some(asset) = imported {
            let kind = if asset.kind == AssetKind::Audio {
                TrackKind::Music
            } else {
                TrackKind::Video
            };
            let name = style::fit(&asset.name, 220., 13.);
            (
                Some((
                    format!("Add “{name}” to the timeline"),
                    Message::Add(asset.id, kind),
                )),
                "Import more",
            )
        } else if !project.turns.is_empty() {
            let write = Action::Write { script: true };
            let next = ("Continue your script".to_owned(), Message::Start(write));
            (Some(next), "Import video or audio")
        } else {
            (None, "Import video or audio")
        };
        let step = |label: String, message: Option<Message>, first: bool| {
            button(text(label).size(13).width(Length::Fill).center())
                .width(260)
                .padding([9, 14])
                .style(if first { style::primary } else { style::ghost })
                .on_press_maybe(message)
        };
        let idle = self.take.is_none();
        let first = next.is_none();
        let mut steps = column![].spacing(8).align_x(Alignment::Center);
        steps = steps.extend(next.map(|(label, go)| step(label, Some(go), true).into()));
        steps = steps
            .push(step(also.into(), Some(Message::Import), first))
            .push(step(
                "Write narration".into(),
                Some(Message::Start(Action::Write { script: false })),
                false,
            ))
            .push(step(
                "Record your voice".into(),
                idle.then_some(Message::Take(take::Message::Start)),
                false,
            ));
        if project.turns.is_empty() {
            steps = steps.push(step(
                "Start a script".into(),
                Some(Message::Start(Action::Write { script: true })),
                false,
            ));
        }
        let waiting = self.library.imports > 0;
        let hint = if waiting {
            "Importing…"
        } else {
            "or drop files here"
        };
        center(scrollable(
            column![
                text("Start your edit").size(18).font(style::BOLD),
                steps,
                style::label(hint)
            ]
            .spacing(14)
            .padding(8)
            .align_x(Alignment::Center),
        ))
        .into()
    }

    fn cover(&self, listed: &store::Listed) -> Element<'_, Message> {
        let picture = self.start.covers.get(&listed.dir);
        container(picture.map_or_else(
            || Element::from(Space::new()),
            |picture| image(picture.clone()).width(112).height(63).into(),
        ))
        .width(112)
        .height(63)
        .style(|_| container::Style {
            background: Some(iced::color!(0x0b_0d_0e).into()),
            ..container::Style::default()
        })
        .into()
    }

    pub fn projects(&self) -> Element<'_, Message> {
        let mut open = None;
        let mut others = column![].spacing(8);
        for listed in &self.projects {
            if listed.dir == self.session.dir() {
                open = Some(listed);
            } else {
                others = others.push(self.project_card(listed));
            }
        }
        let current = open.map(|listed| {
            let project = self.session.project();
            let about = format!(
                "Open now · {} · edited {}",
                style::time(project.duration_us()),
                style::ago(listed.modified)
            );
            let head = row![
                self.cover(listed),
                column![
                    text(&listed.title).size(16).font(style::BOLD),
                    style::label(about),
                    style::label(match self.cuts.iter().find(|cut| cut.id == project.id) {
                        Some(cut) if !cut.main => format!("Cut: {}", cut.title),
                        _ => "Main cut".into(),
                    }),
                ]
                .spacing(3)
                .width(Length::Fill),
                button(text("Back to the editor").size(12))
                    .style(style::ghost)
                    .on_press(Message::Page(Page::Editor)),
            ]
            .spacing(14)
            .align_y(Alignment::Center);
            container(column![head, self.cuts_view(), self.checkpoints_view()].spacing(16))
                .padding([14, 14])
                .style(style::card)
                .into()
        });
        let any = self.projects.len() > usize::from(open.is_some());
        let page = column![
            text("Projects").size(22).font(style::BOLD),
            row![
                text_input("New project title", &self.new_title)
                    .on_input(Message::NewTitle)
                    .on_submit(Message::CreateProject)
                    .padding(8)
                    .width(320),
                button(text("Create project").size(13))
                    .style(style::primary)
                    .on_press(Message::CreateProject),
            ]
            .spacing(8),
        ]
        .extend(self.recoveries_view())
        .extend(current)
        .extend(any.then(|| column![style::heading("Recent"), others].spacing(8).into()))
        .push(style::label(format!(
            "Saved in {}",
            store::root().display()
        )))
        .spacing(18)
        .max_width(760);
        scrollable(container(page).padding(28).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }

    fn project_card<'a>(&'a self, listed: &'a store::Listed) -> Element<'a, Message> {
        let action: Element<'_, Message> = if let Some(problem) = &listed.problem {
            text(problem).size(12).color(style::WARNING).into()
        } else {
            button(text("Open").size(12))
                .style(style::ghost)
                .on_press(Message::OpenProject(listed.dir.clone()))
                .into()
        };
        let mut about = format!("edited {}", style::ago(listed.modified));
        if listed.problem.is_none() {
            about = format!("{} · {about}", style::time(listed.duration_us));
        }
        let cut = listed.cut.as_ref().map(|cut| format!("Opens cut: {cut}"));
        container(
            row![
                self.cover(listed),
                column![
                    text(&listed.title).size(14).font(style::BOLD),
                    style::label(about)
                ]
                .extend(cut.map(style::label))
                .spacing(3)
                .width(Length::Fill),
                action,
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .style(style::card)
        .into()
    }

    fn cuts_view(&self) -> Element<'_, Message> {
        let open = self.session.project().id;
        let list = self.cuts.iter().fold(column![].spacing(6), |list, cut| {
            let action: Element<'_, Message> = if cut.id == open {
                style::label("Open now")
            } else {
                row![
                    button(text("Open").size(12))
                        .style(style::ghost)
                        .on_press(Message::OpenCut(cut.id)),
                    button(text("Remove").size(12))
                        .style(style::ghost)
                        .on_press_maybe((!cut.main).then_some(Message::RemoveCut(cut.id))),
                ]
                .spacing(4)
                .into()
            };
            let name = if cut.main {
                format!("{} (main)", cut.title)
            } else {
                cut.title.clone()
            };
            let about = format!(
                "{} · {} · edited {}",
                cut.aspect.name(),
                style::time(cut.duration_us),
                style::ago(cut.modified)
            );
            list.push(
                row![
                    column![text(name).size(13), style::label(about)]
                        .spacing(1)
                        .width(Length::Fill),
                    action
                ]
                .align_y(Alignment::Center),
            )
        });
        column![
            style::heading("Versions"),
            style::label("Each cut has its own edits and history and shares this project's media."),
            list,
            row![
                text_input("New cut name, e.g. 30-second teaser", &self.cut_name)
                    .on_input(Message::CutName)
                    .on_submit(Message::NewCut)
                    .padding(8)
                    .width(320),
                button(text("Save as new cut").size(13))
                    .style(style::ghost)
                    .on_press(Message::NewCut),
            ]
            .spacing(8),
        ]
        .spacing(10)
        .into()
    }

    fn checkpoints_view(&self) -> Element<'_, Message> {
        let saved = self
            .checkpoints
            .iter()
            .fold(column![].spacing(6), |list, checkpoint| {
                let made = UNIX_EPOCH + Duration::from_secs(checkpoint.created_unix_s);
                list.push(
                    row![
                        column![
                            text(&checkpoint.name).size(13),
                            style::label(format!("Saved {}", style::ago(made)))
                        ]
                        .spacing(1)
                        .width(Length::Fill),
                        button(text("Restore").size(12))
                            .style(style::ghost)
                            .on_press(Message::RestoreCheckpoint(checkpoint.id)),
                    ]
                    .align_y(Alignment::Center),
                )
            });
        column![
            style::heading("Checkpoints"),
            style::label(format!(
                "Restoring one replaces the open cut, “{}”. Undo brings it back.",
                self.session.project().title
            )),
            saved,
            row![
                text_input("Checkpoint name", &self.checkpoint_name)
                    .on_input(Message::CheckpointName)
                    .on_submit(Message::SaveCheckpoint)
                    .padding(8)
                    .width(320),
                button(text("Save checkpoint").size(13))
                    .style(style::ghost)
                    .on_press(Message::SaveCheckpoint),
            ]
            .spacing(8),
        ]
        .spacing(10)
        .into()
    }
}

/// Window events over a file being dragged in.
pub fn dropped(event: &iced::Event) -> Option<Message> {
    use iced::window::Event;
    let iced::Event::Window(event) = event else {
        return None;
    };
    match event {
        Event::FileHovered(_) => Some(Message::Start(Action::Hover(true))),
        Event::FilesHoveredLeft => Some(Message::Start(Action::Hover(false))),
        Event::FileDropped(path) => Some(Message::Library(library::Action::Import(vec![
            path.clone(),
        ]))),
        _ => None,
    }
}

/// Every nth pixel: enough for a picture this small.
fn shrink(frame: &crate::video::Frame) -> crate::video::Frame {
    let step = (frame.width / COVER).max(1);
    let (width, height) = (frame.width / step, frame.height / step);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let at = ((y * step * frame.width + x * step) * 4) as usize;
            rgba.extend_from_slice(&frame.rgba[at..at + 4]);
        }
    }
    crate::video::Frame {
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;

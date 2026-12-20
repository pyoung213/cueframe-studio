//! Missing media in the editor: which files are gone and what uses them, looking for them, and
//! asking before anything that isn't the same file takes a place.

use crate::relink::{self, Candidate, Need};
use crate::{ClipRef, Message, Page, Studio, jobs::Progress, style};
use cueframe_core::{Asset, Media, Micros};
use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Task};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    /// Opens Media with what is missing now.
    Find,
    /// A drive may be back.
    LookAgain,
    Locate(Uuid),
    Located(Uuid, Option<PathBuf>),
    Judged(u64, Uuid, Candidate),
    Search,
    SearchIn(Option<PathBuf>),
    Stop,
    Found(u64, Result<Vec<(Uuid, Vec<Candidate>)>, String>),
    Use(Uuid, PathBuf),
    Decline(Uuid),
    PutBack(u64, Uuid, Result<Vec<Uuid>, String>),
    Show(ClipRef, Micros),
    Learned,
}

#[derive(Default)]
pub struct Missing {
    pub needs: Vec<Need>,
    /// Every missing asset, videos' own sounds included.
    pub ids: HashSet<Uuid>,
    /// Files that may be the ones, waiting for a yes.
    maybe: Vec<(Uuid, Vec<Candidate>)>,
    searching: Option<Arc<Progress>>,
    /// Being copied back.
    copying: HashSet<Uuid>,
    said: Option<String>,
}

fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(T) -> Action + Send + 'static,
) -> Task<Message> {
    Task::perform(
        async move { tokio::task::spawn_blocking(work).await.ok() },
        move |result| Message::Missing(result.map_or(Action::Learned, &done)),
    )
}

impl Studio {
    /// Looks which library files are gone.
    pub fn look_for_missing(&mut self) {
        let (dir, project) = (self.session.dir(), self.session.project());
        self.missing.ids = crate::store::missing_media(dir, project)
            .into_iter()
            .collect();
        self.missing.needs = relink::needs(dir, project);
        let ids = &self.missing.ids;
        self.missing.maybe.retain(|(id, _)| ids.contains(id));
    }

    /// Remembers what each library file holds, in the background.
    pub fn learn_media(&self) -> Task<Message> {
        let dir = self.session.dir().to_path_buf();
        let assets = self.session.project().assets.iter();
        let files: Vec<_> = assets
            .filter(|a| !self.missing.ids.contains(&a.id))
            .map(|a| a.file.clone())
            .collect();
        if files.is_empty() {
            return Task::none();
        }
        background(move || relink::learn(&dir, &files), |()| Action::Learned)
    }

    /// The missing picture the playhead is on.
    pub fn missing_here(&self) -> Option<&Asset> {
        let at = self.playhead;
        let project = self.shown();
        let tracks = project.tracks.iter();
        let clip = tracks
            .filter(|t| t.kind.media() == Media::Video)
            .flat_map(|t| &t.clips)
            .find(|c| c.start_us <= at && at < c.end_us())?;
        let gone = self.missing.ids.contains(&clip.asset_id);
        project.asset(clip.asset_id).filter(|_| gone)
    }

    pub fn missing_action(&mut self, action: Action) -> Task<Message> {
        let opened = self.session.opened();
        match action {
            Action::Find => {
                return Task::batch([
                    self.update(Message::Page(Page::Media)),
                    self.missing_action(Action::LookAgain),
                ]);
            }
            Action::LookAgain => {
                let before = self.missing.ids.clone();
                self.look_for_missing();
                let back = before.difference(&self.missing.ids).copied().collect();
                return self.media_is_back(back);
            }
            Action::Locate(id) => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Locate the missing file")
                            .pick_file()
                            .await
                            .map(|file| file.path().to_path_buf())
                    },
                    move |path| Message::Missing(Action::Located(id, path)),
                );
            }
            Action::Located(id, Some(path)) => {
                if let Some(need) = self.need(id).cloned() {
                    return background(
                        move || need.candidate(&path),
                        move |candidate| Action::Judged(opened, id, candidate),
                    );
                }
            }
            Action::Judged(from, id, candidate) if from == opened => {
                let sure = candidate.same || self.need(id).is_some_and(|n| !n.known());
                if sure {
                    return self.put_back(id, candidate.path);
                }
                self.missing.maybe.retain(|(asset, _)| *asset != id);
                self.missing.maybe.push((id, vec![candidate]));
            }
            Action::Search => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .set_title("Search a folder for missing media")
                            .pick_folder()
                            .await
                            .map(|folder| folder.path().to_path_buf())
                    },
                    |folder| Message::Missing(Action::SearchIn(folder)),
                );
            }
            Action::SearchIn(Some(folder)) => {
                let progress = Arc::new(Progress::default());
                self.missing.searching = Some(progress.clone());
                self.missing.said = None;
                let needs = self.missing.needs.clone();
                return background(
                    move || relink::search(&folder, &needs, &progress),
                    move |found| Action::Found(opened, found),
                );
            }
            Action::Stop => {
                if let Some(progress) = &self.missing.searching {
                    progress.cancel();
                }
            }
            Action::Found(from, found) if from == opened => return self.found(found),
            Action::Use(id, path) => return self.put_back(id, path),
            Action::Decline(id) => self.missing.maybe.retain(|(asset, _)| *asset != id),
            Action::PutBack(from, id, result) if from == opened => {
                self.missing.copying.remove(&id);
                self.missing.maybe.retain(|(asset, _)| *asset != id);
                match result {
                    Ok(back) => {
                        self.look_for_missing();
                        return self.media_is_back(back);
                    }
                    Err(problem) => self.missing.said = Some(problem),
                }
            }
            Action::Show(clip, at) => {
                self.seek(at);
                self.selected = Some(clip);
            }
            Action::Learned
            | Action::Located(_, None)
            | Action::SearchIn(None)
            | Action::Judged(..)
            | Action::Found(..)
            | Action::PutBack(..) => {}
        }
        Task::none()
    }

    /// The second shot and the music gone, with a file that may be the music, for drawing.
    #[cfg(test)]
    pub fn pretend_missing(&mut self) {
        self.look_for_missing();
        let gone = |need: &Need| need.asset.name == "Embers" || need.asset.name.starts_with("Nor");
        self.missing.needs.retain(gone);
        self.missing.ids = self.missing.needs.iter().map(|n| n.asset.id).collect();
        let music = self
            .missing
            .needs
            .iter_mut()
            .find(|n| n.asset.name == "Embers");
        let music = music.expect("the finished cut has music");
        music.shared = vec!["Teaser".into()];
        let path = PathBuf::from("/Volumes/Archive/Music/Embers.wav");
        let maybe = vec![Candidate { path, same: false }];
        self.missing.maybe.push((music.asset.id, maybe));
    }

    fn need(&self, id: Uuid) -> Option<&Need> {
        self.missing.needs.iter().find(|need| need.asset.id == id)
    }

    /// The same files go back at once; the rest are asked about.
    fn found(&mut self, found: Result<Vec<(Uuid, Vec<Candidate>)>, String>) -> Task<Message> {
        self.missing.searching = None;
        let found = match found {
            Ok(found) => found,
            Err(problem) => {
                self.missing.said = Some(problem);
                return Task::none();
            }
        };
        let mut back = Vec::new();
        for (id, candidates) in found {
            self.missing.maybe.retain(|(asset, _)| *asset != id);
            match candidates.first() {
                Some(first) if first.same => back.push(self.put_back(id, first.path.clone())),
                Some(_) => self.missing.maybe.push((id, candidates)),
                None => {}
            }
        }
        if back.is_empty() && self.missing.maybe.is_empty() {
            self.missing.said = Some("None of the missing files are in that folder.".into());
        }
        Task::batch(back)
    }

    fn put_back(&mut self, id: Uuid, path: PathBuf) -> Task<Message> {
        let Some(need) = self.need(id).cloned() else {
            return Task::none();
        };
        if !self.missing.copying.insert(id) {
            return Task::none();
        }
        self.missing.said = None;
        let opened = self.session.opened();
        let dir = self.session.dir().to_path_buf();
        background(
            move || need.put_back(&dir, &path),
            move |result| Action::PutBack(opened, id, result),
        )
    }

    /// Reads files that are there again, and drops what was drawn or measured without them.
    fn media_is_back(&mut self, back: Vec<Uuid>) -> Task<Message> {
        if back.is_empty() {
            return Task::none();
        }
        for id in back {
            self.audio.remove(&id);
            self.videos.remove(&id);
            self.cached_peaks.remove(&id);
            self.fingerprints.remove(&id);
            self.loading.remove(&id);
            self.thumbs.forget(id);
        }
        self.frame = None;
        self.edit_check = None;
        self.check_delivery();
        Task::batch([self.load_audio(), self.check_words()])
    }

    /// The missing files at the top of Media, each with what uses it and the ways to mend it.
    pub fn missing_view(&self) -> Option<Element<'_, Message>> {
        let missing = &self.missing;
        if missing.needs.is_empty() {
            return None;
        }
        let small = |name, action| {
            button(text(name).size(12))
                .style(style::ghost)
                .on_press(Message::Missing(action))
        };
        let count = missing.needs.len();
        let title = if count == 1 {
            "1 file is missing".to_owned()
        } else {
            format!("{count} files are missing")
        };
        let search = if missing.searching.is_some() {
            row![style::label("Searching…"), small("Stop", Action::Stop)]
        } else {
            row![
                small("Search a folder…", Action::Search),
                small("Look again", Action::LookAgain)
            ]
        };
        let mut list = column![
            text(title).size(14).font(style::BOLD).color(style::WARNING),
            search.spacing(6).align_y(Alignment::Center),
        ]
        .spacing(8)
        .extend(missing.said.as_ref().map(|said| text(said).size(12).into()));
        for need in &missing.needs {
            list = list.push(self.need_view(need));
        }
        Some(
            container(list)
                .padding(10)
                .width(Length::Fill)
                .style(style::card)
                .into(),
        )
    }

    fn need_view<'a>(&'a self, need: &'a Need) -> Element<'a, Message> {
        let id = need.asset.id;
        let project = self.session.project();
        let mut uses = project.tracks.iter().flat_map(|track| {
            let clips = track.clips.iter().filter(|clip| clip.asset_id == id);
            clips.map(|clip| {
                let at = ClipRef {
                    track: track.id,
                    clip: clip.id,
                };
                (at, clip.start_us)
            })
        });
        let mut places = row![].spacing(4).align_y(Alignment::Center);
        let first: Vec<_> = uses.by_ref().take(4).collect();
        let more = uses.count();
        places = places.push(style::label(if first.is_empty() {
            "Not used in this cut"
        } else {
            "Used at"
        }));
        for (clip, at) in first {
            places = places.push(
                button(text(style::time(at)).size(11))
                    .padding([2, 6])
                    .style(style::ghost)
                    .on_press(Message::Missing(Action::Show(clip, at))),
            );
        }
        if more > 0 {
            places = places.push(style::label(format!("and {more} more")));
        }
        let mut view = column![
            text(&need.asset.name).size(13).font(style::BOLD),
            places.wrap()
        ]
        .spacing(4);
        if !need.shared.is_empty() {
            view = view.push(style::label(format!(
                "Putting it back also mends {}.",
                need.shared.join(", ")
            )));
        }
        if self.missing.copying.contains(&id) {
            return view.push(style::label("Checking and copying…")).into();
        }
        let maybe = self.missing.maybe.iter().find(|(asset, _)| *asset == id);
        let Some((_, candidates)) = maybe else {
            if let Some(video) = &need.from {
                view = view.push(
                    button(text("Make it again from its video").size(12))
                        .style(style::ghost)
                        .on_press(Message::Missing(Action::Use(id, video.clone()))),
                );
            }
            return view
                .push(
                    button(text("Locate file…").size(12))
                        .style(style::ghost)
                        .on_press(Message::Missing(Action::Locate(id))),
                )
                .into();
        };
        view = view.push(
            text(if need.known() {
                "Not the same file as before. Use it anyway?"
            } else {
                "Is this the file?"
            })
            .size(12)
            .color(style::WARNING),
        );
        for candidate in candidates.iter().take(5) {
            view = view.push(
                row![
                    text(candidate.path.display().to_string())
                        .size(11)
                        .width(Length::Fill),
                    button(text("Use").size(12))
                        .style(style::ghost)
                        .on_press(Message::Missing(Action::Use(id, candidate.path.clone()))),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        view.push(
            button(text("None of these").size(12))
                .style(style::ghost)
                .on_press(Message::Missing(Action::Decline(id))),
        )
        .into()
    }

    /// In place of a picture whose file is gone.
    pub fn missing_picture(asset: &Asset) -> Element<'_, Message> {
        iced::widget::center(
            column![
                text(format!("{} is missing", asset.name)).size(15),
                button(text("Find it").size(12))
                    .style(style::ghost)
                    .on_press(Message::Missing(Action::Find)),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .into()
    }
}

#[cfg(test)]
#[path = "missing_tests.rs"]
mod tests;

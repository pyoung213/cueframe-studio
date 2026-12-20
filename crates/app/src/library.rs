use crate::{
    AssetKind, Clip, ClipRef, IMAGE_US, Imported, Message, Page, Studio, TrackKind, media, store,
    style,
};
use cueframe_core::{Asset, Project};
use iced::widget::{
    button, column, container, image, mouse_area, row, scrollable, text, text_input,
};
use iced::{Element, Length, Task};
use std::{path::PathBuf, sync::Arc};
use uuid::Uuid;

#[derive(Default)]
pub struct Library {
    query: String,
    filter: Option<AssetKind>,
    pub dragging: Option<Uuid>,
    pub preview: Option<Uuid>,
    pub started: Option<std::time::Instant>,
    pub frame: u64,
    pub imports: usize,
    pub failures: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum Action {
    Search(String),
    Filter(Option<AssetKind>),
    Preview(Uuid),
    Stop,
    Drag(Uuid),
    End,
    Import(Vec<PathBuf>),
    Done(u64, Vec<Imported>),
    AddFirst,
}

impl Library {
    pub fn matches(&self, asset: &Asset) -> bool {
        self.filter.is_none_or(|kind| kind == asset.kind)
            && asset
                .name
                .to_lowercase()
                .contains(&self.query.to_lowercase())
    }
}

fn import_one(dir: &std::path::Path, path: &std::path::Path) -> Imported {
    store::import(dir, path)
        .map(|assets| {
            assets
                .into_iter()
                .map(|(asset, pcm)| (asset, pcm.map(Arc::new)))
                .collect()
        })
        .map_err(|error| {
            format!(
                "{} · {error}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })
}

pub fn compatible(project: &Project, asset: &Asset, lane: Uuid, start: u64) -> bool {
    let Ok(track) = project.track(lane) else {
        return false;
    };
    let end = start.saturating_add(asset.duration_us.unwrap_or(IMAGE_US));
    asset.kind.media() == track.kind.media()
        && (asset.kind != AssetKind::Video
            || project
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Video)
                .is_some_and(|track| track.id == lane))
        && !track
            .clips
            .iter()
            .any(|clip| start < clip.end_us() && end > clip.start_us)
}

impl Studio {
    pub fn library_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Filter(kind) => self.library.filter = kind,
            Action::Search(query) => self.library.query = query,
            Action::Drag(id) => self.library.dragging = Some(id),
            Action::End => self.library.dragging = None,
            Action::Preview(id) => self.preview_asset(id),
            Action::Stop => self.stop_asset(),
            Action::AddFirst => {
                if let Some(asset) = self
                    .session
                    .project()
                    .assets
                    .iter()
                    .find(|asset| self.library.matches(asset))
                {
                    self.add_to_timeline(
                        asset.id,
                        if asset.kind == AssetKind::Audio {
                            TrackKind::Music
                        } else {
                            TrackKind::Video
                        },
                    );
                }
            }
            Action::Import(paths) => {
                self.start.hovered_out();
                if paths.is_empty() {
                    return Task::none();
                }
                self.page = Page::Media;
                if self.library.imports == 0 {
                    self.library.failures.clear();
                }
                self.library.imports += paths.len();
                let opened = self.session.opened();
                let count = paths.len();
                let dir = self.session.dir().to_path_buf();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            paths
                                .iter()
                                .map(|path| import_one(&dir, path))
                                .collect::<Vec<_>>()
                        })
                        .await
                        .unwrap_or_else(|error| vec![Err(error.to_string()); count])
                    },
                    move |results| Message::Library(Action::Done(opened, results)),
                );
            }
            Action::Done(opened, results) => {
                if self.session.opened() == opened {
                    self.library.imports = self.library.imports.saturating_sub(results.len());
                    return self.handle(Message::Imported(results));
                }
            }
        }
        Task::none()
    }

    pub fn drop_asset(&mut self, id: Uuid, lane: Uuid, start: u64) {
        self.library.dragging = None;
        let Some(asset) = self.session.project().asset(id) else {
            return;
        };
        if !compatible(self.session.project(), asset, lane, start) || self.review.is_some() {
            self.notice = Some("Drop on an empty section of a compatible track.".into());
            return;
        }
        let kind = asset.kind;
        let length = asset.duration_us.unwrap_or(IMAGE_US);
        let placed = self.edit(|project| {
            if kind == AssetKind::Video {
                project.place_footage(id, start).map(|clips| ClipRef {
                    track: clips[0].track,
                    clip: clips[0].clip,
                })
            } else {
                project
                    .insert_clip(lane, kind.media(), Clip::new(id, start, 0, length))
                    .map(|clip| ClipRef { track: lane, clip })
            }
        });
        if let Some(target) = placed {
            self.selected = Some(target);
            self.track_editor = None;
        }
    }

    pub fn stop_asset(&mut self) {
        if self.library.preview.take().is_some()
            && let Some(speaker) = &mut self.speaker
        {
            speaker.preview = None;
        }
    }
    fn preview_asset(&mut self, id: Uuid) {
        self.stop_asset();
        let Some(asset) = self.session.project().asset(id) else {
            return;
        };
        if let Some(sound) = if asset.kind == AssetKind::Audio {
            Some(id)
        } else {
            asset.sound
        } {
            let Some(pcm) = self.audio.get(&sound).cloned() else {
                self.notice = Some("Audio is not loaded yet.".into());
                return;
            };
            let Some(speaker) = self.speaker() else {
                return;
            };
            let player = rodio::Player::connect_new(speaker.sink.mixer());
            player.append(Audition { pcm, index: 0 });
            speaker.preview = Some(player);
        }
        self.library.started = Some(std::time::Instant::now());
        self.library.frame = 0;
        self.library.preview = Some(id);
    }

    pub fn preview_tick(&mut self) {
        if let Some(id) = self.library.preview
            && let Some(video) = self.videos.get(&id)
            && let Some(started) = self.library.started
        {
            let at = started.elapsed().as_micros() as u64;
            if at >= video.duration_us {
                self.stop_asset();
            } else if self.thumbs.decoding.is_none() {
                self.library.frame = at;
            }
        }
    }
    pub fn library_rows(&self) -> Element<'_, Message> {
        let filters = [
            ("All", None),
            ("Audio", Some(AssetKind::Audio)),
            ("Video", Some(AssetKind::Video)),
            ("Images", Some(AssetKind::Image)),
        ]
        .into_iter()
        .fold(row![].spacing(4), |row, (name, kind)| {
            row.push(
                button(text(name).size(12))
                    .style(style::chip(self.library.filter == kind))
                    .on_press(Message::Library(Action::Filter(kind))),
            )
        });
        let search = text_input("Search media", &self.library.query)
            .on_input(|query| Message::Library(Action::Search(query)))
            .on_submit(Message::Library(Action::AddFirst))
            .size(13)
            .padding(6);
        let mut rows = column![].spacing(6).extend(self.missing_view());
        if self.library.imports > 0 {
            rows = rows.push(style::label(format!(
                "Importing {} files…",
                self.library.imports
            )));
        }
        for error in &self.library.failures {
            rows = rows.push(text(error).size(12).color(style::WARNING));
        }
        let mut count = 0;
        for asset in self
            .session
            .project()
            .assets
            .iter()
            .filter(|asset| self.library.matches(asset))
        {
            rows = rows.push(self.media_row(asset));
            count += 1;
        }
        if count == 0 {
            rows = rows.push(style::label(if self.session.project().assets.is_empty() {
                "Drop files here to import."
            } else {
                "No matching media."
            }));
        }
        column![search, filters, scrollable(rows).height(Length::Fill)]
            .spacing(8)
            .into()
    }

    fn media_row<'a>(&'a self, asset: &'a Asset) -> Element<'a, Message> {
        let id = asset.id;
        let active = self.library.preview == Some(id);
        let preview = button(text(if active { "Stop" } else { "Preview" }).size(11))
            .style(style::ghost)
            .on_press(Message::Library(if active {
                Action::Stop
            } else {
                Action::Preview(id)
            }));
        let add = |label, kind| {
            button(text(label).size(11))
                .padding([4, 6])
                .style(style::ghost)
                .on_press(Message::Add(id, kind))
        };
        let actions = if asset.kind == AssetKind::Audio {
            row![
                preview,
                add("+ Music", TrackKind::Music),
                add("+ Voice", TrackKind::Narration),
                add("+ Mic", TrackKind::Recording)
            ]
        } else {
            row![preview, add("+ Video", TrackKind::Video)]
        };
        let width = self
            .widths
            .width(crate::layout::Side::Media, self.window_width)
            - 145.;
        let name = iced::widget::tooltip(
            text(style::fit(&asset.name, width, 13.))
                .size(13)
                .font(style::BOLD),
            text(&asset.name).size(12),
            iced::widget::tooltip::Position::Top,
        )
        .style(style::card);
        let title = column![
            name,
            style::label(format!(
                "{}{:?} · {}",
                if self.missing.ids.contains(&id) {
                    "Missing · "
                } else {
                    ""
                },
                asset.kind,
                asset
                    .duration_us
                    .map_or_else(|| "Still".into(), style::time)
            ))
        ]
        .spacing(3);
        let drag =
            mouse_area(row![container(self.poster(asset)).width(76).height(42), title].spacing(10))
                .on_press(Message::Library(Action::Drag(id)))
                .interaction(iced::mouse::Interaction::Grab);
        container(column![drag, actions.spacing(4).wrap()].spacing(6))
            .padding(8)
            .width(Length::Fill)
            .style(style::card)
            .into()
    }
    pub fn poster<'a>(&'a self, asset: &'a Asset) -> Element<'a, Message> {
        let picture = match asset.kind {
            AssetKind::Image => image(store::media_path(self.session.dir(), asset)),
            AssetKind::Video => {
                if let Some(handle) = self
                    .library
                    .preview
                    .filter(|id| *id == asset.id)
                    .and_then(|id| self.thumbs.get((id, self.library.frame)))
                    .or_else(|| self.thumbs.get((asset.id, 0)))
                {
                    image(handle.clone())
                } else {
                    return style::label("Loading…");
                }
            }
            AssetKind::Audio => {
                let peaks = self
                    .audio
                    .get(&asset.id)
                    .map(|pcm| pcm.peaks.as_slice())
                    .or_else(|| self.cached_peaks.get(&asset.id).map(AsRef::as_ref))
                    .unwrap_or_default();
                return iced::widget::canvas(Wave(peaks))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into();
            }
        };
        picture
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(iced::ContentFit::Contain)
            .into()
    }
}

struct Wave<'a>(&'a [f32]);
impl iced::widget::canvas::Program<Message> for Wave<'_> {
    type State = ();
    fn draw(
        &self,
        (): &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        let bars = (bounds.width / 3.).max(1.) as usize;
        for index in 0..bars {
            let peak = self
                .0
                .get(index * self.0.len() / bars)
                .copied()
                .unwrap_or(0.);
            let height = (peak * bounds.height).clamp(1., bounds.height.max(1.));
            frame.fill_rectangle(
                iced::Point::new(index as f32 * 3., (bounds.height - height) / 2.),
                iced::Size::new(2., height),
                style::ACCENT,
            );
        }
        vec![frame.into_geometry()]
    }
}

struct Audition {
    pcm: Arc<media::Pcm>,
    index: usize,
}
impl Iterator for Audition {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let sample = self.pcm.frames.get(self.index / 2)?[self.index % 2];
        self.index += 1;
        Some(sample)
    }
}
impl rodio::Source for Audition {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::new(2).expect("stereo channels")
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(media::RATE).expect("nonzero rate")
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_micros(self.pcm.duration_us()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, S, finished_cut};

    #[test]
    fn find_drag_and_undo_linked_media() {
        let mut project = finished_cut();
        let video = project.assets[0].id;
        let sound = project
            .assets
            .iter()
            .find(|a| a.kind == AssetKind::Audio)
            .unwrap()
            .id;
        project.assets[0].sound = Some(sound);
        let mut desk = Desk::new(project.clone(), iced::Size::new(1440., 900.));
        desk.click("Media");
        desk.apply(vec![Message::Library(Action::Search("QUIET dock".into()))]);
        let title = desk.at("The quiet dock").center();
        let wrong = desk.lane_point(1, 19 * S, 30.);
        desk.drag(title, &[wrong]);
        assert_eq!(desk.studio.session.project(), &project);
        let target = desk.lane_point(0, 19 * S, 30.);
        let title = desk.at("The quiet dock").center();
        desk.drag(title, &[target]);
        let placed = desk.studio.session.project();
        assert!(
            placed.tracks[0]
                .clips
                .iter()
                .any(|clip| clip.asset_id == video && clip.start_us == 19 * S)
        );
        assert!(
            placed
                .tracks
                .iter()
                .flat_map(|track| &track.clips)
                .any(|clip| clip.asset_id == sound && clip.start_us == 19 * S)
        );
        desk.apply(vec![Message::Undo]);
        assert_eq!(desk.studio.session.project(), &project);
    }
    #[test]
    fn mixed_import_preserves_good_media_and_names_the_failure() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&root).unwrap();
        let broken = root.join("corrupt.mp4");
        std::fs::write(&broken, b"broken").unwrap();
        let good = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/video/vfr-red-green.mp4");
        let results = vec![import_one(&root, &good), import_one(&root, &broken)];
        let mut studio =
            Studio::with_session(crate::session::Session::in_memory(Project::new("Test")));
        let _ = studio.handle(Message::Imported(results));
        assert_eq!(studio.session.project().assets.len(), 1);
        assert!(studio.library.failures[0].contains("corrupt.mp4"));
        assert_eq!(studio.session.project().duration_us(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn audition_streams_stereo_pcm_without_changing_the_project() {
        let pcm = Arc::new(media::Pcm::new(vec![[0.2, 0.5], [0.3, 0.4]]));
        let samples: Vec<_> = Audition { pcm, index: 0 }.collect();
        assert_eq!(samples, [0.2, 0.5, 0.3, 0.4]);
    }
}

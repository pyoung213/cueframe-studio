//! Recording a take straight onto the timeline: My Voice or a selected speaker's lane, at the
//! playhead. Nothing touches the project until the take is placed, so a refused microphone,
//! silence or an interrupted capture leaves every clip as it was.

use crate::record::{Recorder, Recording, TAKE_LIMIT};
use crate::style;
use cueframe_core::{Micros, Project, TrackKind};
use iced::widget::{button, column, progress_bar, row, text, toggler};
use iced::{Alignment, Element};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Message {
    Start,
    Stop,
    Tick,
    Cleanup(bool),
    Play,
    Place,
    Discard,
}

pub enum Take {
    Recording {
        recorder: Recorder,
        track: Uuid,
        start_us: Micros,
    },
    Review {
        raw: Arc<Recording>,
        cleaned: Arc<Recording>,
        cleanup: bool,
        track: Uuid,
        start_us: Micros,
        /// Why the take can't be placed, or that the capture ended early.
        note: Option<String>,
        problem: bool,
    },
}

impl Take {
    pub fn start(track: Uuid, start_us: Micros) -> Result<Self, String> {
        Ok(Self::Recording {
            recorder: Recorder::start_for(TAKE_LIMIT)?,
            track,
            start_us,
        })
    }

    pub fn recording(&self) -> bool {
        matches!(self, Self::Recording { .. })
    }

    /// Ends a recording and keeps what was captured for review. `Err` means nothing usable was
    /// captured at all.
    pub fn stop(self) -> Result<Self, String> {
        let Self::Recording {
            recorder,
            track,
            start_us,
        } = self
        else {
            return Ok(self);
        };
        let early = recorder.stopped();
        let raw = recorder.finish()?;
        let problem = raw.take_problem();
        let note = problem.clone().or_else(|| {
            early.then(|| {
                if raw.duration() >= TAKE_LIMIT {
                    "Recording stopped at the 30 minute limit.".to_owned()
                } else {
                    "The microphone stopped early; this is what was captured.".to_owned()
                }
            })
        });
        Ok(Self::Review {
            cleaned: Arc::new(raw.cleaned()),
            raw: Arc::new(raw),
            cleanup: true,
            track,
            start_us,
            problem: problem.is_some(),
            note,
        })
    }

    /// The version the user chose to hear and place.
    pub fn chosen(&self) -> Option<&Recording> {
        match self {
            Self::Review {
                raw,
                cleaned,
                cleanup,
                ..
            } => Some(if *cleanup { cleaned } else { raw }),
            Self::Recording { .. } => None,
        }
    }

    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        project: &'a Project,
        map: impl Fn(Message) -> M + Copy + 'a,
    ) -> Element<'a, M> {
        let lane = |id: Uuid| {
            project
                .tracks
                .iter()
                .find(|t| t.id == id)
                .map_or("a missing track", |t| t.name.as_str())
        };
        match self {
            Self::Recording {
                recorder,
                track,
                start_us,
            } => column![
                style::heading("Recording"),
                style::label(format!(
                    "Into {} at {}",
                    lane(*track),
                    style::time(*start_us)
                )),
                text(style::time(recorder.elapsed().as_micros() as Micros)).size(22),
                progress_bar(0.0..=1.0, recorder.level().min(1.0)).girth(6),
                button("Stop")
                    .style(style::primary)
                    .on_press(map(Message::Stop)),
            ]
            .spacing(12)
            .into(),
            Self::Review {
                cleanup,
                track,
                start_us,
                note,
                problem,
                ..
            } => {
                let length = self
                    .chosen()
                    .map_or(0, |r| r.duration().as_micros() as Micros);
                let mut panel = column![
                    style::heading("New take"),
                    style::label(format!(
                        "{} long · {} at {}",
                        style::time(length),
                        lane(*track),
                        style::time(*start_us)
                    )),
                    toggler(*cleanup)
                        .label("Clean up (rumble, quiet ends, level)")
                        .on_toggle(move |on| map(Message::Cleanup(on))),
                ]
                .spacing(12);
                if let Some(note) = note {
                    panel = panel.push(style::label(note.as_str()));
                }
                panel
                    .push(
                        row![
                            button("Play")
                                .style(style::ghost)
                                .on_press_maybe((!problem).then(|| map(Message::Play))),
                            button("Discard")
                                .style(style::ghost)
                                .on_press(map(Message::Discard)),
                            button("Place")
                                .style(style::primary)
                                .on_press_maybe((!problem).then(|| map(Message::Place))),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .into()
            }
        }
    }
}

/// Where a new take goes: the selected clip's lane when it is a voice lane, otherwise the first
/// My Voice (recording) lane.
pub fn target(project: &Project, selected_track: Option<Uuid>) -> Option<Uuid> {
    selected_track
        .and_then(|id| project.tracks.iter().find(|t| t.id == id))
        .filter(|t| matches!(t.kind, TrackKind::Narration | TrackKind::Recording))
        .or_else(|| {
            project
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::Recording)
        })
        .map(|t| t.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_go_to_a_selected_voice_lane_or_my_voice() {
        let project = Project::new("Takes");
        let lane = |kind| project.tracks.iter().find(|t| t.kind == kind).unwrap().id;
        let my_voice = lane(TrackKind::Recording);
        assert_eq!(target(&project, None), Some(my_voice));
        assert_eq!(
            target(&project, Some(lane(TrackKind::Narration))),
            Some(lane(TrackKind::Narration))
        );
        assert_eq!(
            target(&project, Some(lane(TrackKind::Music))),
            Some(my_voice)
        );
        let mut bare = project.clone();
        bare.tracks.retain(|t| t.kind != TrackKind::Recording);
        assert_eq!(target(&bare, None), None);
    }
}

use super::{
    Alignment, Element, Length, Media, Message, Project, Studio, Uuid, button, container, jobs,
    media, mixer, row, style, text,
};
use iced::widget::column;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Mix,
    Track(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    opened: u64,
    revision: u64,
    pub scope: Scope,
}

impl Scope {
    pub fn track(self) -> Option<Uuid> {
        match self {
            Self::Mix => None,
            Self::Track(id) => Some(id),
        }
    }

    pub fn validate(self, project: &Project) -> Result<(), String> {
        match self {
            Self::Track(id) => {
                let track = project
                    .track(id)
                    .map_err(|_| "The chosen track was removed. Choose another output.")?;
                if track.muted || track.clips.is_empty() || track.kind.media() != Media::Audio {
                    return Err(format!(
                        "{} is muted or has no audio. Choose another output.",
                        track.name
                    ));
                }
            }
            Self::Mix => {
                let mut lanes = project
                    .tracks
                    .iter()
                    .filter(|track| track.kind.media() == Media::Audio && !track.clips.is_empty())
                    .peekable();
                if lanes.peek().is_some() && lanes.all(|track| track.muted) {
                    return Err(
                        "All audio tracks are muted. Unmute a track before rendering audio.".into(),
                    );
                }
            }
        }
        Ok(())
    }
}

impl Studio {
    pub fn delivery_request(&self) -> Request {
        Request {
            opened: self.session.opened(),
            revision: self.session.revision(),
            scope: self.delivery.unwrap_or_default(),
        }
    }

    pub fn delivery_view(&self, scope: Scope) -> Element<'_, Message> {
        let project = self.session.project();
        let monitor = self
            .solo
            .and_then(|id| project.track(id).ok())
            .map_or("Off", |track| track.name.as_str());
        let muted = project
            .tracks
            .iter()
            .filter(|track| track.muted && track.kind.media() == Media::Audio)
            .map(|track| track.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let mut options = row![
            text("Export").font(style::BOLD),
            button("Full mix")
                .style(style::chip(scope == Scope::Mix))
                .on_press(Message::Output(Some(Scope::Mix)))
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        for track in project
            .tracks
            .iter()
            .filter(|track| track.kind.media() == Media::Audio && !track.clips.is_empty())
        {
            let choice = Scope::Track(track.id);
            options = options.push(
                button(text(format!("{} only", track.name)).size(13))
                    .style(style::chip(scope == choice))
                    .on_press(Message::Output(Some(choice))),
            );
        }
        let mut content = column![
            options.wrap(),
            style::label(format!(
                "Monitor solo · {monitor}     Muted · {}",
                if muted.is_empty() { "None" } else { &muted }
            ))
        ]
        .spacing(8);
        if let Err(error) = scope.validate(project) {
            content = content.push(text(error).color(style::WARNING).size(13));
        }
        let actions = row![
            button("Cancel")
                .style(style::ghost)
                .on_press(Message::Output(None)),
            button("Save as…")
                .style(style::primary)
                .on_press_maybe((!self.exporting).then_some(Message::SaveOutput))
        ]
        .spacing(6);
        container(
            row![
                container(content).width(Length::Fill),
                container(self.sound_check_view()).width(290),
                actions
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding(12)
        .style(style::panel)
        .into()
    }
}

pub fn analyze(
    project: &Project,
    audio: &mixer::Audio,
    scope: Scope,
) -> Result<cueframe_audio::analysis::Report, String> {
    scope.validate(project)?;
    let frames = mixer::mix_frames(
        project,
        audio,
        scope.track(),
        (0, project.duration_us()),
        &jobs::Progress::default(),
    )?;
    Ok(cueframe_audio::analysis::analyze(&frames, media::RATE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arc, Clip, HashMap, session};
    #[test]
    fn solo_does_not_follow_the_delivery_request() {
        let mut project = Project::new("North");
        let voice = project.tracks[1].id;
        let music = project.tracks[2].id;
        let source = Uuid::new_v4();
        project
            .insert_clip(voice, Media::Audio, Clip::new(source, 0, 0, 200_000))
            .unwrap();
        project
            .insert_clip(
                music,
                Media::Audio,
                Clip::new(source, 5_000_000, 0, 1_000_000),
            )
            .unwrap();
        let audio = HashMap::from([(
            source,
            Arc::new(media::Pcm::new(vec![[0.2, 0.2]; media::RATE as usize])),
        )]);
        let mut studio = Studio::with_session(session::Session::in_memory(project.clone()));
        studio.solo = Some(voice);
        let _ = studio.update(Message::Export);
        let full = studio.delivery_request();
        assert_eq!(full.scope, Scope::Mix);
        assert_eq!(studio.solo, Some(voice));
        let _ = studio.update(Message::Output(Some(Scope::Track(voice))));
        let isolated = studio.delivery_request();
        studio.solo = Some(music);
        assert_eq!(studio.delivery_request(), isolated);
        for scope in [full.scope, isolated.scope] {
            let frames = mixer::mix_frames(
                &project,
                &audio,
                scope.track(),
                (0, 6_000_000),
                &jobs::Progress::default(),
            )
            .unwrap();
            assert_eq!(
                frames[media::RATE as usize * 5 + 500][0].abs() > 0.01,
                scope == Scope::Mix
            );
            let report = analyze(&project, &audio, scope).unwrap();
            assert_eq!(
                report.pauses,
                cueframe_audio::analysis::analyze(&frames, media::RATE).pauses
            );
        }
        project.tracks[1].muted = true;
        project.tracks[2].muted = true;
        assert!(full.scope.validate(&project).is_err());
        project.tracks.remove(1);
        assert!(isolated.scope.validate(&project).is_err());
    }
}

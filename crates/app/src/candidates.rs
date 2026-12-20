use crate::{ClipRef, Message, Page, Studio, media, mixer, store, style};
use cueframe_core::{
    Asset, Clip, ClipAt, Direction, Performance, Project, TurnTiming, retake::Sentence,
};
use iced::Element;
use iced::widget::{button, column, row, scrollable, text};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    request: Uuid,
    cut: Uuid,
    target: ClipAt,
    original: Clip,
    script: Performance,
    #[serde(default)]
    direction: Direction,
    voice: String,
    asset: Asset,
}
impl Candidate {
    fn file(&self, dir: &Path) -> PathBuf {
        dir.join(".takes")
            .join(self.cut.to_string())
            .join(format!("{}.json", self.request))
    }
    fn save(&self, dir: &Path) -> Result<(), String> {
        let path = self.file(dir);
        std::fs::create_dir_all(path.parent().ok_or("No take directory")?)
            .map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec(self).map_err(|e| e.to_string())?)
            .and_then(|()| std::fs::rename(tmp, path))
            .map_err(|e| e.to_string())
    }
    fn project(&self, project: &Project, timing: TurnTiming) -> Result<Project, String> {
        if self.cut != project.id {
            return Err("Choose this take in its original cut.".into());
        }
        let mut audition = project.clone();
        let target = Sentence::whole(self.target, self.original.clone());
        audition
            .replace_sentence(
                &target,
                self.asset.clone(),
                (self.script.clone(), self.direction.clone()),
                self.voice.clone(),
                timing,
            )
            .map_err(|error| error.to_string())?;
        Ok(audition)
    }
}

#[derive(Default)]
pub struct Bank {
    original: Option<Clip>,
    items: Vec<Candidate>,
    pub playing: Option<Uuid>,
}

#[derive(Clone, Debug)]
pub enum Action {
    Compare(Option<Uuid>),
    Commit(Uuid, TurnTiming),
    Discard(Uuid),
    Stop,
}

impl Bank {
    pub fn open(&mut self, dir: &Path, project: &Project, target: ClipRef, original: Clip) {
        let cut = project.id;
        let mut items: Vec<Candidate> = std::fs::read_dir(dir.join(".takes").join(cut.to_string()))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                serde_json::from_slice::<Candidate>(&std::fs::read(entry.path()).ok()?).ok()
            })
            .filter(|item| {
                item.cut == cut
                    && project.asset(item.asset.id).is_none()
                    && item.original.asset_id == original.asset_id
                    && item.target.track == target.track
                    && item.target.clip == target.clip
                    && item.asset.file == format!("{}.wav", item.asset.id.simple())
            })
            .collect();
        items.sort_by_key(|item| item.asset.name.clone());
        *self = Self {
            original: Some(original),
            items,
            playing: None,
        };
    }
    pub fn view(&self) -> Element<'_, Message> {
        let compare = |title: &'static str, id: Option<Uuid>| {
            button(text(title).size(12))
                .style(style::chip(self.playing == Some(id.unwrap_or(Uuid::nil()))))
                .on_press(Message::Candidate(Action::Compare(id)))
        };
        let mut lines = column![
            row![
                compare("A · Original", None),
                style::label(format!(
                    "{} available",
                    style::time(self.original.as_ref().map_or(0, |clip| clip.duration_us))
                )),
                button(text("Stop").size(12))
                    .style(style::ghost)
                    .on_press(Message::Candidate(Action::Stop))
            ]
            .spacing(6)
        ]
        .spacing(6);
        for item in &self.items {
            let id = item.request;
            let duration = item.asset.duration_us.unwrap_or_default();
            let over = duration.saturating_sub(item.original.duration_us);
            let title = if over > 0 {
                format!(
                    "{} · {} · +{} over",
                    item.asset.name,
                    style::time(duration),
                    style::time(over)
                )
            } else {
                format!("{} · {}", item.asset.name, style::time(duration))
            };
            let commit = |label, timing| {
                button(text(label).size(11))
                    .style(style::ghost)
                    .on_press(Message::Candidate(Action::Commit(id, timing)))
            };
            lines = lines.push(style::label(title)).push(
                row![
                    compare("B · Listen", Some(id)),
                    commit("Keep timing", TurnTiming::Keep),
                    commit("Ripple", TurnTiming::Ripple),
                    button(text("Discard").size(11))
                        .style(style::ghost)
                        .on_press(Message::Candidate(Action::Discard(id)))
                ]
                .spacing(4)
                .wrap(),
            );
        }
        scrollable(lines).height(106).into()
    }
    pub fn active(&self) -> bool {
        self.original.is_some()
    }
    pub fn available(&self) -> bool {
        !self.items.is_empty()
    }
}

impl Studio {
    pub fn save_candidate(&mut self, bytes: &[u8]) -> Result<(), String> {
        let Some(target) = self.narration.target else {
            return Ok(());
        };
        let Some(original) = self.bank.original.clone() else {
            return Ok(());
        };
        let Some(((script, direction), voice)) = self.narration.generated() else {
            return Ok(());
        };
        let name = format!("Take {} · {}", self.bank.items.len() + 1, voice.name);
        let dir = self.session.dir();
        let (asset, _) = store::add_wav(dir, &name, bytes)?;
        let candidate = Candidate {
            request: self.narration.request,
            cut: self.session.project().id,
            target: ClipAt {
                track: target.track,
                clip: target.clip,
            },
            original,
            script,
            direction,
            voice: voice.id,
            asset,
        };
        candidate.save(dir)?;
        self.bank.items.push(candidate);
        Ok(())
    }
    pub fn candidate_action(&mut self, action: Action) -> Result<(), String> {
        match action {
            Action::Stop => self.stop(),
            Action::Discard(id) => {
                if let Some(index) = self.bank.items.iter().position(|item| item.request == id) {
                    self.stop();
                    std::fs::remove_file(self.bank.items[index].file(self.session.dir()))
                        .map_err(|e| e.to_string())?;
                    self.bank.items.remove(index);
                }
            }
            Action::Compare(id) => self.compare_take(id)?,
            Action::Commit(id, timing) => {
                let item = self
                    .bank
                    .items
                    .iter()
                    .find(|item| item.request == id)
                    .ok_or("Choose a take first.")?;
                let project = item.project(self.session.project(), timing)?;
                let pcm = media::decode(&store::media_path(self.session.dir(), &item.asset))?;
                let target = ClipRef {
                    track: item.target.track,
                    clip: item.target.clip,
                };
                let asset = item.asset.id;
                self.stop();
                self.session
                    .edit(None, |current| {
                        *current = project;
                        Ok(())
                    })
                    .map_err(|e| e.to_string())?;
                self.audio.insert(asset, Arc::new(pcm));
                self.selected = Some(target);
                self.page = Page::Editor;
                if let Some(speaker) = &mut self.speaker {
                    speaker.preview = None;
                }
                self.narration = crate::narration::Narration::new();
                self.narration.ready = matches!(self.engine, crate::EngineState::Ready);
                self.bank = Bank::default();
            }
        }
        Ok(())
    }

    fn compare_take(&mut self, id: Option<Uuid>) -> Result<(), String> {
        let original = self
            .bank
            .original
            .as_ref()
            .ok_or("Select a narration clip first.")?;
        let start = original.start_us.saturating_sub(1_000_000);
        let longest = self
            .bank
            .items
            .iter()
            .filter_map(|item| item.asset.duration_us)
            .max()
            .unwrap_or(0)
            .max(original.duration_us);
        let end = original.start_us + longest + 1_000_000;
        let mut audio = self.audio.clone();
        let project = if let Some(id) = id {
            let item = self
                .bank
                .items
                .iter()
                .find(|item| item.request == id)
                .ok_or("Take missing.")?;
            let projection = item.project(self.session.project(), TurnTiming::Ripple)?;
            let pcm = media::decode(&store::media_path(self.session.dir(), &item.asset))?;
            audio.insert(item.asset.id, Arc::new(pcm));
            projection
        } else {
            self.session.project().clone()
        };
        let from = if self.bank.playing.is_some() && (start..end).contains(&self.playhead) {
            self.playhead
        } else {
            start
        };
        self.narration.playing = false;
        let mut mix = mixer::Mix::new(&project, &audio, from, None);
        let levels = mix.meters();
        let clock = mixer::Clock::default();
        self.stop();
        let speaker = self.speaker().ok_or("Audio output unavailable.")?;
        speaker.preview = None;
        let player = rodio::Player::connect_new(speaker.sink.mixer());
        player.append(mixer::Playback::new(mix, clock.clone()));
        speaker.timeline = Some(player);
        self.playing = Some(crate::Playing {
            levels,
            live: None,
            clock,
            from,
            looped: None,
        });
        self.playhead = from;
        self.preview_until = Some(end.min(project.duration_us()));
        self.bank.playing = Some(id.unwrap_or(Uuid::nil()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{desk, record, session};

    #[test]
    fn compare_reopen_replace_and_undo() {
        let project = desk::finished_cut();
        let lane = &project.tracks[1];
        let original = lane.clips[0].clone();
        let target = ClipRef {
            track: lane.id,
            clip: original.id,
        };
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let mut session = session::Session::in_memory(project.clone());
        session.open(dir.clone(), project.clone());
        let mut studio = Studio::with_session(session);
        for seconds in [2, 3] {
            let bytes = record::Recording {
                samples: vec![0.2; 8000 * seconds],
                rate: 8000,
            }
            .wav_bytes()
            .unwrap();
            let (asset, _) = store::add_wav(&dir, &format!("Take {seconds}"), &bytes).unwrap();
            Candidate {
                request: Uuid::new_v4(),
                cut: project.id,
                target: ClipAt {
                    track: target.track,
                    clip: target.clip,
                },
                original: original.clone(),
                script: Performance::from_text("New line."),
                direction: Direction::default(),
                voice: "Ryan".into(),
                asset,
            }
            .save(&dir)
            .unwrap();
        }
        studio.bank.open(&dir, &project, target, original.clone());
        assert_eq!(studio.bank.items.len(), 2);
        let take = studio.bank.items[0].clone();
        let mut stale = project.clone();
        stale.tracks[1].clips[0].gain_db = -4.;
        assert!(take.project(&stale, TurnTiming::Ripple).is_err());
        for item in &studio.bank.items {
            let preview = item
                .project(studio.session.project(), TurnTiming::Keep)
                .unwrap();
            assert_eq!(preview.tracks[2], project.tracks[2]);
            assert_eq!(preview.tracks[1].clips[1], lane.clips[1]);
        }
        assert_eq!(studio.session.project(), &project);
        studio
            .candidate_action(Action::Commit(take.request, TurnTiming::Ripple))
            .unwrap();
        assert_eq!(
            studio.session.project().tracks[1].clips[1].start_us,
            5_000_000
        );
        assert!(studio.session.undo(session::Actor::Person).unwrap());
        assert_eq!(studio.session.project(), &project);
        studio.bank.open(&dir, &project, target, original);
        studio
            .candidate_action(Action::Discard(take.request))
            .unwrap();
        assert!(store::media_path(&dir, &take.asset).exists());
        assert!(!take.file(&dir).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

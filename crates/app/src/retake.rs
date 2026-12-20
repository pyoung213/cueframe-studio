use crate::{Message, Page, Studio, mixer, store, timeline::ClipRef};
use cueframe_core::{ClipAt, Direction, Performance, TurnTiming};
use iced::Task;
use rodio::Source;
use std::{sync::Arc, time::Duration};

impl Studio {
    pub(super) fn open_sentence(
        &mut self,
        at: ClipRef,
        word: usize,
        last: Option<usize>,
    ) -> Task<Message> {
        if self.reviewing() {
            return Task::none();
        }
        let id = ClipAt {
            track: at.track,
            clip: at.clip,
        };
        let project = self.session.project();
        let range = match last {
            Some(last) => project.phrase(id, word, last),
            None => project.sentence(id, word),
        };
        let sentence = match range {
            Ok(selection) => selection,
            Err(error) => {
                self.notice = Some(error.to_string());
                return Task::none();
            }
        };
        let voice = self.clip(at).and_then(|(_, clip)| clip.voice_id.clone());
        self.page = Page::Narration;
        let task = self
            .narration
            .open(sentence.script.clone(), at, voice, &self.voices.profiles);
        self.narration.sentence = Some(sentence);
        task.map(Message::Narration)
    }

    pub(super) fn sentence_take(
        &mut self,
        bytes: &[u8],
        script: (Performance, Direction),
        voice: String,
        timing: TurnTiming,
        preview: bool,
    ) -> Result<(), String> {
        if self.reviewing() {
            return Ok(());
        }
        let selection = self
            .narration
            .sentence
            .as_ref()
            .ok_or("Choose a sentence first.")?;
        let (asset, pcm) = store::add_wav(self.session.dir(), "Sentence", bytes)?;
        let path = store::media_path(self.session.dir(), &asset);
        let id = asset.id;
        let start = selection.start_us.saturating_sub(1_000_000);
        let fitted = self
            .narration
            .fit_target
            .map(|duration| selection.fit(duration));
        let selection = fitted.as_ref().unwrap_or(selection);
        let end =
            selection.start_us + self.narration.fit_target.unwrap_or(pcm.duration_us()) + 1_000_000;
        let mut project = self.session.project().clone();
        let placed = project.replace_sentence(selection, asset, script, voice, timing);
        if preview || placed.is_err() {
            let _ = std::fs::remove_file(&path);
        }
        let at = placed.map_err(|error| error.to_string())?;
        if preview {
            let mut audio = self.audio.clone();
            audio.insert(id, Arc::new(pcm));
            let mix = mixer::Mix::new(&project, &audio, start, self.solo);
            let source = mixer::Playback::new(mix, mixer::Clock::default())
                .take_duration(Duration::from_micros(end - start));
            self.stop();
            let speaker = self.speaker().ok_or("Audio output is unavailable.")?;
            let player = rodio::Player::connect_new(speaker.sink.mixer());
            player.append(source);
            speaker.preview = Some(player);
        } else {
            self.session
                .edit(None, |current| {
                    *current = project;
                    Ok(())
                })
                .map_err(|error| error.to_string())?;
            self.audio.insert(id, Arc::new(pcm));
            let selected = ClipRef {
                track: at.track,
                clip: at.clip,
            };
            self.selected = Some(selected);
            self.story_pick = None;
            self.narration.sentence = None;
            self.narration.placed(selected);
            self.page = Page::Editor;
            self.restart();
        }
        Ok(())
    }
}

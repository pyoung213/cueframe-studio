//! Taking room noise and breaths out of a voice track: the strengths in the rack, a comparison
//! at matched level, and listening through each recording in the background before it can play.

use crate::{Adjust, Message, Studio, mixer, style};
use cueframe_core::cleanup::VoiceCleanup;
use cueframe_core::{Project, Track};
use iced::widget::{Space, button, column, row, slider, text};
use iced::{Alignment, Element, Length, Task};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Open(bool),
    Noise(f32),
    Breaths(f32),
    Bypass,
    /// Plays the recording as it is, at the cleaned voice's level.
    Original(bool),
}

/// The recordings on a track whose sound is loaded, each once.
fn recordings<'a>(
    track: &'a Track,
    audio: &'a mixer::Audio,
) -> impl Iterator<Item = (Uuid, &'a Arc<crate::media::Pcm>)> {
    let mut seen = HashSet::new();
    track
        .clips
        .iter()
        .filter(move |clip| seen.insert(clip.asset_id))
        .filter_map(|clip| Some((clip.asset_id, audio.get(&clip.asset_id)?)))
}

impl Studio {
    pub fn cleaning_action(&mut self, action: Action) {
        let Some(id) = self.track_editor else {
            return;
        };
        let Ok(track) = self.shown().track(id) else {
            return;
        };
        let was = track.voice_cleanup;
        let set = match action {
            Action::Open(open) => {
                let compared = std::mem::take(&mut self.rack.original);
                self.rack.cleaning = open;
                if compared || self.rack.dry.take().is_some() {
                    self.restart();
                }
                return;
            }
            Action::Original(original) => {
                self.rack.original = original;
                self.restart();
                return;
            }
            Action::Noise(noise) => VoiceCleanup {
                noise,
                bypassed: false,
                ..was
            },
            Action::Breaths(breaths) => VoiceCleanup {
                breaths,
                bypassed: false,
                ..was
            },
            Action::Bypass => VoiceCleanup {
                bypassed: !was.bypassed,
                ..was
            },
        };
        // Changing it is heard at once.
        self.rack.original = false;
        self.adjust(Adjust::Cleanup(id, set));
        if matches!(action, Action::Bypass) {
            self.finish_adjusting();
        }
    }

    /// Listens through the recordings that noise or breaths are taken out of, off the main thread
    /// and once each. They play as they are until that is done.
    pub fn listen(&mut self) -> Task<Message> {
        let wanted: Vec<_> = self
            .session
            .project()
            .tracks
            .iter()
            .filter(|track| {
                track.voice_cleanup.active()
                    || (self.rack.cleaning && self.track_editor == Some(track.id))
            })
            .flat_map(|track| recordings(track, &self.audio))
            .filter(|(id, pcm)| pcm.heard_through().is_none() && !self.listening.contains(id))
            .map(|(id, pcm)| (id, pcm.clone()))
            .collect();
        Task::batch(wanted.into_iter().map(|(id, pcm)| {
            self.listening.insert(id);
            Task::perform(
                async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        pcm.restoration();
                    })
                    .await;
                },
                move |()| Message::Listened(id),
            )
        }))
    }

    pub fn listened(&mut self, id: Uuid) {
        self.listening.remove(&id);
        self.restart();
    }

    /// `project` with a track's recordings as they are, at the level of the cleaned voice.
    pub fn as_recorded(&self, project: &Project, track: Uuid) -> Project {
        let mut project = project.clone();
        let Some(lane) = project.tracks.iter_mut().find(|lane| lane.id == track) else {
            return project;
        };
        let cleanup = lane.voice_cleanup;
        if cleanup.active() {
            let heard = recordings(lane, &self.audio).filter_map(|(_, pcm)| pcm.heard_through());
            let [whole, left] = heard
                .map(|found| found.speech(cleanup.noise))
                .fold([0.0; 2], |sum, each| [sum[0] + each[0], sum[1] + each[1]]);
            if whole > 0.0 && left > 0.0 {
                lane.gain_db += (10.0 * (left / whole).log10()) as f32;
            }
        }
        lane.voice_cleanup = VoiceCleanup::default();
        project
    }

    pub(super) fn cleaning_view<'a>(&'a self, track: &'a Track) -> Option<Element<'a, Message>> {
        if !self.rack.cleaning || !track.voiced() {
            return None;
        }
        let send = |action| Message::Cleaning(action);
        let cleanup = track.voice_cleanup;
        let set = cleanup.noise > 0.0 || cleanup.breaths > 0.0;
        let side = |name, original: bool| {
            button(text(name).size(12))
                .padding([5, 9])
                .style(style::chip(self.rack.original == original))
                .on_press(send(Action::Original(original)))
        };
        let mut header = row![
            button(text("‹ Rack").size(12))
                .style(style::ghost)
                .on_press(send(Action::Open(false))),
            text(format!(
                "{} · Noise and breaths",
                style::fit(&track.name, 145., 14.)
            ))
            .font(style::BOLD)
            .size(14),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if set {
            header = header
                .push(
                    button(text(if cleanup.bypassed { "Bypassed" } else { "On" }).size(11))
                        .style(style::chip(!cleanup.bypassed))
                        .on_press(send(Action::Bypass)),
                )
                .push(Space::new().width(12))
                .push(side("Recording", true))
                .push(side("Cleaned", false));
        }
        header = header
            .push(Space::new().width(Length::Fill))
            .push(crate::icon::Icon::Close.tool("Close rack", Message::TrackEditor(None)));
        let (noise, breaths) = self.findings(track);
        let strength = |name, value: f32, found, action: fn(f32) -> Action| {
            column![
                row![
                    text(name).size(13),
                    Space::new().width(Length::Fill),
                    text(format!("{:.0}%", value * 100.0)).size(12)
                ],
                slider(0.0..=1.0, value, move |value| Message::Cleaning(action(
                    value
                )))
                .step(0.01_f32)
                .on_release(Message::AdjustDone),
                style::label(found),
            ]
            .spacing(6)
            .width(320)
        };
        let body = row![
            strength("Room noise", cleanup.noise, noise, Action::Noise),
            strength("Breaths", cleanup.breaths, breaths, Action::Breaths),
            style::label(
                "Runs before the de-esser, tone and rack.\nNoise that changes, music and breaths that run\ninto a word stay. The recording itself is kept.",
            ),
        ]
        .spacing(32);
        Some(column![header, body].spacing(12).into())
    }

    /// What was found in the track's recordings, in words.
    fn findings(&self, track: &Track) -> (String, String) {
        let (mut waiting, mut rooms, mut breaths) = (false, Vec::new(), 0);
        for (_, pcm) in recordings(track, &self.audio) {
            match pcm.heard_through() {
                Some(found) => {
                    rooms.extend(found.noise_db);
                    breaths += found.breaths;
                }
                None => waiting = true,
            }
        }
        if waiting {
            let listening = "Listening to the recordings…".to_owned();
            return (listening.clone(), listening);
        }
        let noise = rooms.iter().copied().reduce(f32::max).map_or_else(
            || "No steady noise found, so this changes nothing.".to_owned(),
            |loudest| format!("Steady noise found at {loudest:.0} dBFS."),
        );
        let breaths = match breaths {
            0 => "No breaths found by themselves, so this changes nothing.".to_owned(),
            1 => "1 breath found.".to_owned(),
            many => format!("{many} breaths found."),
        };
        (noise, breaths)
    }
}

/// The rack's button that opens these settings, with how they are set.
pub fn opener(track: &Track) -> Element<'static, Message> {
    let cleanup = track.voice_cleanup;
    let state = if cleanup.active() {
        "On"
    } else if cleanup.bypassed {
        "Bypassed"
    } else {
        "Off"
    };
    button(text(format!("Noise and breaths · {state}")).size(11))
        .padding([2, 8])
        .style(style::chip(cleanup.active()))
        .on_press(Message::Cleaning(Action::Open(true)))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, finished_cut};
    use crate::media::{Pcm, RATE};

    /// A buzz from 1 to 2 s over a steady hiss.
    fn noisy() -> Arc<Pcm> {
        let mut state = 88_172_645_463_325_252_u64;
        let frame = |index: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let hiss = 0.01 * ((state >> 40) as f32 / (1_u64 << 23) as f32 - 1.0);
            let voice = (1..=8).map(|n| (index as f32 * 0.017 * n as f32).sin() / n as f32);
            let on = (RATE..2 * RATE).contains(&index);
            [hiss + if on { 0.2 * voice.sum::<f32>() } else { 0.0 }; 2]
        };
        Arc::new(Pcm::new((0..4 * RATE).map(frame).collect()))
    }

    #[test]
    fn strengths_are_one_step_each_and_the_recording_is_compared_at_the_same_level() {
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1440., 900.));
        let lane = desk.studio.session.project().tracks[1].clone();
        for clip in &lane.clips {
            desk.studio.audio.insert(clip.asset_id, noisy());
        }
        desk.apply(vec![Message::TrackEditor(Some(lane.id))]);
        desk.click("Noise and breaths · Off");
        desk.at("Listening to the recordings…");
        for clip in &lane.clips {
            desk.studio.audio[&clip.asset_id].restoration();
        }
        desk.apply(vec![Message::Listened(lane.clips[0].asset_id)]);
        assert!(desk.find("Listening to the recordings…").is_err());
        desk.at("No breaths found by themselves, so this changes nothing.");

        let before = desk.studio.session.project().clone();
        desk.apply(vec![
            Message::Cleaning(Action::Noise(0.4)),
            Message::Cleaning(Action::Noise(1.0)),
            Message::AdjustDone,
        ]);
        let cleaned = desk.studio.session.project().clone();
        assert!(cleaned.tracks[1].voice_cleanup.active());
        assert_eq!(*desk.studio.heard(), cleaned);
        desk.click("Recording");
        let heard = desk.studio.heard().into_owned();
        assert!(!heard.tracks[1].voice_cleanup.active());
        let matched = heard.tracks[1].gain_db - cleaned.tracks[1].gain_db;
        assert!((-0.5..=0.0).contains(&matched), "{matched}");
        assert_eq!(desk.studio.session.project(), &cleaned, "only heard");
        desk.click("Cleaned");
        desk.click("On");
        assert!(
            !desk.studio.session.project().tracks[1]
                .voice_cleanup
                .active()
        );
        desk.click("Bypassed");
        assert_eq!(desk.studio.session.project(), &cleaned);
        desk.click("‹ Rack");
        desk.at("Noise and breaths · On");
        for _ in 0..3 {
            desk.apply(vec![Message::Undo]);
        }
        assert_eq!(desk.studio.session.project(), &before);
    }

    #[test]
    fn playing_seeking_and_rendering_take_out_the_same() {
        let project = finished_cut();
        let clip = project.tracks[1].clips[0].clone();
        let mut solo = project.clone();
        for (index, track) in solo.tracks.iter_mut().enumerate() {
            track.clips.retain(|c| index == 1 && c.id == clip.id);
            track.tone = cueframe_core::Tone::default();
            track.effects = (index == 1).then(|| cueframe_core::Effects {
                order: vec![cueframe_core::Stage::Utility],
                ..cueframe_core::Effects::new(cueframe_core::Preset::Clean)
            });
        }
        let sound = noisy();
        let audio = mixer::Audio::from([(clip.asset_id, sound.clone())]);
        let progress = crate::jobs::Progress::default();
        let render = |project: &Project, from| {
            let range = (from, project.duration_us());
            mixer::mix_frames(project, &audio, None, range, &progress).unwrap()
        };
        let plain = render(&solo, 0);
        assert!(sound.heard_through().is_none(), "nothing asked for it");
        solo.tracks[1].voice_cleanup = VoiceCleanup {
            noise: 1.0,
            ..VoiceCleanup::default()
        };
        // The editor starts at once with the recording as it is.
        let mut now = mixer::Mix::monitor(&solo, &audio, clip.start_us, None, None);
        let mut block = vec![[0.0; 2]; 512];
        now.next_block(&mut block);
        let start = mixer::to_frames(clip.start_us) as usize;
        assert_eq!(block[..], plain[start..start + 512]);

        let cleaned = render(&solo, 0);
        let power = |frames: &[[f32; 2]]| frames.iter().map(|f| f[0] * f[0]).sum::<f32>();
        let quiet = start + 4_800..start + 20_000;
        let left = power(&cleaned[quiet.clone()]) / power(&plain[quiet]);
        assert!(left < 0.05, "{left}");
        let later = clip.start_us + 1_500_000;
        let from = mixer::to_frames(later) as usize;
        assert_eq!(render(&solo, later)[..], cleaned[from..]);
        let mut now = mixer::Mix::monitor(&solo, &audio, later, None, None);
        now.next_block(&mut block);
        assert_eq!(block[..], cleaned[from..from + 512]);
        solo.tracks[1].voice_cleanup.bypassed = true;
        assert_eq!(render(&solo, 0), plain);
    }
}

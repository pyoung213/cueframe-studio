use crate::{Adjust, Message, Studio, ducking, media, sound_presets, style, tone_controls};
use cueframe_core::{Effects, Media, Parameter, Stage, Track, TrackKind};
use iced::widget::{button, column, container, mouse_area, row, slider, text};
use iced::{Alignment, Element, Length};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    Dry(Uuid),
    Grab(Stage),
    Hover(Stage),
    Release,
    Shift(bool),
}

#[derive(Default)]
pub struct Rack {
    pub pending: Option<Uuid>,
    pub dry: Option<Uuid>,
    pub dragging: Option<(Stage, Stage)>,
    focused: Option<Stage>,
}

impl Studio {
    pub fn set_effects(&mut self, track: Uuid, effects: Option<Effects>) {
        if let Some(value) = &effects
            && let Err(error) = cueframe_audio::tone::preset_chain(value)
                .and_then(|spec| cueframe_audio::Chain::new(&spec, media::RATE as f32))
        {
            self.notice = Some(format!("Previous sound retained · {error}"));
            return;
        }
        if self
            .shown()
            .track(track)
            .is_ok_and(|lane| lane.effects != effects)
        {
            self.command(cueframe_core::Command::TrackEffects { track, effects });
        }
    }

    pub fn rack_action(&mut self, action: Action) {
        let Some(id) = self.track_editor else {
            return;
        };
        let Ok(track) = self.shown().track(id) else {
            return;
        };
        let mut settings = track.effects.clone();
        match action {
            Action::Dry(track) if id == track => {
                self.rack.dry = (self.rack.dry != Some(id)).then_some(id);
                self.restart();
            }
            Action::Grab(stage) => {
                self.rack.dragging = Some((stage, stage));
                self.rack.focused = Some(stage);
            }
            Action::Hover(target) => {
                if let Some((_, over)) = &mut self.rack.dragging {
                    *over = target;
                }
            }
            Action::Release => {
                if let Some((stage, target)) = self.rack.dragging.take()
                    && stage != target
                    && let Some(value) = &mut settings
                    && let Some(to) = value.order.iter().position(|item| *item == target)
                {
                    value.move_stage(stage, to);
                    self.set_effects(id, settings);
                }
            }
            Action::Shift(right) => {
                if let Some(value) = &mut settings
                    && let Some(stage) = self.rack.focused.or_else(|| value.order.first().copied())
                    && let Some(at) = value.order.iter().position(|item| *item == stage)
                {
                    self.rack.focused = Some(stage);
                    value.move_stage(stage, if right { at + 1 } else { at.saturating_sub(1) });
                    self.set_effects(id, settings);
                }
            }
            Action::Dry(_) => {}
        }
    }

    pub fn rack_view(&self) -> Option<Element<'_, Message>> {
        let id = self.track_editor?;
        let track = self.shown().track(id).ok()?;
        if track.kind.media() != Media::Audio
            || self.review.is_some()
            || self.take.is_some()
            || self.adding_track
        {
            return None;
        }
        let dry = self.rack.dry == Some(id);
        let selected = self.selected.is_some_and(|target| target.track == id);
        let header = row![
            text(style::fit(&track.name, 145., 14.))
                .font(style::BOLD)
                .size(14),
            button(text(if dry { "Hear effects" } else { "Compare dry" }).size(11))
                .style(style::chip(dry))
                .on_press(Message::Rack(Action::Dry(id))),
            crate::icon::Icon::Close.tool("Close rack", Message::TrackEditor(None))
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let level = row![
            style::label("Level"),
            slider(-24.0..=12., track.gain_db, move |value| Message::Adjust(
                Adjust::TrackGain(id, value)
            ))
            .step(0.5_f32)
            .on_release(Message::AdjustDone),
            style::label(format!("{:+.1} dB", track.gain_db))
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let channel = column![header, sound_presets(track), level]
            .spacing(6)
            .width(320);
        let controls = if track.kind == TrackKind::Music {
            ducking(track)
        } else {
            voice_controls(track, selected)
        };
        let stages = if let Some(effects) = &track.effects {
            self.stages(track, effects)
        } else {
            style::label("Choose a preset to add devices.")
        };
        let rack = row![
            channel,
            container(controls).width(320),
            container(stages).width(420)
        ]
        .spacing(18)
        .align_y(Alignment::Center);
        Some(
            container(iced::widget::scrollable(rack).direction(
                iced::widget::scrollable::Direction::Horizontal(
                    iced::widget::scrollable::Scrollbar::new(),
                ),
            ))
            .width(Length::Fill)
            .padding([8, 14])
            .style(style::panel)
            .into(),
        )
    }

    fn stages<'a>(&self, track: &Track, effects: &Effects) -> Element<'a, Message> {
        let mut devices = row![].spacing(4);
        let id = track.id;
        for stage in effects.all_stages() {
            let enabled = effects.enabled(stage);
            let highlighted = self
                .rack
                .dragging
                .map(|(_, target)| target)
                .or(self.rack.focused)
                == Some(stage);
            let title = mouse_area(
                container(text(stage.name()).size(12))
                    .padding(6)
                    .center_x(Length::Fill),
            )
            .interaction(iced::mouse::Interaction::Grab)
            .on_press(Message::Rack(Action::Grab(stage)));
            let mut toggled = effects.clone();
            toggled.toggle(stage);
            let toggle = button(text(if enabled { "On" } else { "Bypassed" }).size(11))
                .style(style::chip(enabled))
                .on_press(Message::TrackEffects(id, Some(toggled)));
            let panel = container(column![title, toggle].spacing(4).align_x(Alignment::Center))
                .padding(5)
                .width(100)
                .style(if highlighted {
                    style::panel
                } else {
                    style::card
                });
            devices = devices.push(
                mouse_area(panel)
                    .on_enter(Message::Rack(Action::Hover(stage)))
                    .on_release(Message::Rack(Action::Release)),
            );
        }
        column![
            style::label("Signal flow · drag device titles or use Alt + ← / →"),
            devices,
            style::label(if track.kind == TrackKind::Music {
                "Ducking follows the rack."
            } else {
                "De-esser and tone run before the rack."
            })
        ]
        .spacing(5)
        .into()
    }
}
fn voice_controls(track: &Track, selected: bool) -> Element<'_, Message> {
    let id = track.id;
    let label = button(text("De-esser").size(12))
        .style(style::nav(false))
        .on_press_maybe(selected.then_some(Message::Automate(Parameter::DeEss)));
    column![
        tone_controls(track, selected),
        row![
            label,
            slider(0.0..=1., track.de_ess, move |amount| Message::Adjust(
                Adjust::DeEss(id, amount)
            ))
            .step(0.01_f32)
            .on_release(Message::AdjustDone),
            style::label(format!("{:.0}%", track.de_ess * 100.))
        ]
        .spacing(6)
        .align_y(Alignment::Center)
    ]
    .spacing(4)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, finished_cut};
    use cueframe_core::Preset;
    #[test]
    fn drag_bypassed_device_and_reopen() {
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1280., 800.));
        let id = desk.studio.session.project().tracks[1].id;
        desk.apply(vec![Message::TrackEditor(Some(id))]);
        desk.click("Podcast");
        desk.at("Air");
        desk.at("Warmth");
        desk.at("De-esser");
        let mut effects = Effects::new(Preset::Podcast);
        effects.toggle(Stage::Compressor);
        desk.apply(vec![Message::TrackEffects(id, Some(effects.clone()))]);
        desk.at("Bypassed");
        let before = desk.studio.session.project().clone();
        let start = desk.at("Compressor").center();
        let end = desk.at("EQ").center();
        desk.drag(start, &[end]);
        let moved = desk.studio.session.project();
        let settings = moved.tracks[1].effects.as_ref().unwrap();
        assert_eq!(settings.order[1], Stage::Compressor);
        assert!(!settings.enabled(Stage::Compressor));
        let saved = serde_json::to_vec(moved).unwrap();
        let reopened: cueframe_core::Project = serde_json::from_slice(&saved).unwrap();
        assert_eq!(&reopened, moved);
        desk.apply(vec![Message::Undo]);
        assert_eq!(desk.studio.session.project(), &before);
        desk.apply(vec![Message::TrackEditor(Some(id))]);
        desk.click("Bypassed");
        desk.click("Compare dry");
        assert_eq!(desk.studio.rack.dry, Some(id));
        let music = desk.studio.session.project().tracks[2].id;
        desk.apply(vec![Message::TrackEditor(Some(music))]);
        assert!(desk.studio.rack.dry.is_none());
        assert!(desk.find("Air").is_err());
    }
}

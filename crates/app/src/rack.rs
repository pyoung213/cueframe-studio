use crate::{Adjust, Knob, Message, Studio, ducking, knob, media, sound_presets, style, timeline};
use cueframe_core::{Effects, Media, Micros, Parameter, Stage, Tone, Track, TrackKind};
use iced::widget::{button, canvas, column, container, mouse_area, row, slider, text};
use iced::{Alignment, Element, Length};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Action {
    Dry(Uuid),
    Automate(Parameter),
    Grab(Stage),
    Hover(Stage),
    Release,
    Shift(bool),
    /// Puts a device in the rack and opens its settings.
    Add(Stage),
}

#[derive(Default)]
pub struct Rack {
    pub pending: Option<Uuid>,
    pub dry: Option<Uuid>,
    pub dragging: Option<(Stage, Stage)>,
    focused: Option<Stage>,
    /// The device whose settings are shown, its chosen EQ band and a value being typed.
    pub open: Option<Stage>,
    pub band: usize,
    pub typed: Option<(crate::devices::Field, String)>,
    /// The noise and breath settings are open, and whether the recording is heard as it is.
    pub cleaning: bool,
    pub original: bool,
    /// The saved chains, while they are open.
    pub chains: Option<crate::chains::Shelf>,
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
            Action::Automate(parameter) => {
                if self.selected.is_some_and(|at| at.track == id) {
                    self.selection(Message::Automate(parameter));
                    // Stays open, so the knob can be watched against the curve.
                    self.track_editor = Some(id);
                } else {
                    self.notice = Some(format!(
                        "Click a clip on {} first. {parameter} is drawn on one clip at a time.",
                        track.name
                    ));
                }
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
            Action::Add(stage) => {
                if let Some(value) = &mut settings
                    && !value.order.contains(&stage)
                {
                    value.toggle(stage);
                    self.set_effects(id, settings);
                    self.device_action(crate::devices::Action::Open(Some(stage)));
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
        if let Some(device) = self
            .chains_view(track)
            .or_else(|| self.cleaning_view(track))
            .or_else(|| self.device_view(track))
        {
            return Some(
                container(device)
                    .width(Length::Fill)
                    .padding([8, 14])
                    .style(style::panel)
                    .into(),
            );
        }
        let dry = self.rack.dry == Some(id);
        let header = row![
            text(style::fit(&track.name, 145., 14.))
                .font(style::BOLD)
                .size(14),
            button(text(if dry { "Hear effects" } else { "Compare dry" }).size(11))
                .style(style::chip(dry))
                .on_press(Message::Rack(Action::Dry(id))),
            crate::chains::opener(),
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
            voice_controls(track, self.playhead)
        };
        let stages = if let Some(effects) = &track.effects {
            self.stages(track, effects)
        } else {
            style::label("Choose a preset to add devices.")
        };
        let rack = row![channel, container(controls).width(320), stages]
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
        for &stage in &effects.order {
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
            let state = if enabled { "On" } else { "Bypassed" };
            let toggle = button(text(state).size(11))
                .style(style::chip(enabled))
                .on_press(Message::TrackEffects(id, Some(toggled)));
            let edit = button(
                text(if effects.edited(stage) {
                    "Edit •"
                } else {
                    "Edit"
                })
                .size(11),
            )
            .style(style::nav(false))
            .on_press(Message::Device(crate::devices::Action::Open(Some(stage))));
            let buttons = row![toggle]
                .push(crate::devices::editable(stage).then_some(edit))
                .spacing(2);
            let panel = container(
                column![title, buttons]
                    .spacing(4)
                    .align_x(Alignment::Center),
            )
            .padding(5)
            .width(108)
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
        let mut heading = row![style::label(
            "Signal flow · drag device titles or use Alt + ← / →"
        )]
        .spacing(6)
        .align_y(Alignment::Center);
        for stage in Stage::ALL {
            if !effects.order.contains(&stage) && stage.added() {
                heading = heading.push(
                    button(text(format!("+ {}", stage.name())).size(11))
                        .padding([2, 6])
                        .style(style::ghost)
                        .on_press(Message::Rack(Action::Add(stage))),
                );
            }
        }
        column![
            heading,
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

/// A knob for one voice control. It shows the track's setting; while a clip's curve sets the
/// value at the playhead, a gold bead and number show that instead.
fn control(track: &Track, parameter: Parameter, at_us: Micros) -> Element<'static, Message> {
    let id = track.id;
    let voice = if track.effects.is_some() {
        Tone::default()
    } else {
        Tone::VOICE
    };
    let bipolar = parameter.control().shown[0] < Some(0.0);
    let turn = |level: f32| if bipolar { level * 2.0 - 1.0 } else { level };
    let (which, reset) = match parameter {
        Parameter::Warmth => (Some(Knob::Warmth), voice.warmth),
        Parameter::Clarity => (Some(Knob::Clarity), voice.clarity),
        Parameter::Air => (Some(Knob::Air), voice.air),
        Parameter::Evenness => (Some(Knob::Evenness), voice.evenness),
        _ => (None, 0.0),
    };
    let (level, from_clip) = track.heard_at(parameter, at_us);
    let shown = timeline::display_value(parameter, level);
    let automate = Message::Rack(Action::Automate(parameter));
    column![
        canvas(knob::Knob {
            value: turn(track.baseline(parameter)),
            min: if bipolar { -1.0 } else { 0.0 },
            reset,
            enabled: true,
            turned: Box::new(move |value| {
                Message::Adjust(match which {
                    Some(which) => Adjust::Tone(id, which, value),
                    None => Adjust::DeEss(id, value),
                })
            }),
            released: Message::AdjustDone,
            menu: automate.clone(),
            live: from_clip.then(|| turn(level)),
        })
        .width(50)
        .height(50),
        button(text(parameter.to_string()).size(11))
            .padding(2)
            .style(style::nav(false))
            .on_press(automate),
        if from_clip {
            text(format!("Clip {shown}"))
                .size(12)
                .color(timeline::CURVE)
        } else {
            text(shown).size(12).color(style::MUTED)
        },
    ]
    .spacing(2)
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .into()
}

fn voice_controls(track: &Track, at_us: Micros) -> Element<'static, Message> {
    let knobs = Parameter::TONE
        .into_iter()
        .chain([Parameter::DeEss])
        .map(|parameter| control(track, parameter, at_us));
    column![
        row(knobs).spacing(4),
        row![
            crate::cleaning::opener(track),
            style::label("Right-click a knob for its curve.")
        ]
        .spacing(8)
        .align_y(Alignment::Center)
    ]
    .spacing(4)
    .align_x(Alignment::Center)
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

    #[test]
    fn a_knob_opens_its_curve_and_follows_it_without_editing() {
        use iced::Vector;
        const S: Micros = crate::desk::S;
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1440., 900.));
        let id = desk.studio.session.project().tracks[1].id;
        desk.apply(vec![Message::TrackEditor(Some(id))]);
        let knob = |desk: &mut Desk| desk.at("Air").center() - Vector::new(0.0, 30.0);
        let at = knob(&mut desk);
        desk.right_click(at);
        let notice = desk.studio.notice.take().unwrap();
        assert!(notice.contains("Click a clip on Narration"), "{notice}");
        assert!(desk.studio.drawing.is_none());

        let line = desk.lane_point(1, 2 * S, 45.0);
        desk.click_at(line);
        assert_eq!(
            desk.studio.track_editor,
            Some(id),
            "still open after choosing"
        );
        let at = knob(&mut desk);
        desk.right_click(at);
        assert_eq!(desk.studio.parameter, Parameter::Air);
        assert!(desk.studio.drawing.is_some());
        assert_eq!(desk.studio.track_editor, Some(id), "the rack stays open");
        // The line runs from 1 to 5 s at the track's setting; its middle is pulled to the top.
        let height = timeline::LANE_H + 76.0 - 41.0;
        let baseline = desk.studio.session.project().tracks[1].baseline(Parameter::Air);
        let middle = desk.lane_point(1, 3 * S, 29.0 + height * (1.0 - baseline));
        desk.drag(middle, &[middle - Vector::new(0.0, 80.0)]);
        assert_eq!(desk.studio.track_editor, Some(id));

        let edited = desk.studio.session.revision();
        desk.studio.playhead = 3 * S;
        desk.at("Clip +100");
        desk.studio.playhead = 2 * S;
        let track = &desk.studio.session.project().tracks[1];
        let (level, _) = track.heard_at(Parameter::Air, 2 * S);
        assert!((0.7..0.9).contains(&level), "between its points: {level}");
        let shown = timeline::display_value(Parameter::Air, level);
        desk.at(&format!("Clip {shown}"));
        desk.studio.playhead = 6 * S;
        let shown = timeline::display_value(Parameter::Air, baseline);
        desk.at(&shown);
        assert!(desk.find(&format!("Clip {shown}")).is_err());
        assert_eq!(
            desk.studio.session.revision(),
            edited,
            "watching edits nothing"
        );

        // Bypassing keeps the curve and shows the track's setting; drawing turns it back on.
        desk.studio.playhead = 3 * S;
        let curve = |desk: &Desk| {
            desk.studio.session.project().tracks[1].clips[0]
                .curve(Parameter::Air)
                .to_vec()
        };
        let drawn = curve(&desk);
        desk.click("Bypass curve");
        assert!(desk.find("Clip +100").is_err());
        assert_eq!(curve(&desk), drawn);
        desk.click("Bypassed");
        desk.at("Clip +100");
        desk.click("Reset curve");
        assert_eq!(curve(&desk), []);

        let picked = crate::palette::search("automate pan")[0].act;
        desk.apply(vec![Message::Act(picked)]);
        assert_eq!(desk.studio.parameter, Parameter::Pan);
    }
}

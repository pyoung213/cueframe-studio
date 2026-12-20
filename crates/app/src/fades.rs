//! Exact fades for the selected clip: typed lengths, a shape slider and the keyboard actions
//! that fade to the playhead. Dragging on the timeline uses the same core rules.

use super::{Adjust, Message, Studio, setting, style};
use cueframe_core::fade::{Edge, Fade};
use cueframe_core::{Clip, GainPoint, Micros, Parameter};
use iced::widget::{column, row, slider, text, text_input};
use iced::{Alignment, Element, Length};

/// Seconds as people type them: `1.8`, `1,8` or `1.8 s`.
fn seconds(typed: &str) -> Option<Micros> {
    let typed = typed.trim().trim_end_matches('s').trim().replace(',', ".");
    if typed.is_empty() {
        return Some(0);
    }
    let value: f64 = typed.parse().ok()?;
    (0.0..=14_400.0)
        .contains(&value)
        .then_some((value * 1e6).round() as Micros)
}

impl Studio {
    /// The fade that would end (or start) at the playhead, if it is inside the selected sound.
    pub(super) fn fade_to_playhead(&self, fade_in: bool) -> Option<(Edge, Micros)> {
        let (track, clip) = self.selected.and_then(|at| self.clip(at))?;
        if track.kind.media() != cueframe_core::Media::Audio
            || self.playhead <= clip.start_us
            || self.playhead >= clip.end_us()
        {
            return None;
        }
        Some(if fade_in {
            (Edge::In, self.playhead - clip.start_us)
        } else {
            (Edge::Out, clip.end_us() - self.playhead)
        })
    }

    /// Sets one fade of the selected clip, keeping its shape, or says why it cannot be.
    pub(super) fn set_fade(&mut self, edge: Edge, length_us: Micros) {
        let Some(at) = self.selected else {
            return;
        };
        let Some((_, clip)) = self.clip(at) else {
            return;
        };
        let bend = clip.fade(edge).map_or(0.0, |fade| fade.bend);
        match clip.with_fade(edge, Fade { length_us, bend }) {
            Ok(points) => self.set_curve(at, Parameter::Volume, points),
            Err(error) => self.notice = Some(error.to_string()),
        }
    }

    pub(super) fn set_typed_fade(&mut self, edge: Edge) {
        let Some((_, typed)) = self.fade_typed.take().filter(|(at, _)| *at == edge) else {
            return;
        };
        if let Some(length_us) = seconds(&typed) {
            self.set_fade(edge, length_us);
        } else {
            self.notice = Some("Type the fade in seconds, such as 1.8.".into());
            self.fade_typed = Some((edge, typed));
        }
    }

    pub(super) fn fades_view<'a>(&self, clip: &Clip) -> Element<'a, Message> {
        let length = |name, id, edge| {
            let fade = clip.fade(edge);
            let value = self
                .fade_typed
                .as_ref()
                .filter(|(typed, _)| *typed == edge)
                .map_or_else(
                    || {
                        let length = fade.map_or(0, |fade| fade.length_us);
                        format!("{:.2}", length as f64 / 1e6)
                    },
                    |(_, typed)| typed.clone(),
                );
            let field = row![
                text(name).size(12).color(style::MUTED).width(Length::Fill),
                text_input("0", &value)
                    .id(id)
                    .size(12)
                    .width(64)
                    .on_input(move |typed| Message::FadeTyped(edge, typed))
                    .on_submit(Message::FadeSet(edge)),
                text("s").size(12)
            ]
            .spacing(6)
            .align_y(Alignment::Center);
            let mut rows = column![field].spacing(6);
            if let Some(fade) = fade {
                let shape = if fade.bend == 0.0 {
                    "Straight".to_owned()
                } else {
                    format!("{:+.0}%", fade.bend * 100.0)
                };
                rows = rows.push(setting(
                    "Shape",
                    shape,
                    slider(
                        -GainPoint::MAX_BEND..=GainPoint::MAX_BEND,
                        fade.bend,
                        move |bend| Message::Adjust(Adjust::FadeBend(edge, bend)),
                    )
                    .step(0.02_f32)
                    .default(0.0_f32)
                    .on_release(Message::AdjustDone)
                    .into(),
                ));
            }
            rows
        };
        column![
            length("Fade in", "fade-in", Edge::In),
            length("Fade out", "fade-out", Edge::Out),
        ]
        .spacing(8)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::seconds;

    #[test]
    fn seconds_are_read_the_way_people_type_them() {
        assert_eq!(seconds("1.8"), Some(1_800_000));
        assert_eq!(seconds(" 0,25 s"), Some(250_000));
        assert_eq!(seconds(""), Some(0));
        for refused in ["soon", "-1", "nan", "1e9"] {
            assert_eq!(seconds(refused), None, "{refused}");
        }
    }
}

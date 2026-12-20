//! The tools beside an open automation curve: points or pencil, and the chosen point's exact
//! time and value in the control's own units.

use super::{Message, Studio, icon::Icon, palette::Act, style, timeline};
use cueframe_core::{Clip, GainPoint, Micros, Parameter, Track};
use iced::widget::{button, row, text, text_input};
use iced::{Alignment, Element};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Time,
    Value,
}

#[cfg(target_os = "macos")]
const HINT: &str = "Click the line to add a point. Shift-drag is fine, Option-drag bends.";
#[cfg(not(target_os = "macos"))]
const HINT: &str = "Click the line to add a point. Shift-drag is fine, Alt-drag bends.";

fn unit(parameter: Parameter) -> &'static str {
    match parameter {
        Parameter::Volume => "dB",
        Parameter::Pan => "L / R",
        Parameter::DeEss | Parameter::Evenness => "%",
        Parameter::Warmth | Parameter::Clarity | Parameter::Air => "±100",
    }
}

/// A typed value as the curve's 0–1 level, in the units [`timeline::display_value`] shows.
fn level(parameter: Parameter, typed: &str) -> Option<f32> {
    let typed = typed
        .trim()
        .to_lowercase()
        .replace(',', ".")
        .replace('−', "-");
    let number = |text: &str| text.trim().parse::<f32>().ok().filter(|n| n.is_finite());
    match parameter {
        Parameter::Volume => {
            let decibels = typed.trim_end_matches("db").trim();
            if matches!(decibels, "-∞" | "-inf" | "off") {
                return Some(0.0);
            }
            number(decibels)
                .filter(|db| *db <= 0.0)
                .map(|db| 10.0_f32.powf(db / 20.0))
        }
        Parameter::Pan => {
            let (side, amount) = if matches!(typed.as_str(), "c" | "center" | "centre") {
                (1.0, "0")
            } else if let Some(left) = typed.strip_suffix('l') {
                (-1.0, left)
            } else {
                (1.0, typed.trim_end_matches('r'))
            };
            number(amount)
                .map(|amount| side * amount)
                .filter(|pan| (-100.0..=100.0).contains(pan))
                .map(|pan| (pan / 100.0).midpoint(1.0))
        }
        Parameter::DeEss | Parameter::Evenness => number(typed.trim_end_matches('%'))
            .filter(|percent| (0.0..=100.0).contains(percent))
            .map(|percent| percent / 100.0),
        Parameter::Warmth | Parameter::Clarity | Parameter::Air => number(&typed)
            .filter(|amount| (-100.0..=100.0).contains(amount))
            .map(|amount| (amount / 100.0).midpoint(1.0)),
    }
}

/// `12.5`, `0:12.5` or `1:02.25` on the timeline.
fn moment(typed: &str) -> Option<Micros> {
    let typed = typed.trim().trim_end_matches('s').trim().replace(',', ".");
    let (minutes, seconds) = typed.rsplit_once(':').unwrap_or(("0", &typed));
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: f64 = seconds.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0)
        .then(|| ((f64::from(minutes) * 60.0 + seconds) * 1e6).round() as Micros)
}

impl Studio {
    /// The chosen point on the shown curve, if it is still there.
    fn picked_point(&self, track: &Track, clip: &Clip) -> Option<(Vec<GainPoint>, usize)> {
        let points = clip.visible_curve(self.parameter, track.baseline(self.parameter));
        let index = points
            .iter()
            .position(|point| Some(point.source_us) == self.picked)?;
        Some((points, index))
    }

    /// Moves the chosen point to what was typed, or says why it cannot go there.
    pub(super) fn set_point(&mut self, field: Field) {
        let Some((_, typed)) = self.point_typed.clone().filter(|(at, _)| *at == field) else {
            return;
        };
        let Some(at) = self.selected else {
            return;
        };
        let Some((track, clip)) = self.clip(at) else {
            return;
        };
        let Some((mut points, index)) = self.picked_point(track, clip) else {
            return;
        };
        let refused = match field {
            Field::Value => match level(self.parameter, &typed) {
                Some(level) => {
                    points[index].level = level;
                    None
                }
                None => Some(format!(
                    "{} goes from {} to {}.",
                    self.parameter,
                    timeline::display_value(self.parameter, 0.0),
                    timeline::display_value(self.parameter, 1.0)
                )),
            },
            Field::Time => {
                let (first, last) = (points[index - 1].source_us, points[index + 1].source_us);
                match moment(&typed)
                    .filter(|time| *time >= clip.start_us)
                    .map(|time| clip.source_at(time))
                    .filter(|source| first < *source && *source < last)
                {
                    Some(source) => {
                        points[index].source_us = source;
                        None
                    }
                    None => Some(format!(
                        "Type a time between its neighbours, {} and {}.",
                        style::time(clip.timeline_at(first)),
                        style::time(clip.timeline_at(last))
                    )),
                }
            }
        };
        if refused.is_some() {
            self.notice = refused;
            return;
        }
        self.point_typed = None;
        self.picked = Some(points[index].source_us);
        self.set_curve(at, self.parameter, points);
    }

    pub(super) fn pencil_button<'a>(&self) -> Element<'a, Message> {
        button(
            row![
                Icon::Pencil.view(if self.pencil {
                    style::ACCENT
                } else {
                    style::TEXT
                }),
                text("Pencil").size(12)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 9])
        .style(style::nav(self.pencil))
        .on_press(Message::Act(Act::Pencil))
        .into()
    }

    pub(super) fn point_tools<'a>(&self, track: &Track, clip: &Clip) -> Element<'a, Message> {
        let tools = row![].spacing(10).align_y(Alignment::Center);
        let Some((points, index)) = self.picked_point(track, clip) else {
            return tools.push(style::label(HINT)).into();
        };
        let point = points[index];
        let shown = |field, value: String| {
            self.point_typed
                .as_ref()
                .filter(|(typed, _)| *typed == field)
                .map_or(value, |(_, typed)| typed.clone())
        };
        let field = |id, field, value, locked: bool| {
            let input = text_input("", &shown(field, value))
                .id(id)
                .size(12)
                .width(74);
            if locked {
                input
            } else {
                input
                    .on_input(move |typed| Message::PointTyped(field, typed))
                    .on_submit(Message::PointSet(field))
            }
        };
        // The first and last points hold the clip's edges, so only their value can change.
        let edge = index == 0 || index + 1 == points.len();
        let time = clip.timeline_at(point.source_us) as f64 / 1e6;
        tools
            .push(style::label("At"))
            .push(field("point-time", Field::Time, format!("{time:.3}"), edge))
            .push(style::label("s"))
            .push(field(
                "point-value",
                Field::Value,
                timeline::display_value(self.parameter, point.level)
                    .trim_end_matches(" dB")
                    .to_owned(),
                false,
            ))
            .push(style::label(unit(self.parameter)))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_back_in_the_units_they_are_shown_in() {
        for parameter in [
            Parameter::Volume,
            Parameter::Pan,
            Parameter::DeEss,
            Parameter::Warmth,
        ] {
            for want in [0.0, 0.25, 0.5, 1.0] {
                let shown = timeline::display_value(parameter, want);
                let read = level(parameter, &shown).unwrap_or_else(|| panic!("{shown}"));
                assert!((read - want).abs() < 0.006, "{parameter} {shown}: {read}");
            }
        }
        assert_eq!(level(Parameter::Pan, "-50"), Some(0.25));
        for (parameter, refused) in [
            (Parameter::Volume, "3"),
            (Parameter::Pan, "120 l"),
            (Parameter::DeEss, "-1"),
            (Parameter::Air, "loud"),
            (Parameter::Air, "nan"),
        ] {
            assert_eq!(level(parameter, refused), None, "{refused}");
        }
        assert_eq!(moment("1:02.25"), Some(62_250_000));
        assert_eq!(moment("14,5"), Some(14_500_000));
        assert_eq!(moment("-3"), None);
    }
}

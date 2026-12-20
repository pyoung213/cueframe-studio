//! Crossfades from the clip panel and the keyboard. The timeline's handles make the same edits.

use super::{Adjust, ClipRef, Message, Studio, setting, style};
use cueframe_core::fade::Edge;
use cueframe_core::join::{Crossfade, MIN_US, Shape, Splice};
use cueframe_core::{Clip, Command, GainPoint, Micros};
use iced::widget::{button, column, row, slider, text};
use iced::{Element, Length};

/// Long enough to hide a cut, short enough for the sound most clips have to spare.
const USUAL_US: Micros = 400_000;

/// A button that gives an edge a crossfade, or changes or removes the one there.
#[derive(Clone, Copy, Debug)]
pub enum Change {
    Add,
    Shape(Shape),
    Remove,
}

impl Studio {
    /// The clip that comes in at this edge of the selected one, and the crossfade there now.
    /// Nothing when no sound clip touches it.
    pub(super) fn join_at(&self, edge: Edge) -> Option<(ClipRef, Option<Splice>)> {
        let at = self.selected?;
        let project = self.shown();
        let track = project.track(at.track).ok()?;
        let index = track.clips.iter().position(|clip| clip.id == at.clip)?;
        let index = if edge == Edge::In { index } else { index + 1 };
        let clip = track.clips.get(index)?.id;
        project.longest_crossfade(at.track, clip)?;
        let splices = project.splices(track);
        let splice = splices.into_iter().find(|splice| splice.right == clip);
        Some((
            ClipRef {
                track: at.track,
                clip,
            },
            splice,
        ))
    }

    pub(super) fn set_crossfade(&mut self, at: ClipRef, crossfade: Option<Crossfade>) {
        self.command(Command::Crossfade {
            track: at.track,
            clip: at.clip,
            crossfade,
        });
    }

    /// The crossfade at an edge of the selected clip, at the length it plays.
    pub(super) fn crossfade(&self, edge: Edge) -> Option<(ClipRef, Crossfade)> {
        let (at, splice) = self.join_at(edge)?;
        let splice = splice?;
        let duration_us = splice.half_us * 2;
        Some((
            at,
            Crossfade {
                duration_us,
                ..splice.fade
            },
        ))
    }

    pub(super) fn change_crossfade(&mut self, edge: Edge, change: Change) {
        self.fade_typed = None;
        let Some((at, _)) = self.join_at(edge) else {
            return;
        };
        let now = self.crossfade(edge).map(|(_, fade)| fade);
        let crossfade = match change {
            Change::Remove => None,
            Change::Shape(shape) => now.map(|fade| Crossfade { shape, ..fade }),
            Change::Add => {
                let longest = self.shown().longest_crossfade(at.track, at.clip);
                Some(Crossfade {
                    duration_us: longest.unwrap_or(0).clamp(MIN_US, USUAL_US),
                    shape: Shape::default(),
                    bend: 0.0,
                })
            }
        };
        self.set_crossfade(at, crossfade);
    }

    /// The edge of the selected clip nearest the playhead that touches another sound clip.
    pub(super) fn crossfade_edge(&self) -> Option<Edge> {
        let (_, clip) = self.selected.and_then(|at| self.clip(at))?;
        let far = |edge: &Edge| match edge {
            Edge::In => clip.start_us.abs_diff(self.playhead),
            Edge::Out => clip.end_us().abs_diff(self.playhead),
        };
        [Edge::In, Edge::Out]
            .into_iter()
            .filter(|edge| self.join_at(*edge).is_some())
            .min_by_key(far)
    }

    /// Each edge of a sound clip: its crossfade, or its fade with the offer of a crossfade where
    /// another clip touches it.
    pub(super) fn edges_view<'a>(&self, clip: &Clip) -> Element<'a, Message> {
        let mut rows = column![].spacing(8);
        for edge in [Edge::In, Edge::Out] {
            let Some((_, fade)) = self.crossfade(edge) else {
                rows = rows.push(self.fade_view(clip, edge));
                if self.join_at(edge).is_some() {
                    let name = if edge == Edge::In {
                        "Crossfade from previous clip"
                    } else {
                        "Crossfade to next clip"
                    };
                    rows = rows.push(
                        button(text(name).size(12))
                            .style(style::ghost)
                            .on_press(Message::Crossfade(edge, Change::Add)),
                    );
                }
                continue;
            };
            let name = if edge == Edge::In {
                "Crossfade in"
            } else {
                "Crossfade out"
            };
            let bend = if fade.bend == 0.0 {
                "Even".to_owned()
            } else {
                format!("{:+.0}%", fade.bend * 100.0)
            };
            let shape = |name, shape| {
                button(text(name).size(12))
                    .style(style::nav(fade.shape == shape))
                    .on_press(Message::Crossfade(edge, Change::Shape(shape)))
            };
            rows = rows
                .push(self.length_field(name, edge, fade.duration_us))
                .push(
                    row![
                        shape("Equal power", Shape::EqualPower),
                        shape("Linear", Shape::Linear),
                        iced::widget::Space::new().width(Length::Fill),
                        button(text("Remove").size(12))
                            .style(style::ghost)
                            .on_press(Message::Crossfade(edge, Change::Remove)),
                    ]
                    .spacing(4),
                )
                .push(setting(
                    "Bend",
                    bend,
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
        rows.into()
    }
}

//! Fade handles on audio clips: a round grip at each upper corner sets the fade's length, a
//! diamond halfway down the fade bends it. They work without opening automation.

use super::{CURVE, ClipRef, EDGE_PX, Gesture, RULER_H, State, Timeline};
use crate::style;
use cueframe_core::fade::{Edge, Fade};
use cueframe_core::{Clip, GainPoint, Media, Micros};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path, Stroke, Text};
use iced::{Color, Point, Size};

/// Handles sit this far inside the clip at least, clear of the trim edges.
const INSET: f32 = EDGE_PX + 8.0;
const GRIP: f32 = 4.5;
/// How close a press must be to a handle.
const REACH: f32 = 7.0;
/// Below this width the handles would overlap trimming or each other, so they are left out;
/// the clip panel and Fade in/out to playhead still work.
const MIN_WIDTH: f32 = 4.0 * INSET;
/// The narrowest fade whose shape can be dragged.
const MIN_BEND_PX: f32 = 24.0;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Length(Edge),
    Bend(Edge),
}

pub struct FadeDrag {
    pub target: ClipRef,
    part: Part,
    from: Point,
    original: Fade,
    now: Fade,
    moved: bool,
    points: Vec<GainPoint>,
}

impl FadeDrag {
    pub fn finish(self) -> Gesture {
        if self.moved && self.now != self.original {
            Gesture::Fade(self.target, self.points)
        } else {
            Gesture::Select(self.target, None)
        }
    }
}

const NONE: Fade = Fade {
    length_us: 0,
    bend: 0.0,
};

impl Timeline<'_> {
    fn fade_top(&self, lane: usize) -> f32 {
        self.gain_top(lane)
    }

    fn has_handles(&self, clip: &Clip) -> bool {
        self.drawing != Some(clip.id) && self.scale.span(clip.duration_us) >= MIN_WIDTH
    }

    fn fade_grip(&self, clip: &Clip, lane: usize, edge: Edge, length_us: Micros) -> Point {
        let (left, right) = (self.x(clip.start_us), self.x(clip.end_us()));
        let x = match edge {
            Edge::In => left + self.scale.span(length_us),
            Edge::Out => right - self.scale.span(length_us),
        };
        Point::new(x.clamp(left + INSET, right - INSET), self.fade_top(lane))
    }

    /// The fade's middle on its curve, where it can be bent.
    fn fade_middle(&self, clip: &Clip, lane: usize, edge: Edge, fade: Fade) -> Option<Point> {
        let width = self.scale.span(fade.length_us);
        if width < MIN_BEND_PX {
            return None;
        }
        let x = match edge {
            Edge::In => self.x(clip.start_us) + width / 2.0,
            Edge::Out => self.x(clip.end_us()) - width / 2.0,
        };
        let end = |level| GainPoint {
            source_us: 0,
            level,
            bend: fade.bend,
        };
        let level = match edge {
            Edge::In => end(0.0).interpolate(end(1.0), 0.5),
            Edge::Out => end(1.0).interpolate(end(0.0), 0.5),
        };
        Some(Point::new(
            x,
            self.gain_top(lane) + (1.0 - level) * self.gain_height(lane),
        ))
    }

    /// The fade control under a point, if the clip there has room for them.
    fn fade_hit(&self, state: &State, at: Point) -> Option<(&Clip, usize, ClipRef, Part, Fade)> {
        if at.y < RULER_H {
            return None;
        }
        let (lane, target, _) = self.hit(at)?;
        let track = &self.project.tracks[lane];
        let clip = track.clips.iter().find(|clip| clip.id == target.clip)?;
        if track.kind.media() != Media::Audio || !self.has_handles(clip) {
            return None;
        }
        // A crossfaded edge has the crossfade's handles instead.
        let mut edges = vec![Edge::In, Edge::Out];
        edges.retain(|edge| !self.joined(lane, clip.id, *edge));
        let edges: Vec<_> = edges.iter().map(|edge| (*edge, clip.fade(*edge))).collect();
        let grip = edges
            .iter()
            .map(|(edge, fade)| {
                let length = fade.map_or(0, |fade| fade.length_us);
                let distance = self.fade_grip(clip, lane, *edge, length).distance(at);
                (distance, Part::Length(*edge), fade.unwrap_or(NONE))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|(distance, ..)| *distance <= REACH);
        if let Some((_, part, fade)) = grip {
            return Some((clip, lane, target, part, fade));
        }
        edges.into_iter().find_map(|(edge, fade)| {
            let fade = fade?;
            let middle = self.fade_middle(clip, lane, edge, fade)?;
            let inside = match edge {
                Edge::In => at.x - self.x(clip.start_us) < self.scale.span(fade.length_us),
                Edge::Out => self.x(clip.end_us()) - at.x < self.scale.span(fade.length_us),
            };
            let anywhere = state.modifiers.alt() && inside && at.y >= self.gain_top(lane) - 5.0;
            (middle.distance(at) <= REACH || anywhere).then_some((
                clip,
                lane,
                target,
                Part::Bend(edge),
                fade,
            ))
        })
    }

    pub(super) fn press_fade(
        &self,
        state: &mut State,
        at: Point,
        button: mouse::Button,
    ) -> Option<canvas::Action<Gesture>> {
        let (clip, _, target, part, fade) = self.fade_hit(state, at)?;
        if button == mouse::Button::Right {
            let (Part::Length(edge) | Part::Bend(edge)) = part;
            if fade.bend == 0.0 {
                return None;
            }
            let straight = Fade { bend: 0.0, ..fade };
            let points = clip.with_fade(edge, straight).ok()?;
            return Some(canvas::Action::publish(Gesture::Fade(target, points)).and_capture());
        }
        state.fade = Some(FadeDrag {
            target,
            part,
            from: at,
            original: fade,
            now: fade,
            moved: false,
            points: Vec::new(),
        });
        Some(canvas::Action::request_redraw().and_capture())
    }

    pub(super) fn move_fade(&self, drag: &mut FadeDrag, at: Point, sticks: bool) {
        let Some((lane, clip)) = self
            .project
            .tracks
            .iter()
            .enumerate()
            .find_map(|(lane, t)| {
                let clip = t.clips.iter().find(|c| c.id == drag.target.clip)?;
                Some((lane, clip))
            })
        else {
            return;
        };
        let far = at.distance(drag.from) >= super::DRAG_PX;
        if !drag.moved && !far {
            return;
        }
        let edge = match drag.part {
            Part::Length(edge) => {
                let travel = match edge {
                    Edge::In => at.x - drag.from.x,
                    Edge::Out => drag.from.x - at.x,
                };
                let mut length = (self.scale.span(drag.original.length_us) + travel).max(0.0);
                if length < 2.0 {
                    length = 0.0;
                }
                let mut length_us = self.scale.length(length);
                let knee = match edge {
                    Edge::In => clip.start_us + length_us,
                    Edge::Out => clip.end_us().saturating_sub(length_us),
                };
                if sticks && length_us > 0 && self.near(knee, &[self.playhead]).is_some() {
                    length_us = match edge {
                        Edge::In => self.playhead.saturating_sub(clip.start_us),
                        Edge::Out => clip.end_us().saturating_sub(self.playhead),
                    };
                }
                drag.now.length_us = length_us.min(clip.longest_fade(edge));
                edge
            }
            Part::Bend(edge) => {
                let rising = if edge == Edge::In { 1.0 } else { -1.0 };
                let bend = drag.original.bend
                    + 2.0 * (drag.from.y - at.y) * rising / self.gain_height(lane);
                drag.now.bend = if bend.abs() < 0.035 {
                    0.0
                } else {
                    bend.clamp(-GainPoint::MAX_BEND, GainPoint::MAX_BEND)
                };
                edge
            }
        };
        if let Ok(points) = clip.with_fade(edge, drag.now) {
            drag.moved = true;
            drag.points = points;
        } else {
            drag.now = drag.original;
        }
    }

    pub(super) fn fade_cursor(&self, state: &State, at: Point) -> Option<mouse::Interaction> {
        let part = match &state.fade {
            Some(drag) => drag.part,
            None => self.fade_hit(state, at)?.3,
        };
        Some(match part {
            Part::Length(_) => mouse::Interaction::ResizingHorizontally,
            Part::Bend(_) => mouse::Interaction::ResizingVertically,
        })
    }

    /// The fades' shape on every clip that has one, and the handles on the clip being worked on.
    pub(super) fn draw_fades(&self, frame: &mut Frame, clip: &Clip, lane: usize, state: &State) {
        if self.drawing == Some(clip.id) {
            return;
        }
        let drag = state.fade.as_ref().filter(|d| d.target.clip == clip.id);
        let dragged = drag.filter(|drag| drag.moved).map(|drag| {
            let mut shown = clip.clone();
            shown.automation.clone_from(&drag.points);
            (shown.fade_in_us, shown.fade_out_us) = (0, 0);
            shown
        });
        let clip = dragged.as_ref().unwrap_or(clip);
        if clip.has_volume_shape() {
            let points = clip.visible_curve(cueframe_core::Parameter::Volume, 1.0);
            self.shade_fades(frame, clip, lane, &points);
            self.stroke_curve(frame, clip, lane, &points, drag.is_some());
        }
        let selected = self.selected.is_some_and(|at| at.clip == clip.id);
        if !self.has_handles(clip)
            || !(selected || drag.is_some() || state.hovered == Some(clip.id))
        {
            return;
        }
        for edge in [Edge::In, Edge::Out] {
            if self.joined(lane, clip.id, edge) {
                continue;
            }
            let fade = clip.fade(edge);
            if let Some(middle) = fade.and_then(|fade| self.fade_middle(clip, lane, edge, fade)) {
                Self::draw_diamond(frame, middle);
            }
            let length = fade.map_or(0, |fade| fade.length_us);
            let grip = self.fade_grip(clip, lane, edge, length);
            frame.fill(&Path::circle(grip, GRIP + 1.5), style::PANEL);
            frame.fill(&Path::circle(grip, GRIP), CURVE);
        }
        if let Some(drag) = drag.filter(|drag| drag.moved) {
            let (edge, label) = match drag.part {
                Part::Length(edge) if drag.now.length_us == 0 => (edge, "No fade".into()),
                Part::Length(edge) => (
                    edge,
                    format!("{:.2} s fade", drag.now.length_us as f64 / 1e6),
                ),
                Part::Bend(edge) => (edge, format!("{:+.0}% bend", drag.now.bend * 100.0)),
            };
            let near = self.fade_grip(clip, lane, edge, drag.now.length_us);
            Self::draw_bubble(frame, near, label);
        }
    }

    /// Darkens what a fade takes away, so its shape reads at a glance.
    fn shade_fades(&self, frame: &mut Frame, clip: &Clip, lane: usize, points: &[GainPoint]) {
        let top = self.gain_top(lane);
        let shade = Path::new(|path| {
            path.move_to(Point::new(self.x(clip.start_us), top));
            for pair in points.windows(2) {
                let (from, to) = (
                    self.point_position(clip, lane, pair[0]),
                    self.point_position(clip, lane, pair[1]),
                );
                path.line_to(from);
                if pair[0].bend != 0.0 {
                    for step in 1..16 {
                        let fraction = step as f32 / 16.0;
                        let level = pair[0].interpolate(pair[1], fraction);
                        path.line_to(Point::new(
                            from.x + fraction * (to.x - from.x),
                            top + (1.0 - level) * self.gain_height(lane),
                        ));
                    }
                }
                path.line_to(to);
            }
            path.line_to(Point::new(self.x(clip.end_us()), top));
            path.close();
        });
        frame.fill(
            &shade,
            Color {
                a: 0.45,
                ..style::BACKGROUND
            },
        );
    }

    pub(super) fn draw_diamond(frame: &mut Frame, center: Point) {
        let diamond = Path::new(|path| {
            path.move_to(Point::new(center.x, center.y - 4.5));
            path.line_to(Point::new(center.x + 4.5, center.y));
            path.line_to(Point::new(center.x, center.y + 4.5));
            path.line_to(Point::new(center.x - 4.5, center.y));
            path.close();
        });
        frame.fill(&diamond, style::BACKGROUND);
        frame.stroke(
            &diamond,
            Stroke::default().with_color(CURVE).with_width(1.5),
        );
    }

    pub(super) fn draw_bubble(frame: &mut Frame, near: Point, label: String) {
        let width = label.chars().count() as f32 * 6.5 + 14.0;
        let corner = Point::new((near.x - width / 2.0).max(0.0), near.y - 26.0);
        frame.fill(
            &Path::rounded_rectangle(corner, Size::new(width, 20.0), 4.0.into()),
            style::BACKGROUND,
        );
        frame.fill_text(Text {
            content: label,
            position: Point::new(corner.x + 7.0, corner.y + 3.0),
            color: CURVE,
            size: 11.0.into(),
            ..Text::default()
        });
    }
}

//! Crossfades between sound clips that touch: both curves over the cut, a grip at each end that
//! sets the length and a diamond where they cross that bends them.

use super::{CURVE, ClipRef, Drag, Gesture, Grab, State, Timeline};
use crate::style;
use cueframe_core::fade::Edge;
use cueframe_core::join::{Crossfade, MIN_US, Overlap, Splice};
use cueframe_core::{ClipAt, GainPoint, Media, Micros};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Path, Stroke};
use iced::{Color, Point, Size};
use uuid::Uuid;

/// Grips stay this far from the cut at least, clear of the trim edges.
const INSET: f32 = 14.0;
const REACH: f32 = 7.0;
const MIN_BEND_PX: f32 = 24.0;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    /// The end before the cut or after it: pulled away from the cut, the crossfade grows.
    Length(Edge),
    Bend,
}

pub struct JoinDrag {
    /// The incoming clip, which holds the crossfade.
    target: ClipRef,
    part: Part,
    from: Point,
    original: Crossfade,
    now: Crossfade,
    longest: Micros,
    moved: bool,
}

impl JoinDrag {
    pub fn finish(self) -> Gesture {
        if self.moved && self.now != self.original {
            Gesture::Crossfade(self.target, Some(self.now))
        } else {
            Gesture::Select(self.target, None)
        }
    }
}

impl Timeline<'_> {
    /// Whether a clip's edge is inside a crossfade, which replaces its own fade there.
    pub(super) fn joined(&self, lane: usize, clip: Uuid, edge: Edge) -> bool {
        let splices = self.project.splices(&self.project.tracks[lane]);
        splices.iter().any(|splice| match edge {
            Edge::In => splice.right == clip,
            Edge::Out => splice.left == clip,
        })
    }

    fn join_grip(&self, splice: &Splice, lane: usize, edge: Edge) -> Point {
        let reach = self.scale.span(splice.half_us).max(INSET);
        let side = if edge == Edge::In { 1.0 } else { -1.0 };
        Point::new(self.x(splice.at_us) + side * reach, self.gain_top(lane))
    }

    fn join_y(&self, lane: usize, level: f32) -> f32 {
        self.gain_top(lane) + (1.0 - level) * self.gain_height(lane)
    }

    fn join_middle(&self, splice: &Splice, lane: usize) -> Option<Point> {
        let level = splice.fade.weights(0.5).1;
        (self.scale.span(splice.half_us) * 2.0 >= MIN_BEND_PX)
            .then(|| Point::new(self.x(splice.at_us), self.join_y(lane, level)))
    }

    fn join_hit(&self, at: Point) -> Option<(Splice, ClipRef, Part)> {
        let lane = self.lane_at(at.y)?;
        let track = &self.project.tracks[lane];
        self.project.splices(track).into_iter().find_map(|splice| {
            if self.drawing == Some(splice.left) || self.drawing == Some(splice.right) {
                return None;
            }
            let middle = self.join_middle(&splice, lane);
            let part = if middle.is_some_and(|middle| middle.distance(at) <= REACH) {
                Part::Bend
            } else {
                let edges = [Edge::Out, Edge::In].into_iter();
                let on = |edge: &Edge| self.join_grip(&splice, lane, *edge).distance(at) <= REACH;
                Part::Length(edges.into_iter().find(on)?)
            };
            let target = ClipRef {
                track: track.id,
                clip: splice.right,
            };
            Some((splice, target, part))
        })
    }

    pub(super) fn press_join(
        &self,
        state: &mut State,
        at: Point,
        button: mouse::Button,
    ) -> Option<canvas::Action<Gesture>> {
        let (splice, target, part) = self.join_hit(at)?;
        if button == mouse::Button::Right {
            return Some(canvas::Action::publish(Gesture::Crossfade(target, None)).and_capture());
        }
        // What plays is what is dragged, also where less fits than was asked for.
        let original = Crossfade {
            duration_us: splice.half_us * 2,
            ..splice.fade
        };
        state.join = Some(JoinDrag {
            target,
            part,
            from: at,
            original,
            now: original,
            longest: self
                .project
                .longest_crossfade(target.track, target.clip)
                .unwrap_or(0),
            moved: false,
        });
        Some(canvas::Action::request_redraw().and_capture())
    }

    pub(super) fn move_join(&self, drag: &mut JoinDrag, at: Point) {
        if !drag.moved && at.distance(drag.from) < super::DRAG_PX {
            return;
        }
        drag.moved = true;
        match drag.part {
            Part::Length(edge) => {
                let travel = match edge {
                    Edge::In => at.x - drag.from.x,
                    Edge::Out => drag.from.x - at.x,
                };
                let span = self.scale.span(drag.original.duration_us) + travel * 2.0;
                let length = self.scale.length(span.max(0.0));
                drag.now.duration_us = length.clamp(MIN_US, drag.longest.max(MIN_US));
            }
            Part::Bend => {
                let lane = self.lane_at(drag.from.y).unwrap_or(0);
                let bend = drag.original.bend + 2.0 * (drag.from.y - at.y) / self.gain_height(lane);
                drag.now.bend = if bend.abs() < 0.035 {
                    0.0
                } else {
                    bend.clamp(-GainPoint::MAX_BEND, GainPoint::MAX_BEND)
                };
            }
        }
    }

    pub(super) fn join_cursor(&self, state: &State, at: Point) -> Option<mouse::Interaction> {
        let part = match &state.join {
            Some(drag) => drag.part,
            None => self.join_hit(at)?.2,
        };
        Some(match part {
            Part::Length(_) => mouse::Interaction::ResizingHorizontally,
            Part::Bend => mouse::Interaction::ResizingVertically,
        })
    }

    /// The crossfade that letting go of a dragged clip here would make.
    pub(super) fn overlap(&self, state: &State, drag: &Drag) -> Option<Overlap> {
        let alone = !state.modifiers.alt() && !self.grouped(drag.clip.clip);
        if !drag.moved || !alone || !matches!(drag.grab, Grab::Move { .. }) {
            return None;
        }
        let at = ClipAt {
            track: drag.clip.track,
            clip: drag.clip.clip,
        };
        let to = self.project.tracks[drag.lane].id;
        self.project.overlap(at, to, drag.start)
    }

    /// Marks the overlap a dragged clip would cross over.
    pub(super) fn draw_overlap(&self, frame: &mut Frame, lane: usize, over: Overlap) {
        let left = self.x(over.at_us - over.half_us);
        let width = self.scale.span(over.half_us * 2);
        frame.fill_rectangle(
            Point::new(left, self.lane_top(lane) + 6.0),
            Size::new(width, self.lane_height(lane) - 12.0),
            Color { a: 0.3, ..CURVE },
        );
    }

    /// Every crossfade on a lane, with handles on those beside the clip being worked on.
    pub(super) fn draw_joins(&self, frame: &mut Frame, lane: usize, state: &State) {
        let track = &self.project.tracks[lane];
        if track.kind.media() != Media::Audio {
            return;
        }
        let held = state
            .drag
            .filter(|drag| drag.moved)
            .map(|drag| drag.clip.clip);
        for mut splice in self.project.splices(track) {
            let either = |id: Option<Uuid>| id == Some(splice.left) || id == Some(splice.right);
            if either(self.drawing) || either(held) {
                continue;
            }
            let drag = state
                .join
                .as_ref()
                .filter(|drag| drag.moved && drag.target.clip == splice.right);
            let near = drag.is_some()
                || either(state.hovered)
                || self.chosen(splice.left)
                || self.chosen(splice.right);
            if let Some(drag) = drag {
                splice.fade = drag.now;
                splice.half_us = drag.now.duration_us / 2;
            }
            self.draw_join(frame, &splice, lane);
            if !near {
                continue;
            }
            if let Some(middle) = self.join_middle(&splice, lane) {
                Self::draw_diamond(frame, middle);
            }
            for edge in [Edge::In, Edge::Out] {
                let grip = self.join_grip(&splice, lane, edge);
                frame.fill(&Path::circle(grip, 6.0), style::PANEL);
                frame.fill(&Path::circle(grip, 4.5), CURVE);
            }
            if let Some(drag) = drag {
                let label = match drag.part {
                    Part::Length(_) => {
                        let most = if drag.now.duration_us == drag.longest {
                            " (all there is)"
                        } else {
                            ""
                        };
                        let length = drag.now.duration_us as f64 / 1e6;
                        format!("{length:.2} s crossfade{most}")
                    }
                    Part::Bend => format!("{:+.0}% bend", drag.now.bend * 100.0),
                };
                let above = Point::new(self.x(splice.at_us), self.gain_top(lane));
                Self::draw_bubble(frame, above, label);
            }
        }
    }

    fn draw_join(&self, frame: &mut Frame, splice: &Splice, lane: usize) {
        let left = self.x(splice.at_us - splice.half_us);
        let width = self.scale.span(splice.half_us * 2);
        frame.fill_rectangle(
            Point::new(left, self.gain_top(lane)),
            Size::new(width, self.gain_height(lane)),
            Color {
                a: 0.45,
                ..style::BACKGROUND
            },
        );
        let steps = width.ceil().clamp(2.0, 64.0) as usize;
        for incoming in [false, true] {
            let curve = Path::new(|path| {
                for step in 0..=steps {
                    let part = step as f32 / steps as f32;
                    let (out, into) = splice.fade.weights(part);
                    let y = self.join_y(lane, if incoming { into } else { out });
                    let to = Point::new(left + part * width, y);
                    if step == 0 {
                        path.move_to(to);
                    } else {
                        path.line_to(to);
                    }
                }
            });
            frame.stroke(&curve, Stroke::default().with_color(CURVE).with_width(1.5));
        }
    }
}

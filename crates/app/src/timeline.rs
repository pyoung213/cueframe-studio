//! The timeline: a ruler to scrub, one lane per track, clips you can select, move, trim at
//! either edge and snap to other edges and the playhead.

mod fade;
mod group;
mod join;
pub mod scale;

use crate::mixer::Audio;
use crate::style;
use cueframe_core::{
    AssetKind, Clip, GainPoint, MIN_CLIP_US, Micros, Parameter, Project, TrackKind,
};
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke, Text};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, color};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub use scale::Scale;

pub fn speaker_color(project: &Project, id: Option<Uuid>) -> Option<Color> {
    let id = id?;
    let index = project.cast.iter().position(|role| role.id == id)?;
    let palette = [
        style::ACCENT,
        color!(0xf2_c3_4e),
        color!(0xb8_a0_ff),
        color!(0x75_ce_ff),
        color!(0xff_91_88),
        color!(0xaf_de_71),
    ];
    Some(palette[index % palette.len()])
}

pub const RULER_H: f32 = 28.0;
pub const LANE_H: f32 = 64.0;
const EXTRA_HEIGHT: f32 = 76.0;
pub const CURVE: Color = color!(0xff_b5_68);

pub fn lane_color(kind: TrackKind) -> Color {
    match kind {
        TrackKind::Video => color!(0x91_ae_ff),
        TrackKind::Narration => color!(0x61_df_c3),
        TrackKind::Music => color!(0xbc_9c_f6),
        TrackKind::Recording => color!(0xf2_9d_91),
    }
}

pub fn display_value(parameter: Parameter, level: f32) -> String {
    let value = level * 200.0 - 100.0;
    match parameter {
        Parameter::Volume if level <= 0.0 => "−∞ dB".into(),
        Parameter::Volume => format!("{:.1} dB", 20.0 * level.log10()),
        Parameter::Pan if value.abs() < 0.5 => "Center".into(),
        Parameter::Pan => format!("{:.0} {}", value.abs(), if value < 0.0 { "L" } else { "R" }),
        Parameter::DeEss | Parameter::Evenness => format!("{:.0}%", level * 100.0),
        _ => format!("{value:+.0}"),
    }
}
const EDGE_PX: f32 = 7.0;
const SNAP_PX: f32 = 8.0;
/// Grid lines hold less firmly than clip edges and the playhead, so there is room between them.
const GRID_SNAP_PX: f32 = 4.0;
const DRAG_PX: f32 = 3.0;
/// The band along the bottom of a picture clip that shows its camera moves.
const CAMERA_H: f32 = 10.0;
/// The shortest camera move a drag can leave.
const MIN_CAMERA_US: Micros = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipRef {
    pub track: Uuid,
    pub clip: Uuid,
}

#[derive(Clone, Debug)]
pub enum Gesture {
    PlaceAsset(Uuid, Uuid, Micros),
    Select(ClipRef, Option<Micros>),
    /// The shown control's new curve, and the point that was edited, by source time.
    Gain(ClipRef, Vec<GainPoint>, Option<Micros>),
    /// A click on an automation point, to edit it by number.
    Pick(Micros),
    /// A right click on a clip, at this point of the window.
    Menu(ClipRef, Point),
    /// A fade dragged by its handles: the clip's whole new volume curve.
    Fade(ClipRef, Vec<GainPoint>),
    /// A crossfade into this clip set or, with nothing, removed.
    Crossfade(ClipRef, Option<cueframe_core::join::Crossfade>),
    /// A sound clip dropped partly over a neighbour, to cross over the overlap.
    MoveOver {
        clip: ClipRef,
        to: Uuid,
        start: Micros,
    },
    /// Escape dropped the drag under way; nothing changes.
    Dropped,
    /// Shift-click: adds the clip to the selection or takes it out.
    Toggle(ClipRef),
    /// The clips a rectangle touched, added to the selection or replacing it.
    Choose(Vec<ClipRef>, bool),
    /// Several clips moved, or copied, by one amount of time.
    Shift {
        clips: Vec<cueframe_core::ClipMove>,
        by_us: i64,
        copy: bool,
    },
    /// A click on an empty lane: nothing selected, playhead moved there.
    Background(Micros),
    Seek(Micros),
    /// Zoom by this factor around this pixel.
    Zoom(f32, f32),
    /// Scroll to this many pixels into the edit.
    Scroll(f64),
    /// Frame the whole project.
    Fit,
    Move {
        clip: ClipRef,
        to: Uuid,
        start: Micros,
    },
    Trim {
        clip: ClipRef,
        start: Micros,
        end: Micros,
    },
    /// A camera move's ends dragged to new timeline times.
    Camera {
        clip: ClipRef,
        index: usize,
        start: Micros,
        end: Micros,
    },
}

pub struct Timeline<'a> {
    pub dragging_asset: Option<Uuid>,
    /// Media whose files are gone.
    pub missing: &'a std::collections::HashSet<Uuid>,
    pub dialogue: &'a crate::dialogue::Queue,
    pub project: &'a Project,
    pub audio: &'a Audio,
    pub cached_peaks: &'a std::collections::HashMap<Uuid, std::sync::Arc<[f32]>>,
    pub thumbs: &'a crate::thumbs::Thumbs,
    pub videos: &'a std::collections::HashMap<Uuid, std::sync::Arc<crate::video::VideoInfo>>,
    pub scale: Scale,
    pub heights: &'a crate::lanes::Heights,
    /// Dragged clips and edges stick to nearby edges, the playhead and the grid.
    pub snapping: bool,
    pub playhead: Micros,
    pub selected: Option<ClipRef>,
    /// The clips chosen together, when there are two or more.
    pub group: &'a [ClipRef],
    pub drawing: Option<Uuid>,
    pub parameter: Parameter,
    /// Draw freehand instead of moving points one at a time.
    pub pencil: bool,
    /// The automation point being edited by number, by source time.
    pub picked: Option<Micros>,
    /// The marked range's in and out points, drawn on the ruler and across the lanes.
    pub marks: (Option<Micros>, Option<Micros>),
    /// The stretch that repeats.
    pub looped: Option<(Micros, Micros)>,
}

#[derive(Clone, Copy)]
enum Grab {
    Move {
        offset: Micros,
    },
    Start,
    End,
    /// One end of a camera move: where it starts zooming in, or where it is back to full frame.
    Camera {
        index: usize,
        end: bool,
    },
}

#[derive(Clone, Copy)]
struct Drag {
    clip: ClipRef,
    grab: Grab,
    press_x: f32,
    moved: bool,
    start: Micros,
    end: Micros,
    lane: usize,
    /// The time it stuck to, drawn as a guide.
    guide: Option<Micros>,
}

#[derive(Default)]
pub struct State {
    modifiers: iced::keyboard::Modifiers,
    /// The pointer in the window, where a menu opens.
    window: Point,
    clicked: Option<(Point, Instant)>,
    /// The audio clip under the pointer, which shows its fade handles.
    hovered: Option<Uuid>,
    fade: Option<fade::FadeDrag>,
    join: Option<join::JoinDrag>,
    gain: Option<GainDrag>,
    drag: Option<Drag>,
    marquee: Option<group::Marquee>,
    scrubbing: bool,
}

impl State {
    /// A press here would be the second of a double-click.
    fn again(&self, at: Point) -> bool {
        self.clicked
            .is_some_and(|(place, when)| place.distance(at) < 6.0 && when.elapsed() <= TWICE)
    }
}

struct GainDrag {
    target: ClipRef,
    points: Vec<GainPoint>,
    bending: Option<(f32, f32)>,
    fading: bool,
    freehand: bool,
    parameter: Parameter,
    original_level: f32,
    index: usize,
    lane: usize,
    /// The curve before the drag, to tell a click from an edit.
    before: Vec<GainPoint>,
    /// Where the point is held, and the pointer it follows: slower with Shift.
    held: Point,
    pointer: Point,
}

/// How much of the pointer's travel counts while Shift is held.
const FINE: f32 = 0.1;
/// Two presses this close together are a double-click. Tests press as fast as a busy machine
/// allows, which can be slower than a hand.
pub const TWICE: Duration = Duration::from_millis(if cfg!(test) { 10_000 } else { 300 });
/// How near the line a click must be to add a point on it.
const ON_LINE_PX: f32 = 8.0;

impl Timeline<'_> {
    pub fn expanded(&self) -> Option<usize> {
        let at = self.selected.filter(|s| Some(s.clip) == self.drawing)?;
        self.project
            .tracks
            .iter()
            .position(|track| track.id == at.track)
    }
    fn lane_top(&self, lane: usize) -> f32 {
        RULER_H + (0..lane).map(|index| self.lane_height(index)).sum::<f32>()
    }
    pub fn lane_height(&self, lane: usize) -> f32 {
        let track = self.project.tracks.get(lane);
        track.map_or(LANE_H, |track| self.heights.of(track.id))
            + if self.expanded() == Some(lane) {
                EXTRA_HEIGHT
            } else {
                0.0
            }
    }
    fn gain_top(&self, lane: usize) -> f32 {
        self.lane_top(lane) + 29.0
    }
    fn gain_height(&self, lane: usize) -> f32 {
        self.lane_height(lane) - 41.0
    }

    fn bend_handle(
        &self,
        clip: &Clip,
        lane: usize,
        left: GainPoint,
        right: GainPoint,
    ) -> Option<Point> {
        let start = self.point_position(clip, lane, left);
        let end = self.point_position(clip, lane, right);
        if end.x - start.x < 24.0 || (left.level - right.level).abs() < f32::EPSILON {
            return None;
        }
        Some(Point::new(
            start.x.midpoint(end.x),
            self.gain_top(lane) + (1.0 - left.interpolate(right, 0.5)) * self.gain_height(lane),
        ))
    }

    /// The point under the pointer, and the segment whose bend it would drag.
    fn grabbed(
        &self,
        clip: &Clip,
        lane: usize,
        points: &[GainPoint],
        at: Point,
        alt: bool,
    ) -> (Option<usize>, Option<usize>) {
        let near = points
            .iter()
            .enumerate()
            .filter(|(_, point)| {
                let position = self.point_position(clip, lane, **point);
                (position.x - at.x).abs() <= 6.0 && (position.y - at.y).abs() <= 7.0
            })
            .min_by(|a, b| {
                let far = |point| self.point_position(clip, lane, point).distance(at);
                far(*a.1).total_cmp(&far(*b.1))
            })
            .map(|(index, _)| index);
        let segment = points.windows(2).position(|pair| {
            let [left, right] = [pair[0], pair[1]];
            if alt {
                return (left.level - right.level).abs() >= f32::EPSILON
                    && at.x >= self.point_position(clip, lane, left).x
                    && at.x < self.point_position(clip, lane, right).x;
            }
            near.is_none()
                && self
                    .bend_handle(clip, lane, left, right)
                    .is_some_and(|handle| handle.distance(at) <= 7.0)
        });
        (near, segment)
    }

    fn press_gain(
        &self,
        state: &mut State,
        at: Point,
        button: mouse::Button,
    ) -> Option<canvas::Action<Gesture>> {
        let (lane, target, _) = self.hit(at)?;
        let clip = self.project.tracks[lane]
            .clips
            .iter()
            .find(|clip| clip.id == target.clip)?;
        let baseline = self.project.tracks[lane].baseline(self.parameter);
        let mut points = clip.visible_curve(self.parameter, baseline);
        let before = points.clone();
        let (near, segment) = self.grabbed(clip, lane, &points, at, state.modifiers.alt());
        let edited = |points| {
            Some(canvas::Action::publish(Gesture::Gain(target, points, None)).and_capture())
        };
        if button == mouse::Button::Right {
            if let Some(index) = segment {
                points[index].bend = 0.0;
                return edited(points);
            }
            let Some(index) = near else {
                return Some(
                    canvas::Action::publish(Gesture::Menu(target, state.window)).and_capture(),
                );
            };
            if index == 0 || index + 1 == points.len() {
                points[index].level = baseline;
            } else {
                points.remove(index);
            }
            return edited(points);
        }
        let again = state.again(at);
        // A point just added by the first click is left alone by the second.
        state.clicked = (segment.is_some() || near.is_some()).then(|| (at, Instant::now()));
        if again && let Some(index) = segment {
            points[index].bend = 0.0;
            return edited(points);
        }
        if again && let Some(index) = near {
            points[index].level = baseline;
            return edited(points);
        }
        let source_us = clip
            .source_at(self.us(at.x))
            .clamp(clip.source_in_us, clip.source_in_us + clip.source_len());
        let freehand = self.pencil && segment.is_none();
        let index = if let Some(index) = segment {
            index
        } else if let Some(index) = near.filter(|_| !freehand) {
            index
        } else if freehand {
            cueframe_core::insert_on_curve(&mut points, source_us)
        } else {
            let curve_y = self.gain_top(lane)
                + (1.0 - cueframe_core::gain_at(&points, source_us)) * self.gain_height(lane);
            if (curve_y - at.y).abs() > ON_LINE_PX {
                // Away from the curve: choose this place, change nothing.
                let gesture = Gesture::Select(target, Some(self.us(at.x)));
                return Some(canvas::Action::publish(gesture).and_capture());
            }
            cueframe_core::insert_on_curve(&mut points, source_us)
        };
        let mut drag = GainDrag {
            target,
            bending: segment.map(|index| (at.y, points[index].bend)),
            original_level: points[index].level,
            held: if segment.is_some() || freehand {
                at
            } else {
                self.point_position(clip, lane, points[index])
            },
            pointer: at,
            before,
            points,
            fading: false,
            freehand,
            parameter: self.parameter,
            index,
            lane,
        };
        if drag.freehand {
            self.move_point(clip, &mut drag, at);
        }
        state.gain = Some(drag);
        Some(canvas::Action::request_redraw().and_capture())
    }

    fn drop_event(
        &self,
        id: Uuid,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Gesture>> {
        let point = cursor.position_in(bounds)?;
        let lane = self.lane_at(point.y)?;
        match event {
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(
                canvas::Action::publish(Gesture::PlaceAsset(
                    id,
                    self.project.tracks[lane].id,
                    self.us(point.x),
                ))
                .and_capture(),
            ),
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                Some(canvas::Action::request_redraw())
            }
            _ => None,
        }
    }

    /// Follows the pointer, at a tenth of its travel while Shift is held.
    fn follow(&self, clip: &Clip, drag: &mut GainDrag, at: Point, fine: bool) {
        let travel = at - drag.pointer;
        drag.pointer = at;
        drag.held += travel * if fine { FINE } else { 1.0 };
        self.move_point(clip, drag, drag.held);
    }

    fn press_clip(&self, state: &mut State, at: Point) -> Option<canvas::Action<Gesture>> {
        let Some((lane, clip, grab)) = self.hit(at) else {
            state.marquee = Some(group::Marquee::from(self.us(at.x), at));
            return Some(canvas::Action::capture());
        };
        let found = &self.project.tracks[lane]
            .clips
            .iter()
            .find(|c| c.id == clip.clip)?;
        let (start, end) = match grab {
            Grab::Camera { index, .. } => {
                let item = found.camera.get(index)?;
                (
                    found.timeline_at(item.start_us),
                    found.timeline_at(item.end_us),
                )
            }
            _ => (found.start_us, found.end_us()),
        };
        state.drag = Some(Drag {
            clip,
            grab,
            press_x: at.x,
            moved: false,
            start,
            end,
            lane,
            guide: None,
        });
        // Opening the inspector on press would rebuild the canvas and lose the drag.
        Some(canvas::Action::request_redraw().and_capture())
    }

    fn point_position(&self, clip: &Clip, lane: usize, point: GainPoint) -> Point {
        Point::new(
            self.x(clip.timeline_at(point.source_us)),
            self.gain_top(lane) + (1.0 - point.level) * self.gain_height(lane),
        )
    }

    fn move_point(&self, clip: &Clip, drag: &mut GainDrag, at: Point) {
        if let Some((start_y, bend)) = drag.bending {
            let difference = drag.points[drag.index + 1].level - drag.points[drag.index].level;
            let height = self.gain_height(drag.lane) * difference.abs().max(0.4);
            let value = bend + 2.0 * (start_y - at.y) * difference.signum() / height;
            drag.points[drag.index].bend = if value.abs() < 0.035 {
                0.0
            } else {
                value.clamp(-GainPoint::MAX_BEND, GainPoint::MAX_BEND)
            };
            return;
        }
        let level =
            (1.0 - (at.y - self.gain_top(drag.lane)) / self.gain_height(drag.lane)).clamp(0.0, 1.0);
        let level = if matches!(
            drag.parameter,
            Parameter::Pan | Parameter::Warmth | Parameter::Air | Parameter::Clarity
        ) && (level - 0.5).abs() < 0.022
        {
            0.5
        } else {
            level
        };
        let points = &mut drag.points;
        if drag.freehand {
            let source_us = clip
                .source_at(self.us(at.x))
                .clamp(clip.source_in_us, clip.source_in_us + clip.source_len());
            let previous = points[drag.index].source_us;
            if self.scale.span(clip.unscaled(previous.abs_diff(source_us))) < 4.0
                && source_us != clip.source_in_us
                && source_us != clip.source_in_us + clip.source_len()
            {
                points[drag.index].level = level;
                return;
            }
            let from = points.partition_point(|point| point.source_us < source_us.min(previous));
            let to = points.partition_point(|point| point.source_us <= source_us.max(previous));
            let point = GainPoint {
                bend: 0.0,
                source_us,
                level,
            };
            match source_us.cmp(&previous) {
                std::cmp::Ordering::Greater => {
                    points.splice(from + 1..to, [point]);
                    drag.index = from + 1;
                }
                std::cmp::Ordering::Less => {
                    points.splice(from..to - 1, [point]);
                    drag.index = from;
                }
                std::cmp::Ordering::Equal => points[drag.index] = point,
            }
            return;
        }
        let last = points.len() - 1;
        let edge = points[drag.index];
        let distance = at.x - self.x(clip.timeline_at(edge.source_us));
        let pull_in = drag.index == 0 && distance > EDGE_PX;
        let pull_out = drag.index == last && distance < -EDGE_PX;
        if drag.parameter == Parameter::Volume
            && (pull_in || pull_out)
            && drag.original_level > 0.99
        {
            let insert = if pull_in { 1 } else { last };
            if points[insert].source_us - points[insert - 1].source_us > 1 {
                points[drag.index].level = 0.0;
                points.insert(insert, GainPoint { level: 1.0, ..edge });
                drag.index = insert;
                drag.fading = true;
            }
        }
        let index = drag.index;
        if index > 0 && index + 1 < points.len() {
            points[index].source_us = clip.source_at(self.us(at.x)).clamp(
                points[index - 1].source_us + 1,
                points[index + 1].source_us - 1,
            );
        }
        if drag.fading {
            return;
        }
        points[index].level = level;
    }

    fn stroke_curve(
        &self,
        frame: &mut Frame,
        clip: &Clip,
        lane: usize,
        points: &[GainPoint],
        active: bool,
    ) {
        let path = Path::new(|builder| {
            let mut previous = self.point_position(clip, lane, points[0]);
            builder.move_to(previous);
            for pair in points.windows(2) {
                let next = self.point_position(clip, lane, pair[1]);
                if pair[0].bend != 0.0 {
                    let steps = (next.x - previous.x).ceil().clamp(2.0, 256.0) as usize;
                    for step in 1..steps {
                        let fraction = step as f32 / steps as f32;
                        let level = pair[0].interpolate(pair[1], fraction);
                        builder.line_to(Point::new(
                            previous.x + fraction * (next.x - previous.x),
                            self.gain_top(lane) + (1.0 - level) * self.gain_height(lane),
                        ));
                    }
                }
                builder.line_to(next);
                previous = next;
            }
        });
        frame.stroke(
            &path,
            Stroke::default()
                .with_color(CURVE)
                .with_width(if active { 2.0 } else { 1.0 }),
        );
    }

    fn draw_bend_handles(&self, frame: &mut Frame, clip: &Clip, lane: usize, points: &[GainPoint]) {
        for pair in points.windows(2) {
            if let Some(center) = self.bend_handle(clip, lane, pair[0], pair[1]) {
                Self::draw_diamond(frame, center);
            }
        }
    }

    fn draw_gain(&self, frame: &mut Frame, clip: &Clip, lane: usize, state: &State) {
        let parameter = self.parameter;
        let baseline = self.project.tracks[lane].baseline(parameter);
        let visible;
        let points = if let Some(drag) = state
            .gain
            .as_ref()
            .filter(|drag| drag.target.clip == clip.id)
        {
            &drag.points
        } else {
            visible = clip.visible_curve(parameter, baseline);
            &visible
        };
        let color = CURVE;
        for division in 1..4 {
            let y = self.gain_top(lane) + self.gain_height(lane) * division as f32 / 4.0;
            frame.fill_rectangle(
                Point::new(self.x(clip.start_us), y),
                Size::new(self.scale.span(clip.duration_us), 1.0),
                Color {
                    a: if division == 2 { 0.24 } else { 0.09 },
                    ..style::TEXT
                },
            );
        }
        let positions = points
            .iter()
            .map(|point| self.point_position(clip, lane, *point));
        self.stroke_curve(frame, clip, lane, points, true);
        self.draw_bend_handles(frame, clip, lane, points);
        if let Some(drag) = state
            .gain
            .as_ref()
            .filter(|drag| drag.target.clip == clip.id)
        {
            let point = points[drag.index];
            let (pos, value) = if drag.bending.is_some() {
                let right = points[drag.index + 1];
                let middle = GainPoint {
                    source_us: point.source_us.midpoint(right.source_us),
                    level: point.interpolate(right, 0.5),
                    bend: 0.0,
                };
                (
                    self.point_position(clip, lane, middle),
                    format!("{:+.0}% bend", point.bend * 100.0),
                )
            } else {
                (
                    self.point_position(clip, lane, point),
                    display_value(parameter, point.level),
                )
            };
            let label = Point::new((pos.x - 32.0).max(0.0), pos.y - 26.0);
            frame.fill(
                &Path::rounded_rectangle(label, Size::new(68.0, 20.0), 4.0.into()),
                style::BACKGROUND,
            );
            frame.fill_text(Text {
                content: value,
                position: Point::new(label.x + 7.0, label.y + 3.0),
                color: CURVE,
                size: 11.0.into(),
                ..Text::default()
            });
        }
        for (index, position) in positions.enumerate() {
            if self.picked == Some(points[index].source_us) {
                frame.fill(&Path::circle(position, 7.0), style::TEXT);
            } else if index > 0
                && index + 1 < points.len()
                && (position.x - self.point_position(clip, lane, points[index - 1]).x) < 8.0
            {
                frame.fill(&Path::circle(position, 1.7), color);
                continue;
            }
            frame.fill(&Path::circle(position, 4.5), style::PANEL);
            frame.fill(&Path::circle(position, 3.0), color);
        }
    }

    fn x(&self, us: Micros) -> f32 {
        self.scale.x(us)
    }

    fn us(&self, x: f32) -> Micros {
        self.scale.us(x)
    }

    pub fn height(&self) -> f32 {
        self.lane_top(self.project.tracks.len())
    }

    fn lane_at(&self, y: f32) -> Option<usize> {
        (0..self.project.tracks.len())
            .find(|&lane| (self.lane_top(lane)..self.lane_top(lane + 1)).contains(&y))
    }

    /// The clip under a point, and which part of it was grabbed.
    fn hit(&self, at: Point) -> Option<(usize, ClipRef, Grab)> {
        let lane = self.lane_at(at.y)?;
        let track = &self.project.tracks[lane];
        let drawing = track.clips.iter().find(|clip| {
            self.drawing == Some(clip.id)
                && at.y >= self.gain_top(lane) - 5.0
                && at.x >= self.x(clip.start_us) - 4.0
                && at.x <= self.x(clip.end_us()) + 4.0
        });
        let clip = drawing.or_else(|| {
            track.clips.iter().find(|c| {
                let (a, b) = (self.x(c.start_us), self.x(c.end_us()));
                at.x >= a && at.x <= b
            })
        })?;
        let (a, b) = (self.x(clip.start_us), self.x(clip.end_us()));
        let edges = b - a > EDGE_PX * 3.0;
        let lane_bottom = self.lane_top(lane + 1) - 6.0;
        let in_band = at.y >= lane_bottom - CAMERA_H - 2.0;
        let camera_end = in_band
            .then(|| {
                clip.camera.iter().enumerate().find_map(|(index, item)| {
                    let near = |source| (at.x - self.x(clip.timeline_at(source))).abs() < EDGE_PX;
                    if near(item.end_us) {
                        Some(Grab::Camera { index, end: true })
                    } else if near(item.start_us) {
                        Some(Grab::Camera { index, end: false })
                    } else {
                        None
                    }
                })
            })
            .flatten();
        let grab = if let Some(grab) = camera_end {
            grab
        } else if edges && at.x - a < EDGE_PX {
            Grab::Start
        } else if edges && b - at.x < EDGE_PX {
            Grab::End
        } else {
            Grab::Move {
                offset: self.us(at.x).saturating_sub(clip.start_us),
            }
        };
        let id = ClipRef {
            track: track.id,
            clip: clip.id,
        };
        Some((lane, id, grab))
    }

    /// Edges a moving clip or trimmed edge may snap to.
    fn snap_points(&self, except: &[Uuid]) -> Vec<Micros> {
        let mut points = vec![0, self.playhead];
        for track in &self.project.tracks {
            for clip in track.clips.iter().filter(|c| !except.contains(&c.id)) {
                points.extend([clip.start_us, clip.end_us()]);
            }
        }
        points
    }

    /// The nearest of these times within reach of the pointer.
    fn near(&self, value: Micros, points: &[Micros]) -> Option<Micros> {
        let reach = self.scale.length(SNAP_PX);
        points
            .iter()
            .copied()
            .filter(|p| p.abs_diff(value) <= reach)
            .min_by_key(|p| p.abs_diff(value))
    }

    /// Where an edge at `value` sticks: an edge or the playhead first, then the grid.
    fn snap(&self, value: Micros, points: &[Micros]) -> Option<Micros> {
        self.near(value, points).or_else(|| {
            let line = self.scale.nearest_line(value);
            (line.abs_diff(value) <= self.scale.length(GRID_SNAP_PX)).then_some(line)
        })
    }

    /// Moves what is dragged to the pointer, sticking unless `free`.
    fn proposed(&self, drag: &mut Drag, at: Point, free: bool) {
        let track = self.project.tracks.iter().find(|t| t.id == drag.clip.track);
        let Some(clip) = track.and_then(|t| t.clips.iter().find(|c| c.id == drag.clip.clip)) else {
            return;
        };
        let sticks = self.snapping && !free;
        let points = self.snap_points(&self.moving(clip.id));
        let pointer = self.us(at.x);
        let source_len = self
            .project
            .asset(clip.asset_id)
            .and_then(|a| a.duration_us);
        drag.guide = None;
        match drag.grab {
            Grab::Move { offset } => {
                let start = pointer.saturating_sub(offset);
                let len = clip.duration_us;
                let mut place = start;
                if sticks {
                    let lead = self.near(start, &points);
                    let tail = self.near(start + len, &points).filter(|p| *p >= len);
                    let nearer = |lead: &Micros| {
                        tail.is_none_or(|t| lead.abs_diff(start) <= t.abs_diff(start + len))
                    };
                    (place, drag.guide) = if let Some(lead) = lead.filter(nearer) {
                        (lead, Some(lead))
                    } else if let Some(tail) = tail {
                        (tail - len, Some(tail))
                    } else if let Some(line) = self.snap(start, &[]) {
                        (line, Some(line))
                    } else {
                        (start, None)
                    };
                }
                drag.start = place;
                drag.end = place + len;
                let media = track.map(|t| t.kind.media());
                if let Some(lane) = self.lane_at(at.y)
                    && Some(self.project.tracks[lane].kind.media()) == media
                {
                    drag.lane = lane;
                }
            }
            Grab::Start => {
                let earliest = clip
                    .start_us
                    .saturating_sub(clip.unscaled(clip.source_in_us));
                let stuck = self.snap(pointer, &points).filter(|_| sticks);
                drag.start = stuck
                    .unwrap_or(pointer)
                    .clamp(earliest, clip.end_us() - MIN_CLIP_US);
                drag.guide = stuck.filter(|at| *at == drag.start);
            }
            Grab::Camera { end, .. } => {
                let stuck = self.snap(pointer, &[self.playhead]).filter(|_| sticks);
                let to = stuck.unwrap_or(pointer);
                let edge = if end {
                    drag.end = to.clamp(drag.start + MIN_CAMERA_US, clip.end_us());
                    drag.end
                } else {
                    drag.start = to.clamp(clip.start_us, drag.end - MIN_CAMERA_US);
                    drag.start
                };
                drag.guide = stuck.filter(|at| *at == edge);
            }
            Grab::End => {
                let latest = source_len.map_or(Micros::MAX, |len| {
                    clip.start_us + clip.unscaled(len.saturating_sub(clip.source_in_us))
                });
                let stuck = self.snap(pointer, &points).filter(|_| sticks);
                drag.end = stuck.unwrap_or(pointer).clamp(
                    clip.start_us + MIN_CLIP_US,
                    latest.max(clip.start_us + MIN_CLIP_US),
                );
                drag.guide = stuck.filter(|at| *at == drag.end);
            }
        }
    }

    /// Ends whatever was being dragged, as one edit, or a click where nothing moved.
    fn release(&self, state: &mut State) -> Option<canvas::Action<Gesture>> {
        if let Some(drag) = state.join.take() {
            return Some(canvas::Action::publish(drag.finish()).and_capture());
        }
        if let Some(drag) = state.fade.take() {
            return Some(canvas::Action::publish(drag.finish()).and_capture());
        }
        if let Some(drag) = state.gain.take() {
            if self.drawing != Some(drag.target.clip) || self.parameter != drag.parameter {
                return None;
            }
            let point = drag.points.get(drag.index).map(|point| point.source_us);
            let gesture = match point {
                Some(point) if drag.points == drag.before => Gesture::Pick(point),
                point => Gesture::Gain(drag.target, drag.points, point.filter(|_| !drag.freehand)),
            };
            return Some(canvas::Action::publish(gesture).and_capture());
        }
        state.scrubbing = false;
        if let Some(marquee) = state.marquee.take() {
            let gesture = if marquee.moved {
                Gesture::Choose(self.touched(&marquee), state.modifiers.shift())
            } else {
                Gesture::Background(marquee.anchor_us)
            };
            return Some(canvas::Action::publish(gesture).and_capture());
        }
        let drag = state.drag.take()?;
        if !drag.moved {
            if state.modifiers.shift() {
                return Some(canvas::Action::publish(Gesture::Toggle(drag.clip)).and_capture());
            }
            let time = matches!(drag.grab, Grab::Move { .. }).then(|| self.us(drag.press_x));
            return Some(canvas::Action::publish(Gesture::Select(drag.clip, time)).and_capture());
        }
        let event = match drag.grab {
            Grab::Move { .. } if state.modifiers.alt() || self.grouped(drag.clip.clip) => {
                return self.shifted(&drag, state.modifiers.alt());
            }
            Grab::Move { .. } if self.overlap(state, &drag).is_some() => Gesture::MoveOver {
                clip: drag.clip,
                to: self.project.tracks[drag.lane].id,
                start: drag.start,
            },
            Grab::Move { .. } => Gesture::Move {
                clip: drag.clip,
                to: self.project.tracks[drag.lane].id,
                start: drag.start,
            },
            Grab::Start | Grab::End => Gesture::Trim {
                clip: drag.clip,
                start: drag.start,
                end: drag.end,
            },
            Grab::Camera { index, .. } => Gesture::Camera {
                clip: drag.clip,
                index,
                start: drag.start,
                end: drag.end,
            },
        };
        Some(canvas::Action::publish(event))
    }
}

impl Timeline<'_> {
    fn hold(
        &self,
        state: &mut State,
        modifiers: iced::keyboard::Modifiers,
        at: Option<Point>,
    ) -> Option<canvas::Action<Gesture>> {
        let before = std::mem::replace(&mut state.modifiers, modifiers);
        // A drag lets go of what it is stuck to, or sticks again, without waiting for a move.
        let mut drag = state
            .drag
            .filter(|drag| drag.moved && before != modifiers)?;
        self.proposed(&mut drag, at?, modifiers.command());
        state.drag = Some(drag);
        Some(canvas::Action::request_redraw())
    }

    /// The pointer moved: carries on whatever is being dragged, or notes what it is over.
    fn pointed(
        &self,
        state: &mut State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Gesture>> {
        let at = cursor.position_from(bounds.position())?;
        if let Some(drag) = &mut state.join {
            self.move_join(drag, at);
            return Some(canvas::Action::request_redraw().and_capture());
        }
        if let Some(drag) = &mut state.fade {
            self.move_fade(drag, at, self.snapping && !state.modifiers.command());
            return Some(canvas::Action::request_redraw().and_capture());
        }
        if let Some(drag) = &mut state.gain {
            let clip = self
                .project
                .tracks
                .get(drag.lane)?
                .clips
                .iter()
                .find(|clip| clip.id == drag.target.clip)?;
            self.follow(clip, drag, at, state.modifiers.shift());
            return Some(canvas::Action::request_redraw().and_capture());
        }
        if let Some(marquee) = &mut state.marquee {
            marquee.reach(self.us(at.x), at);
            return Some(canvas::Action::request_redraw().and_capture());
        }
        if state.scrubbing {
            return Some(canvas::Action::publish(Gesture::Seek(self.us(at.x))).and_capture());
        }
        let Some(mut drag) = state.drag else {
            let over = cursor
                .position_in(bounds)
                .and_then(|at| self.hit(at))
                .map(|(_, target, _)| target.clip);
            return (std::mem::replace(&mut state.hovered, over) != over)
                .then(canvas::Action::request_redraw);
        };
        if !drag.moved && (at.x - drag.press_x).abs() < DRAG_PX {
            return None;
        }
        drag.moved = true;
        self.proposed(&mut drag, at, state.modifiers.command());
        state.drag = Some(drag);
        Some(canvas::Action::request_redraw().and_capture())
    }

    /// Cmd with the wheel zooms where the pointer is. Sideways movement scrolls through time;
    /// up and down is left to the list of tracks.
    fn wheel(
        &self,
        state: &State,
        at: Point,
        delta: mouse::ScrollDelta,
    ) -> Option<canvas::Action<Gesture>> {
        let (mut across, mut down) = match delta {
            mouse::ScrollDelta::Lines { x, y } => (x * 60.0, y * 60.0),
            mouse::ScrollDelta::Pixels { x, y } => (x, y),
        };
        if state.modifiers.command() {
            let factor = (down / 240.0).clamp(-1.0, 1.0).exp();
            return Some(canvas::Action::publish(Gesture::Zoom(factor, at.x)).and_capture());
        }
        // macOS already turns Shift and a wheel sideways.
        if state.modifiers.shift() && !cfg!(target_os = "macos") {
            std::mem::swap(&mut across, &mut down);
        }
        (across != 0.0 && across.abs() >= down.abs()).then(|| {
            let to = self.scale.scroll - f64::from(across);
            canvas::Action::publish(Gesture::Scroll(to)).and_capture()
        })
    }

    /// What the drag is stuck to, and the times it would leave, beside the dragged clip.
    fn draw_drag(
        &self,
        frame: &mut Frame,
        drag: &Drag,
        over: Option<cueframe_core::join::Overlap>,
        height: f32,
    ) {
        if let Some(at) = drag.guide {
            frame.fill_rectangle(
                Point::new(self.x(at) - 0.5, 0.0),
                Size::new(1.0, height),
                style::TEXT,
            );
        }
        let clip = self
            .project
            .tracks
            .iter()
            .flat_map(|track| &track.clips)
            .find(|clip| clip.id == drag.clip.clip);
        let Some(clip) = clip else { return };
        let change = match drag.grab {
            Grab::Start => Some((drag.start, clip.start_us)),
            Grab::End => Some((drag.end, clip.end_us())),
            Grab::Move { .. } | Grab::Camera { .. } => None,
        };
        let change = change.map_or(String::new(), |(now, before)| {
            let sign = if now < before { '−' } else { '+' };
            format!(" · {sign}{:.3} s", now.abs_diff(before) as f64 / 1e6)
        });
        let words = format!(
            "{} – {} · {:.3} s{change}",
            style::exact_time(drag.start),
            style::exact_time(drag.end),
            (drag.end - drag.start) as f64 / 1e6,
        );
        let words = over.map_or(words, |over| {
            format!("Crossfade {:.2} s", (over.half_us * 2) as f64 / 1e6)
        });
        let width = style::measure(&words, style::SMALL) + 16.0;
        let left = self.x(drag.start).min(self.scale.width - width).max(0.0);
        let top = self.lane_top(drag.lane) - 20.0;
        frame.fill(
            &Path::rounded_rectangle(Point::new(left, top), Size::new(width, 24.0), 4.0.into()),
            style::BACKGROUND,
        );
        frame.fill_text(Text {
            content: words,
            position: Point::new(left + 8.0, top + 4.0),
            size: style::SMALL.into(),
            color: style::TEXT,
            ..Text::default()
        });
    }
}

impl canvas::Program<Gesture> for Timeline<'_> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Gesture>> {
        if let Some(id) = self.dragging_asset {
            return self.drop_event(id, event, bounds, cursor);
        }
        match event {
            Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                self.hold(state, *modifiers, cursor.position_from(bounds.position()))
            }
            Event::Window(iced::window::Event::Unfocused) => {
                *state = State::default();
                Some(canvas::Action::request_redraw())
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) if state.fade.is_some()
                || state.join.is_some()
                || state.gain.is_some()
                || state.drag.is_some()
                || state.marquee.is_some() =>
            {
                state.fade = None;
                state.join = None;
                state.gain = None;
                state.drag = None;
                state.marquee = None;
                Some(canvas::Action::publish(Gesture::Dropped).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(
                button @ (mouse::Button::Left | mouse::Button::Right),
            )) => {
                let at = cursor.position_in(bounds)?;
                if self.drawing.is_some()
                    && self.hit(at).is_some_and(|(lane, target, _)| {
                        self.drawing == Some(target.clip) && at.y >= self.gain_top(lane) - 5.0
                    })
                {
                    return self.press_gain(state, at, *button);
                }
                if let Some(action) = self.press_join(state, at, *button) {
                    return Some(action);
                }
                if let Some(action) = self.press_fade(state, at, *button) {
                    return Some(action);
                }
                if *button == mouse::Button::Right {
                    let (_, target, _) = self.hit(at)?;
                    return Some(
                        canvas::Action::publish(Gesture::Menu(target, state.window)).and_capture(),
                    );
                }
                if at.y < RULER_H {
                    if state.again(at) {
                        state.scrubbing = false;
                        return Some(canvas::Action::publish(Gesture::Fit).and_capture());
                    }
                    state.clicked = Some((at, Instant::now()));
                    state.scrubbing = true;
                    return Some(
                        canvas::Action::publish(Gesture::Seek(self.us(at.x))).and_capture(),
                    );
                }
                self.press_clip(state, at)
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.window = *position;
                self.pointed(state, bounds, cursor)
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => self.release(state),
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                self.wheel(state, cursor.position_in(bounds)?, *delta)
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let width = bounds.width;
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), style::PANEL);

        for lane in 0..self.project.tracks.len() {
            let y = self.lane_top(lane);
            frame.fill_rectangle(
                Point::new(0.0, y + self.lane_height(lane) - 1.0),
                Size::new(width, 1.0),
                style::LINE,
            );
        }
        self.draw_ruler(&mut frame, width);

        for (lane, track) in self.project.tracks.iter().enumerate() {
            for clip in &track.clips {
                let dragged = state.drag.filter(|d| d.moved && d.clip.clip == clip.id);
                let together = self.shifting(state);
                if together.iter().any(|(id, ..)| *id == clip.id) && !state.modifiers.alt() {
                    continue;
                }
                let dragged = dragged.filter(|d| !matches!(d.grab, Grab::Move { .. }));
                let camera = dragged.and_then(|d| match d.grab {
                    Grab::Camera { index, .. } => Some((index, d.start, d.end)),
                    _ => None,
                });
                let (start, end, lane) = dragged
                    .filter(|_| camera.is_none())
                    .map_or((clip.start_us, clip.end_us(), lane), |d| {
                        (d.start, d.end, d.lane)
                    });
                let selected = self.chosen(clip.id);
                self.draw_clip(&mut frame, track.kind, clip, (start, end), lane, selected);
                if dragged.is_none() && track.kind.media() == cueframe_core::Media::Audio {
                    self.draw_fades(&mut frame, clip, lane, state);
                }
                if selected && dragged.is_none() && self.drawing == Some(clip.id) {
                    self.draw_gain(&mut frame, clip, lane, state);
                }
                if !clip.camera.is_empty() {
                    let shift = i128::from(start) - i128::from(clip.start_us);
                    self.draw_camera(&mut frame, clip, lane, shift, camera);
                }
            }
        }

        for lane in 0..self.project.tracks.len() {
            self.draw_joins(&mut frame, lane, state);
        }
        self.draw_shifting(&mut frame, state);
        if let Some(marquee) = state.marquee.as_ref().filter(|marquee| marquee.moved) {
            self.draw_marquee(&mut frame, marquee);
        }
        if let Some(drag) = state.drag.filter(|drag| drag.moved) {
            let over = self.overlap(state, &drag);
            if let Some(over) = over {
                self.draw_overlap(&mut frame, drag.lane, over);
            }
            self.draw_drag(&mut frame, &drag, over, bounds.height);
        }
        self.draw_marks(&mut frame, bounds.height);
        self.draw_playhead(&mut frame, bounds.height);
        if state.drag.is_none()
            && state.gain.is_none()
            && let Some(at) = cursor.position_in(bounds)
            && let Some((lane, target, _)) = self.hit(at)
            && at.y < self.lane_top(lane) + 24.
            && let Some(clip) = self.project.tracks[lane]
                .clips
                .iter()
                .find(|clip| clip.id == target.clip)
        {
            self.hover_name(&mut frame, clip, at);
        }
        if let Some(asset) = self.dragging_asset.and_then(|id| self.project.asset(id))
            && let Some(at) = cursor.position_in(bounds)
            && let Some(lane) = self.lane_at(at.y)
        {
            let track = &self.project.tracks[lane];
            let time = self.us(at.x);
            let valid = crate::library::compatible(self.project, asset, track.id, time);
            let top = self.lane_top(lane);
            let color = if valid { style::ACCENT } else { style::DANGER };
            frame.fill_rectangle(
                Point::new(at.x, top),
                Size::new(3., self.lane_height(lane)),
                color,
            );
            frame.fill_text(Text {
                content: if valid {
                    format!("{} · {}", track.name, style::time(time))
                } else {
                    "Unavailable".into()
                },
                position: Point::new(at.x + 6., top + 8.),
                size: 13.into(),
                color,
                ..Text::default()
            });
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state
            .drag
            .is_some_and(|d| d.moved && matches!(d.grab, Grab::Move { .. }))
            && state.modifiers.alt()
        {
            return mouse::Interaction::Copy;
        }
        if state.drag.is_some_and(|d| d.moved) {
            return mouse::Interaction::Grabbing;
        }
        let Some(at) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        if let Some(over) = self
            .join_cursor(state, at)
            .or_else(|| self.fade_cursor(state, at))
        {
            return over;
        }
        match self.hit(at) {
            Some((lane, target, _))
                if self.drawing == Some(target.clip) && at.y >= self.gain_top(lane) - 5.0 =>
            {
                if state.modifiers.alt()
                    || state
                        .gain
                        .as_ref()
                        .is_some_and(|drag| drag.bending.is_some())
                {
                    mouse::Interaction::ResizingVertically
                } else if self.pencil {
                    mouse::Interaction::Crosshair
                } else {
                    mouse::Interaction::Pointer
                }
            }
            Some((_, _, Grab::Start | Grab::End)) => mouse::Interaction::ResizingHorizontally,
            Some(_) => mouse::Interaction::Grab,
            None if at.y < RULER_H => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }
}

impl Timeline<'_> {
    fn draw_playhead(&self, frame: &mut Frame, height: f32) {
        let x = self.x(self.playhead);
        frame.fill_rectangle(
            Point::new(x - 1.0, 0.0),
            Size::new(2.0, height),
            style::ACCENT,
        );
        frame.fill(
            &Path::new(|b| {
                b.move_to(Point::new(x - 6.0, 0.0));
                b.line_to(Point::new(x + 6.0, 0.0));
                b.line_to(Point::new(x, 9.0));
                b.close();
            }),
            style::ACCENT,
        );
    }

    fn draw_marks(&self, frame: &mut Frame, height: f32) {
        if let Some((start, end)) = self.looped {
            let (left, width) = (self.x(start), self.scale.span(end - start));
            let tint = |a| Color { a, ..style::ACCENT };
            frame.fill_rectangle(Point::new(left, 0.0), Size::new(width, height), tint(0.05));
            frame.fill_rectangle(Point::new(left, 0.0), Size::new(width, RULER_H), tint(0.28));
        }
        let mark = iced::Color::from_rgb8(0xE8, 0xB3, 0x4A);
        let tint = iced::Color { a: 0.14, ..mark };
        if let (Some(start), Some(end)) = self.marks
            && end > start
        {
            let (left, right) = (self.x(start), self.x(end));
            frame.fill_rectangle(Point::new(left, 0.0), Size::new(right - left, height), tint);
        }
        for at in [self.marks.0, self.marks.1].into_iter().flatten() {
            let x = self.x(at);
            frame.fill_rectangle(Point::new(x, 0.0), Size::new(1.0, height), mark);
            frame.fill_rectangle(Point::new(x - 3.0, 0.0), Size::new(7.0, 6.0), mark);
        }
    }

    fn draw_ruler(&self, frame: &mut Frame, width: f32) {
        frame.fill_rectangle(Point::ORIGIN, Size::new(width, RULER_H), style::BACKGROUND);
        let (fine, labelled) = self.scale.grid();
        let first = self.us(0.0) * 30 / 1_000_000 / labelled * labelled;
        for frames in (first..).step_by(fine as usize) {
            let x = self.x(scale::frame_us(frames));
            if x > width {
                break;
            }
            let major = frames % labelled == 0;
            let h = if major { 10.0 } else { 5.0 };
            frame.fill_rectangle(Point::new(x, RULER_H - h), Size::new(1.0, h), style::LINE);
            frame.fill_rectangle(
                Point::new(x, RULER_H),
                Size::new(1.0, self.height() - RULER_H),
                Color {
                    a: if major { 0.75 } else { 0.32 },
                    ..style::LINE
                },
            );
            if major {
                let seconds = frames / 30;
                let tenths = if labelled < 30 {
                    format!(".{}", frames % 30 / 3)
                } else {
                    String::new()
                };
                let content = format!("{}:{:02}{tenths}", seconds / 60, seconds % 60);
                frame.fill_text(Text {
                    content,
                    position: Point::new(x + 4.0, 5.0),
                    color: style::MUTED,
                    size: 11.0.into(),
                    ..Text::default()
                });
            }
        }
    }

    /// Each camera move as a ramp along the bottom of its clip: up while zooming in, flat while
    /// holding, down on the way back, with grips at both ends. `dragged` is a move being
    /// retimed, with its new timeline ends.
    fn draw_camera(
        &self,
        frame: &mut Frame,
        clip: &cueframe_core::Clip,
        lane: usize,
        shift: i128,
        dragged: Option<(usize, Micros, Micros)>,
    ) {
        let bottom = self.lane_top(lane + 1) - 8.0;
        let x = |t: Micros| self.x((i128::from(t) + shift).max(0) as Micros);
        for (index, item) in clip.camera.iter().enumerate() {
            let item = match dragged {
                Some((which, start, end)) if which == index => {
                    item.spanning(clip.source_at(start), clip.source_at(end))
                }
                _ => *item,
            };
            let at = |source| x(clip.timeline_at(source));
            let (zoom_in, held, leaving, back) = (
                at(item.start_us),
                at(item.arrive_us),
                at(item.leave_us),
                at(item.end_us),
            );
            let top = bottom - CAMERA_H + 2.0;
            let ramp = Path::new(|p| {
                p.move_to(Point::new(zoom_in, bottom));
                p.line_to(Point::new(held, top));
                p.line_to(Point::new(leaving, top));
                p.line_to(Point::new(back, bottom));
                p.close();
            });
            let tint = if item.zoom > 1.0 {
                style::ACCENT
            } else {
                color!(0xf2_c3_4e)
            };
            frame.fill(&ramp, Color { a: 0.45, ..tint });
            for grip in [zoom_in, back] {
                frame.fill_rectangle(
                    Point::new(grip - 1.5, bottom - CAMERA_H),
                    Size::new(3.0, CAMERA_H),
                    tint,
                );
            }
        }
    }

    /// Thumbnails along a picture clip, each covered where the clip hides part of the picture.
    fn draw_thumbs(
        &self,
        frame: &mut Frame,
        clip: &cueframe_core::Clip,
        (start, end): (Micros, Micros),
        source_in: Micros,
        (left, top, size): (f32, f32, Size),
    ) {
        let height = size.height;
        let asset = self.project.asset(clip.asset_id);
        if let Some(info) = asset
            .filter(|a| a.kind == AssetKind::Video)
            .and_then(|a| self.videos.get(&a.id))
        {
            let thumb_h = height - 22.0;
            let thumb_w = (thumb_h * info.width as f32 / info.height.max(1) as f32)
                .min(crate::thumbs::SLOT_PX - 2.0);
            for (offset, source) in crate::thumbs::slots(
                start,
                end,
                source_in,
                clip.speed,
                self.scale.px_per_s,
                self.scale.view(),
            ) {
                let pts = info.frames[info.frame_index(source).unwrap_or(0)];
                let Some(handle) = self.thumbs.get((clip.asset_id, pts)) else {
                    continue;
                };
                let w = thumb_w.min(size.width - offset - 2.0);
                if w > 4.0 {
                    let place = Rectangle::new(
                        Point::new(left + offset + 1.0, top + 19.0),
                        Size::new(w, thumb_h),
                    );
                    frame.draw_image(place, iced::advanced::image::Image::new(handle.clone()));
                    // Thumbnails are shared source frames: hide what this clip hides, rounding
                    // outward like the composed picture.
                    for area in clip.hidden_at(source) {
                        let x0 = (place.x + area.x as f32 * place.width).floor();
                        let y0 = (place.y + area.y as f32 * place.height).floor();
                        let x1 = (place.x + (area.x + area.width) as f32 * place.width).ceil();
                        let y1 = (place.y + (area.y + area.height) as f32 * place.height).ceil();
                        frame.fill_rectangle(
                            Point::new(x0, y0),
                            Size::new(x1 - x0, y1 - y0),
                            Color::BLACK,
                        );
                    }
                }
            }
        }
    }

    fn hover_name(&self, frame: &mut Frame, clip: &Clip, at: Point) {
        let title = clip
            .label
            .clone()
            .or_else(|| {
                clip.performance
                    .as_ref()
                    .map(cueframe_core::Performance::plain_text)
            })
            .or_else(|| {
                self.project
                    .asset(clip.asset_id)
                    .map(|asset| asset.name.clone())
            })
            .unwrap_or_default();
        let width = style::measure(&title, style::SMALL);
        if width < self.scale.span(clip.duration_us) - 14. {
            return;
        }
        let position = Point::new((at.x - width.min(420.) / 2.).max(0.), at.y - 28.);
        frame.fill_rectangle(
            position,
            Size::new(width.min(420.) + 16., 24.),
            style::BACKGROUND,
        );
        frame.fill_text(Text {
            content: style::fit(&title, 420., style::SMALL),
            position: Point::new(position.x + 8., position.y + 4.),
            size: style::SMALL.into(),
            color: style::TEXT,
            ..Text::default()
        });
    }

    /// What a clip is called, after anything about it that needs attention.
    fn title(&self, clip: &cueframe_core::Clip) -> String {
        let name = match (&clip.performance, self.project.asset(clip.asset_id)) {
            _ if clip.label.is_some() => clip.label.clone().unwrap_or_default(),
            (Some(performance), _) => performance.plain_text(),
            (None, Some(asset)) => asset.name.clone(),
            (None, None) => "Missing media".into(),
        };
        if let Some(state) = clip.turn_id.and_then(|id| self.dialogue.label(id)) {
            format!("{state} · {name}")
        } else if self.missing.contains(&clip.asset_id) {
            format!("Missing · {name}")
        } else {
            name
        }
    }

    fn draw_clip(
        &self,
        frame: &mut Frame,
        kind: TrackKind,
        clip: &cueframe_core::Clip,
        (start, end): (Micros, Micros),
        lane: usize,
        selected: bool,
    ) {
        let top = self.lane_top(lane) + 6.0;
        let height = self.lane_height(lane) - 12.0;
        let left = self.x(start);
        let size = Size::new((self.x(end) - left).max(2.0), height);
        if left > self.scale.width || left + size.width < 0.0 {
            return;
        }
        let accent =
            speaker_color(self.project, clip.speaker_id).unwrap_or_else(|| lane_color(kind));
        let base = clip.color.map_or(
            Color {
                a: if selected { 0.20 } else { 0.11 },
                ..accent
            },
            style::clip_color,
        );
        let shape = Path::rounded_rectangle(Point::new(left, top), size, 4.0.into());
        frame.fill(&shape, base);
        frame.stroke(
            &shape,
            Stroke::default().with_color(Color { a: 0.34, ..accent }),
        );
        if size.width > 5.0 {
            frame.fill_rectangle(
                Point::new(left + 1.0, top + 1.0),
                Size::new(size.width - 2.0, 18.0),
                Color { a: 0.12, ..accent },
            );
        }

        let asset = self.project.asset(clip.asset_id);
        // Trimming the start moves into the source; moving the clip does not.
        let trimmed = end == clip.end_us() && start != clip.start_us;
        let source_in = if trimmed {
            let moved = (start as f64 - clip.start_us as f64) * clip.speed;
            (clip.source_in_us as f64 + moved).max(0.0).round() as u64
        } else {
            clip.source_in_us
        };
        self.draw_thumbs(frame, clip, (start, end), source_in, (left, top, size));
        if let Some(peaks) = asset.filter(|a| a.kind == AssetKind::Audio).and_then(|a| {
            self.audio
                .get(&a.id)
                .map(|pcm| &pcm.peaks[..])
                .or_else(|| self.cached_peaks.get(&a.id).map(|p| &p[..]))
        }) {
            let mid = top + height / 2.0 + 9.0;
            let reach = (height - 22.0) / 2.0;
            let wave = Color {
                a: if self.drawing == Some(clip.id) {
                    0.49
                } else {
                    0.89
                },
                ..accent
            };
            // Only what shows: a long clip zoomed in is far wider than the window.
            let mut x = (-left).floor().max(1.0);
            while x < (size.width - 1.0).min(self.scale.width - left) {
                let source = source_in + clip.scaled(self.scale.length(x));
                let index = (source / 10_000) as usize;
                let next = (source_in + clip.scaled(self.scale.length(x + 1.0))) / 10_000;
                let peak = peaks
                    .get(index..(next as usize).max(index + 1).min(peaks.len()))
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .fold(0.0_f32, f32::max)
                    .min(1.0);
                let h = (peak * reach).max(0.5);
                frame.fill_rectangle(Point::new(left + x, mid - h), Size::new(1.0, h * 2.0), wave);
                x += 1.0;
            }
        }

        if self.missing.contains(&clip.asset_id) {
            let warning = Stroke::default().with_width(1.0).with_color(style::WARNING);
            frame.stroke(&shape, warning);
        }
        if size.width > 20.0 {
            frame.fill_text(Text {
                content: style::fit(&self.title(clip), size.width - 14., 11.),
                position: Point::new(left + 7.0, top + 2.0),
                color: style::TEXT,
                size: 11.0.into(),
                ..Text::default()
            });
        }
        if selected {
            frame.stroke(&shape, Stroke::default().with_width(1.5).with_color(accent));
        }
    }
}

/// The strip under the lanes that shows how much of the edit is in view, and drags it.
pub struct Scrollbar {
    pub scale: Scale,
    pub duration: Micros,
}

pub const SCROLLBAR_H: f32 = 10.0;

impl Scrollbar {
    /// The thumb's left edge and width, or nothing when all of it shows.
    fn thumb(&self) -> Option<(f32, f32)> {
        let (seen, all) = (
            f64::from(self.scale.width),
            self.scale.content(self.duration),
        );
        let width = (seen * seen / all).max(28.0);
        (all - seen > 0.5).then(|| {
            let left = self.scale.scroll / (all - seen) * (seen - width);
            (left as f32, width as f32)
        })
    }
}

impl canvas::Program<Gesture> for Scrollbar {
    /// Where on the thumb it is held.
    type State = Option<f32>;

    fn update(
        &self,
        held: &mut Option<f32>,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Gesture>> {
        let (left, width) = self.thumb()?;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let on = (left..=left + width).contains(&at.x);
                *held = Some(if on { at.x - left } else { width / 2.0 });
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if held.is_some() => {}
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(iced::window::Event::Unfocused) => {
                *held = None;
                return None;
            }
            _ => return None,
        }
        let x = cursor.position_from(bounds.position())?.x - (*held)?;
        let (seen, all) = (
            f64::from(self.scale.width),
            self.scale.content(self.duration),
        );
        let to = f64::from(x) / (seen - f64::from(width)).max(1.0) * (all - seen);
        Some(canvas::Action::publish(Gesture::Scroll(to)).and_capture())
    }

    fn draw(
        &self,
        _: &Option<f32>,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), style::PANEL);
        if let Some((left, width)) = self.thumb() {
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(left, 1.0),
                    Size::new(width, bounds.height - 2.0),
                    4.0.into(),
                ),
                style::LINE,
            );
        }
        vec![frame.into_geometry()]
    }
}

#[test]
fn waveform_handles_freehand_and_bends_follow_source_time() {
    use iced::keyboard::Modifiers;
    let mut project = Project::new("Fade");
    let track = project.tracks[1].id;
    let id = project
        .insert_clip(
            track,
            cueframe_core::Media::Audio,
            Clip::new(Uuid::new_v4(), 0, 500_000, 2_000_000),
        )
        .unwrap();
    let timeline = Timeline {
        dragging_asset: None,
        missing: &std::collections::HashSet::new(),
        dialogue: &crate::dialogue::Queue::default(),
        project: &project,
        audio: &Audio::default(),
        cached_peaks: &std::collections::HashMap::new(),
        thumbs: &crate::thumbs::Thumbs::default(),
        videos: &std::collections::HashMap::new(),
        scale: Scale {
            px_per_s: 100.0,
            ..Scale::new(1000.0)
        },
        heights: &crate::lanes::Heights::default(),
        snapping: true,
        playhead: 0,
        selected: Some(ClipRef { track, clip: id }),
        group: &[],
        drawing: Some(id),
        parameter: Parameter::Volume,
        pencil: false,
        picked: None,
        marks: (None, None),
        looped: None,
    };
    let clip = &project.tracks[1].clips[0];
    for (start, end, edge) in [(0.0, 50.0, 0), (200.0, 150.0, 2)] {
        let mut state = State::default();
        let top = timeline.gain_top(1);
        timeline
            .press_gain(&mut state, Point::new(start, top), mouse::Button::Left)
            .unwrap();
        let drag = state.gain.as_mut().unwrap();
        timeline.move_point(clip, drag, Point::new(start, top + 2.0));
        timeline.move_point(clip, drag, Point::new(end, top + 4.0));
        assert_eq!(drag.points.len(), 3);
        assert!(drag.points[edge].level.abs() < f32::EPSILON);
        let middle = u64::midpoint(drag.points[edge].source_us, drag.points[1].source_us);
        assert!((cueframe_core::gain_at(&drag.points, middle) - 0.5).abs() < f32::EPSILON);
    }

    let timeline = Timeline {
        dragging_asset: None,
        parameter: Parameter::Pan,
        pencil: true,
        ..timeline
    };
    let mut state = State::default();
    let top = timeline.gain_top(1);
    timeline
        .press_gain(&mut state, Point::new(30., top + 15.), mouse::Button::Left)
        .unwrap();
    let drag = state.gain.as_mut().unwrap();
    for offset in [40., 60., 80., 70., 50.] {
        timeline.move_point(clip, drag, Point::new(offset, top + offset));
    }
    assert!(drag.points.len() >= 5);
    assert!(
        drag.points
            .windows(2)
            .all(|pair| pair[0].source_us < pair[1].source_us)
    );
    assert_eq!(drag.points[0].source_us, 500_000);
    assert_eq!(drag.points.last().unwrap().source_us, 2_500_000);

    let mut bent_project = project.clone();
    let clip = &mut bent_project.tracks[1].clips[0];
    clip.fade_in_us = 1_000_000;
    let timeline = Timeline {
        dragging_asset: None,
        project: &bent_project,
        parameter: Parameter::Volume,
        ..timeline
    };
    let clip = &bent_project.tracks[1].clips[0];
    let middle_y = top + timeline.gain_height(1) / 2.0;
    for (modifiers, x) in [(Modifiers::empty(), 50.0), (Modifiers::ALT, 18.0)] {
        let mut state = State {
            modifiers,
            ..State::default()
        };
        timeline
            .press_gain(&mut state, Point::new(x, middle_y), mouse::Button::Left)
            .unwrap();
        let drag = state.gain.as_mut().unwrap();
        timeline.move_point(clip, drag, Point::new(x, middle_y - 20.0));
        assert_eq!(drag.points.len(), 3);
        assert!(cueframe_core::gain_at(&drag.points, 1_000_000) > 0.6);
    }
}

//! The timeline: a ruler to scrub, one lane per track, clips you can select, move, trim at
//! either edge and snap to other edges and the playhead.

use crate::mixer::Audio;
use crate::style;
use cueframe_core::{AssetKind, Clip, GainPoint, MIN_CLIP_US, Micros, Project, TrackKind};
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke, Text};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, color};
use uuid::Uuid;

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
pub const LANE_H: f32 = 60.0;
const EDGE_PX: f32 = 7.0;
const SNAP_PX: f32 = 8.0;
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
    Select(ClipRef),
    Gain(ClipRef, Vec<GainPoint>),
    /// A click on an empty lane: nothing selected, playhead moved there.
    Background(Micros),
    Seek(Micros),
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
    pub dialogue: &'a crate::dialogue::Queue,
    pub project: &'a Project,
    pub audio: &'a Audio,
    pub cached_peaks: &'a std::collections::HashMap<Uuid, std::sync::Arc<[f32]>>,
    pub thumbs: &'a crate::thumbs::Thumbs,
    pub videos: &'a std::collections::HashMap<Uuid, std::sync::Arc<crate::video::VideoInfo>>,
    pub px_per_s: f32,
    pub playhead: Micros,
    pub selected: Option<ClipRef>,
    pub drawing: Option<Uuid>,
    /// The marked range's in and out points, drawn on the ruler and across the lanes.
    pub marks: (Option<Micros>, Option<Micros>),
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
}

#[derive(Default)]
pub struct State {
    gain: Option<GainDrag>,
    drag: Option<Drag>,
    scrubbing: bool,
}

struct GainDrag {
    target: ClipRef,
    points: Vec<GainPoint>,
    fading: bool,
    original_level: f32,
    index: usize,
    lane: usize,
}

fn gain_top(lane: usize) -> f32 {
    RULER_H + lane as f32 * LANE_H + 23.0
}

const GAIN_HEIGHT: f32 = LANE_H - 34.0;

impl Timeline<'_> {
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
        let mut points = clip.visible_gain();
        let near = points.iter().position(|point| {
            let position = self.point_position(clip, lane, *point);
            (position.x - at.x).abs() <= 6.0 && (position.y - at.y).abs() <= 7.0
        });
        if button == mouse::Button::Right {
            let index = near?;
            if index == 0 || index + 1 == points.len() {
                points[index].level = 1.0;
            } else {
                points.remove(index);
            }
            return Some(canvas::Action::publish(Gesture::Gain(target, points)).and_capture());
        }
        let index = near.unwrap_or_else(|| {
            let source_us = clip
                .source_at(self.us(at.x))
                .clamp(clip.source_in_us, clip.source_in_us + clip.source_len());
            let index = points.partition_point(|point| point.source_us < source_us);
            if points[index].source_us != source_us {
                points.insert(
                    index,
                    GainPoint {
                        source_us,
                        level: 1.0,
                    },
                );
            }
            index
        });
        let mut drag = GainDrag {
            target,
            original_level: points[index].level,
            points,
            fading: false,
            index,
            lane,
        };
        if near.is_none() {
            self.move_point(clip, &mut drag, at);
        }
        state.gain = Some(drag);
        Some(canvas::Action::request_redraw().and_capture())
    }

    fn press_clip(&self, state: &mut State, at: Point) -> Option<canvas::Action<Gesture>> {
        let Some((lane, clip, grab)) = self.hit(at) else {
            return Some(canvas::Action::publish(Gesture::Background(self.us(at.x))).and_capture());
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
        });
        Some(canvas::Action::publish(Gesture::Select(clip)).and_capture())
    }

    fn point_position(&self, clip: &Clip, lane: usize, point: GainPoint) -> Point {
        Point::new(
            self.x(clip.timeline_at(point.source_us)),
            gain_top(lane) + (1.0 - point.level) * GAIN_HEIGHT,
        )
    }

    fn move_point(&self, clip: &Clip, drag: &mut GainDrag, at: Point) {
        let points = &mut drag.points;
        let last = points.len() - 1;
        let edge = points[drag.index];
        let distance = at.x - self.x(clip.timeline_at(edge.source_us));
        let pull_in = drag.index == 0 && distance > EDGE_PX;
        let pull_out = drag.index == last && distance < -EDGE_PX;
        if (pull_in || pull_out) && drag.original_level > 0.99 {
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
        points[index].level = (1.0 - (at.y - gain_top(drag.lane)) / GAIN_HEIGHT).clamp(0.0, 1.0);
    }

    fn draw_gain(&self, frame: &mut Frame, clip: &Clip, lane: usize, state: &State) {
        let active = self.drawing == Some(clip.id);
        let visible;
        let points = if let Some(drag) = state
            .gain
            .as_ref()
            .filter(|drag| drag.target.clip == clip.id)
        {
            &drag.points
        } else {
            visible = clip.visible_gain();
            &visible
        };
        let color = color!(0xff_d1_76);
        let positions = points
            .iter()
            .map(|point| self.point_position(clip, lane, *point));
        let path = Path::new(|builder| {
            for (index, position) in positions.clone().enumerate() {
                if index == 0 {
                    builder.move_to(position);
                } else {
                    builder.line_to(position);
                }
            }
        });
        frame.stroke(
            &path,
            Stroke::default()
                .with_color(color)
                .with_width(if active { 2.0 } else { 1.0 }),
        );
        if active {
            for position in positions {
                frame.fill(&Path::circle(position, 4.5), style::PANEL);
                frame.fill(&Path::circle(position, 3.0), color);
            }
        }
    }

    fn x(&self, us: Micros) -> f32 {
        us as f32 / 1e6 * self.px_per_s
    }

    fn us(&self, x: f32) -> Micros {
        (x.max(0.0) / self.px_per_s * 1e6) as Micros
    }

    pub fn width(&self) -> f32 {
        let seconds = (self.project.duration_us() as f32 / 1e6 + 30.0).max(90.0);
        seconds * self.px_per_s
    }

    pub fn height(&self) -> f32 {
        RULER_H + self.project.tracks.len() as f32 * LANE_H
    }

    fn lane_at(&self, y: f32) -> Option<usize> {
        let lane = ((y - RULER_H) / LANE_H).floor();
        (lane >= 0.0 && (lane as usize) < self.project.tracks.len()).then_some(lane as usize)
    }

    /// The clip under a point, and which part of it was grabbed.
    fn hit(&self, at: Point) -> Option<(usize, ClipRef, Grab)> {
        let lane = self.lane_at(at.y)?;
        let track = &self.project.tracks[lane];
        let drawing = track.clips.iter().find(|clip| {
            self.drawing == Some(clip.id)
                && at.y >= gain_top(lane) - 5.0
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
        let lane_bottom = RULER_H + (lane + 1) as f32 * LANE_H - 6.0;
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
    fn snap_points(&self, except: Uuid) -> Vec<Micros> {
        let mut points = vec![0, self.playhead];
        for track in &self.project.tracks {
            for clip in track.clips.iter().filter(|c| c.id != except) {
                points.extend([clip.start_us, clip.end_us()]);
            }
        }
        points
    }

    fn snap(&self, value: Micros, points: &[Micros]) -> Option<Micros> {
        let reach = self.us(SNAP_PX);
        points
            .iter()
            .copied()
            .filter(|p| p.abs_diff(value) <= reach)
            .min_by_key(|p| p.abs_diff(value))
    }

    fn proposed(&self, drag: &mut Drag, x: f32, y: f32) {
        let track = self.project.tracks.iter().find(|t| t.id == drag.clip.track);
        let Some(clip) = track.and_then(|t| t.clips.iter().find(|c| c.id == drag.clip.clip)) else {
            return;
        };
        let points = self.snap_points(clip.id);
        let pointer = self.us(x);
        let source_len = self
            .project
            .asset(clip.asset_id)
            .and_then(|a| a.duration_us);
        match drag.grab {
            Grab::Move { offset } => {
                let mut start = pointer.saturating_sub(offset);
                let len = clip.duration_us;
                if let Some(p) = self.snap(start, &points) {
                    start = p;
                } else if let Some(p) = self.snap(start + len, &points) {
                    start = p.saturating_sub(len);
                }
                drag.start = start;
                drag.end = start + len;
                let media = track.map(|t| t.kind.media());
                if let Some(lane) = self.lane_at(y)
                    && Some(self.project.tracks[lane].kind.media()) == media
                {
                    drag.lane = lane;
                }
            }
            Grab::Start => {
                let earliest = clip
                    .start_us
                    .saturating_sub(clip.unscaled(clip.source_in_us));
                let start = self.snap(pointer, &points).unwrap_or(pointer);
                drag.start = start.clamp(earliest, clip.end_us() - MIN_CLIP_US);
            }
            Grab::Camera { end, .. } => {
                let pointer = self.snap(pointer, &[self.playhead]).unwrap_or(pointer);
                if end {
                    drag.end = pointer.clamp(drag.start + MIN_CAMERA_US, clip.end_us());
                } else {
                    drag.start = pointer.clamp(clip.start_us, drag.end - MIN_CAMERA_US);
                }
            }
            Grab::End => {
                let latest = source_len.map_or(Micros::MAX, |len| {
                    clip.start_us + clip.unscaled(len.saturating_sub(clip.source_in_us))
                });
                let end = self.snap(pointer, &points).unwrap_or(pointer);
                drag.end = end.clamp(
                    clip.start_us + MIN_CLIP_US,
                    latest.max(clip.start_us + MIN_CLIP_US),
                );
            }
        }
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
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(
                button @ (mouse::Button::Left | mouse::Button::Right),
            )) => {
                let at = cursor.position_in(bounds)?;
                if self.drawing.is_some()
                    && self.hit(at).is_some_and(|(lane, target, _)| {
                        self.drawing == Some(target.clip) && at.y >= gain_top(lane) - 5.0
                    })
                {
                    return self.press_gain(state, at, *button);
                }
                if *button == mouse::Button::Right {
                    return None;
                }
                if at.y < RULER_H {
                    state.scrubbing = true;
                    return Some(
                        canvas::Action::publish(Gesture::Seek(self.us(at.x))).and_capture(),
                    );
                }
                self.press_clip(state, at)
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let at = cursor.position_from(bounds.position())?;
                if let Some(drag) = &mut state.gain {
                    let clip = self
                        .project
                        .tracks
                        .get(drag.lane)?
                        .clips
                        .iter()
                        .find(|clip| clip.id == drag.target.clip)?;
                    self.move_point(clip, drag, at);
                    return Some(canvas::Action::request_redraw().and_capture());
                }
                if state.scrubbing {
                    return Some(
                        canvas::Action::publish(Gesture::Seek(self.us(at.x))).and_capture(),
                    );
                }
                let mut drag = state.drag?;
                if !drag.moved && (at.x - drag.press_x).abs() < DRAG_PX {
                    return None;
                }
                drag.moved = true;
                self.proposed(&mut drag, at.x, at.y);
                state.drag = Some(drag);
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(drag) = state.gain.take() {
                    if self.drawing != Some(drag.target.clip) {
                        return None;
                    }
                    return Some(
                        canvas::Action::publish(Gesture::Gain(drag.target, drag.points))
                            .and_capture(),
                    );
                }
                state.scrubbing = false;
                let drag = state.drag.take()?;
                if !drag.moved {
                    return matches!(drag.grab, Grab::Move { .. }).then(|| {
                        canvas::Action::publish(Gesture::Seek(self.us(drag.press_x))).and_capture()
                    });
                }
                let event = match drag.grab {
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
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let width = bounds.width;
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), style::PANEL);

        for lane in 0..self.project.tracks.len() {
            let y = RULER_H + lane as f32 * LANE_H;
            frame.fill_rectangle(
                Point::new(0.0, y + LANE_H - 1.0),
                Size::new(width, 1.0),
                style::LINE,
            );
        }
        self.draw_ruler(&mut frame, width);

        for (lane, track) in self.project.tracks.iter().enumerate() {
            for clip in &track.clips {
                let dragged = state.drag.filter(|d| d.moved && d.clip.clip == clip.id);
                let camera = dragged.and_then(|d| match d.grab {
                    Grab::Camera { index, .. } => Some((index, d.start, d.end)),
                    _ => None,
                });
                let (start, end, lane) = dragged
                    .filter(|_| camera.is_none())
                    .map_or((clip.start_us, clip.end_us(), lane), |d| {
                        (d.start, d.end, d.lane)
                    });
                let selected = self.selected.is_some_and(|s| s.clip == clip.id);
                self.draw_clip(&mut frame, track.kind, clip, (start, end), lane, selected);
                if selected
                    && dragged.is_none()
                    && (self.drawing == Some(clip.id)
                        || !clip.automation.is_empty()
                        || clip.fade_in_us + clip.fade_out_us > 0)
                {
                    self.draw_gain(&mut frame, clip, lane, state);
                }
                if !clip.camera.is_empty() {
                    let shift = i128::from(start) - i128::from(clip.start_us);
                    self.draw_camera(&mut frame, clip, lane, shift, camera);
                }
            }
        }

        self.draw_marks(&mut frame, bounds.height);
        let x = self.x(self.playhead);
        frame.fill_rectangle(
            Point::new(x - 1.0, 0.0),
            Size::new(2.0, bounds.height),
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
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some_and(|d| d.moved) {
            return mouse::Interaction::Grabbing;
        }
        let Some(at) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        match self.hit(at) {
            Some((lane, target, _))
                if self.drawing == Some(target.clip) && at.y >= gain_top(lane) - 5.0 =>
            {
                mouse::Interaction::Crosshair
            }
            Some((_, _, Grab::Start | Grab::End)) => mouse::Interaction::ResizingHorizontally,
            Some(_) => mouse::Interaction::Grab,
            None if at.y < RULER_H => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }
}

impl Timeline<'_> {
    fn draw_marks(&self, frame: &mut Frame, height: f32) {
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
        let step = [1, 2, 5, 10, 15, 30, 60, 120, 300]
            .into_iter()
            .find(|s| *s as f32 * self.px_per_s >= 70.0)
            .unwrap_or(600);
        let minor = if step >= 5 { step / 5 } else { 1 };
        let seconds = (width / self.px_per_s) as u64;
        for s in (0..=seconds).step_by(minor as usize) {
            let x = s as f32 * self.px_per_s;
            let major = s % step == 0;
            let h = if major { 10.0 } else { 5.0 };
            frame.fill_rectangle(Point::new(x, RULER_H - h), Size::new(1.0, h), style::LINE);
            if major {
                frame.fill_text(Text {
                    content: format!("{}:{:02}", s / 60, s % 60),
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
        let bottom = RULER_H + (lane + 1) as f32 * LANE_H - 8.0;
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
        let height = LANE_H - 12.0;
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
                self.px_per_s,
                (0.0, f32::MAX),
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

    fn draw_clip(
        &self,
        frame: &mut Frame,
        kind: TrackKind,
        clip: &cueframe_core::Clip,
        (start, end): (Micros, Micros),
        lane: usize,
        selected: bool,
    ) {
        let top = RULER_H + lane as f32 * LANE_H + 6.0;
        let height = LANE_H - 12.0;
        let left = self.x(start);
        let size = Size::new((self.x(end) - left).max(2.0), height);
        let base = clip.color.map_or(
            match kind {
                TrackKind::Video => color!(0x33_44_56),
                TrackKind::Narration => color!(0x15_5c_51),
                TrackKind::Music => color!(0x1d_4a_57),
                TrackKind::Recording => color!(0x43_3a_66),
            },
            style::clip_color,
        );
        let shape = Path::rounded_rectangle(Point::new(left, top), size, 6.0.into());
        frame.fill(&shape, base);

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
            let mid = top + height / 2.0 + 6.0;
            let reach = (height - 20.0) / 2.0;
            let wave = Color {
                a: 0.75,
                ..speaker_color(self.project, clip.speaker_id).unwrap_or(style::ACCENT)
            };
            let mut x = 1.0;
            while x < size.width - 1.0 {
                let source = source_in + clip.scaled(self.us(x));
                let index = (source / 10_000) as usize;
                let peak = peaks.get(index).copied().unwrap_or(0.0).min(1.0);
                let h = (peak * reach).max(0.5);
                frame.fill_rectangle(Point::new(left + x, mid - h), Size::new(1.0, h * 2.0), wave);
                x += 2.0;
            }
        }

        let name = match (&clip.performance, asset) {
            _ if clip.label.is_some() => clip.label.clone().unwrap_or_default(),
            (Some(performance), _) => performance.plain_text(),
            (None, Some(asset)) => asset.name.clone(),
            (None, None) => "Missing media".into(),
        };
        frame.fill_text(Text {
            content: if let Some(state) = clip.turn_id.and_then(|id| self.dialogue.label(id)) {
                format!("{state} · {name}")
            } else {
                name.lines().next().unwrap_or_default().to_owned()
            },
            position: Point::new(left + 8.0, top + 4.0),
            color: style::TEXT,
            size: 12.0.into(),
            max_width: (size.width - 12.0).max(0.0),
            ..Text::default()
        });
        if selected {
            frame.stroke(
                &shape,
                Stroke::default().with_width(2.0).with_color(style::ACCENT),
            );
        }
    }
}

#[test]
fn pulling_either_handle_inward_draws_a_fade_even_with_vertical_drift() {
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
        dialogue: &crate::dialogue::Queue::default(),
        project: &project,
        audio: &Audio::default(),
        cached_peaks: &std::collections::HashMap::new(),
        thumbs: &crate::thumbs::Thumbs::default(),
        videos: &std::collections::HashMap::new(),
        px_per_s: 100.0,
        playhead: 0,
        selected: Some(ClipRef { track, clip: id }),
        drawing: Some(id),
        marks: (None, None),
    };
    let clip = &project.tracks[1].clips[0];
    for (start, end, edge) in [(0.0, 50.0, 0), (200.0, 150.0, 2)] {
        let mut state = State::default();
        let top = gain_top(1);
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
}

//! Choosing several clips and dragging them together.

use super::{Drag, Gesture, Grab, State, Timeline};
use crate::style;
use crate::timeline::ClipRef;
use cueframe_core::{ClipMove, Micros};
use iced::widget::canvas::{self, Frame, Path, Stroke};
use iced::{Color, Point, Size};
use uuid::Uuid;

/// A rectangle drawn from an empty part of a lane. Its corners are kept as times, so it holds
/// its place while the timeline scrolls or zooms.
pub(super) struct Marquee {
    pub anchor_us: Micros,
    to_us: Micros,
    from: Point,
    y: f32,
    pub moved: bool,
}

impl Marquee {
    pub fn from(at_us: Micros, at: Point) -> Self {
        Self {
            anchor_us: at_us,
            to_us: at_us,
            from: at,
            y: at.y,
            moved: false,
        }
    }

    pub fn reach(&mut self, at_us: Micros, at: Point) {
        self.to_us = at_us;
        self.y = at.y;
        self.moved |= self.from.distance(at) >= super::DRAG_PX;
    }

    fn times(&self) -> (Micros, Micros) {
        (
            self.anchor_us.min(self.to_us),
            self.anchor_us.max(self.to_us),
        )
    }

    fn rows(&self) -> (f32, f32) {
        (self.from.y.min(self.y), self.from.y.max(self.y))
    }
}

impl Timeline<'_> {
    pub(super) fn grouped(&self, clip: Uuid) -> bool {
        self.group.iter().any(|at| at.clip == clip)
    }

    pub(super) fn chosen(&self, clip: Uuid) -> bool {
        self.selected.is_some_and(|at| at.clip == clip) || self.grouped(clip)
    }

    /// Every clip that moves when this one is dragged: the others chosen with it, and whatever
    /// is linked to any of them.
    pub(super) fn moving(&self, clip: Uuid) -> Vec<Uuid> {
        let mut ids = if self.grouped(clip) {
            self.group.iter().map(|at| at.clip).collect()
        } else {
            vec![clip]
        };
        let clips = || self.project.tracks.iter().flat_map(|track| &track.clips);
        let links: Vec<Uuid> = clips()
            .filter(|clip| ids.contains(&clip.id))
            .filter_map(|clip| clip.link)
            .collect();
        for clip in clips() {
            if clip.link.is_some_and(|link| links.contains(&link)) && !ids.contains(&clip.id) {
                ids.push(clip.id);
            }
        }
        ids
    }

    /// How far a drag has moved its clip, and the lanes it went between.
    fn travel(&self, drag: &Drag) -> Option<(i64, usize)> {
        let home = self
            .project
            .tracks
            .iter()
            .position(|track| track.id == drag.clip.track)?;
        let mut clips = self.project.tracks[home].clips.iter();
        let clip = clips.find(|clip| clip.id == drag.clip.clip)?;
        let by = i64::try_from(i128::from(drag.start) - i128::from(clip.start_us)).ok()?;
        Some((by, home))
    }

    /// The lane a clip goes to: those chosen on the dragged clip's lane follow it to another.
    fn landing(&self, drag: &Drag, home: usize, lane: usize, clip: Uuid) -> usize {
        let chosen = clip == drag.clip.clip || self.grouped(clip);
        if lane == home && chosen {
            drag.lane
        } else {
            lane
        }
    }

    /// Where each clip being moved would land: its ID, start and lane.
    pub(super) fn shifting(&self, state: &State) -> Vec<(Uuid, Micros, usize)> {
        let Some(drag) = state
            .drag
            .filter(|drag| drag.moved && matches!(drag.grab, Grab::Move { .. }))
        else {
            return Vec::new();
        };
        let Some((by, home)) = self.travel(&drag) else {
            return Vec::new();
        };
        let ids = self.moving(drag.clip.clip);
        let mut places = Vec::new();
        for (lane, track) in self.project.tracks.iter().enumerate() {
            for clip in track.clips.iter().filter(|clip| ids.contains(&clip.id)) {
                let start = clip.start_us.saturating_add_signed(by);
                places.push((clip.id, start, self.landing(&drag, home, lane, clip.id)));
            }
        }
        places
    }

    /// The edit a finished drag of several clips, or a copy, makes.
    pub(super) fn shifted(&self, drag: &Drag, copy: bool) -> Option<canvas::Action<Gesture>> {
        let (by_us, home) = self.travel(drag)?;
        if by_us == 0 && drag.lane == home {
            return Some(canvas::Action::request_redraw().and_capture());
        }
        let one = [drag.clip];
        let chosen = if self.grouped(drag.clip.clip) {
            self.group
        } else {
            &one[..]
        };
        let clips = chosen
            .iter()
            .filter_map(|at| {
                let lane = self
                    .project
                    .tracks
                    .iter()
                    .position(|track| track.id == at.track)?;
                Some(ClipMove {
                    track: at.track,
                    clip: at.clip,
                    to: self.project.tracks[self.landing(drag, home, lane, at.clip)].id,
                })
            })
            .collect();
        let gesture = Gesture::Shift { clips, by_us, copy };
        Some(canvas::Action::publish(gesture).and_capture())
    }

    /// The clips a rectangle touches.
    pub(super) fn touched(&self, marquee: &Marquee) -> Vec<ClipRef> {
        let ((start, end), (top, bottom)) = (marquee.times(), marquee.rows());
        let mut found = Vec::new();
        for (lane, track) in self.project.tracks.iter().enumerate() {
            if self.lane_top(lane) > bottom || self.lane_top(lane + 1) < top {
                continue;
            }
            for clip in &track.clips {
                if clip.start_us <= end && start <= clip.end_us() {
                    found.push(ClipRef {
                        track: track.id,
                        clip: clip.id,
                    });
                }
            }
        }
        found
    }

    pub(super) fn draw_shifting(&self, frame: &mut Frame, state: &State) {
        let places = self.shifting(state);
        for track in &self.project.tracks {
            for clip in &track.clips {
                let Some((_, start, lane)) = places.iter().find(|(id, ..)| *id == clip.id) else {
                    continue;
                };
                let span = (*start, *start + clip.duration_us);
                self.draw_clip(frame, track.kind, clip, span, *lane, true);
                if !clip.camera.is_empty() {
                    let shift = i128::from(*start) - i128::from(clip.start_us);
                    self.draw_camera(frame, clip, *lane, shift, None);
                }
            }
        }
    }

    pub(super) fn draw_marquee(&self, frame: &mut Frame, marquee: &Marquee) {
        let ((start, end), (top, bottom)) = (marquee.times(), marquee.rows());
        let (left, right) = (self.x(start), self.x(end));
        let area = Path::rectangle(Point::new(left, top), Size::new(right - left, bottom - top));
        frame.fill(
            &area,
            Color {
                a: 0.12,
                ..style::ACCENT
            },
        );
        frame.stroke(&area, Stroke::default().with_color(style::ACCENT));
    }
}

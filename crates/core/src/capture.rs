//! Cursor and click events recorded with a window capture, and where they land in the edit.
//!
//! Events are stored per recording, beside its media file, in recording time and as fractions of
//! the recorded frame (from its upper left), so trims, speed changes, moves, scaling and crops of
//! the clip never need them rewritten: [`CaptureEvents::on_timeline`] maps them through the clip.
//! Only the pointer is recorded. Keys and typed text never are, and events outside the recorded
//! window are dropped by the recorder.
use serde::{Deserialize, Serialize};

use crate::reframe::Placed;
use crate::{Clip, EditError, Micros, invalid};

/// Version of the events file.
pub const EVENTS_VERSION: u32 = 1;
/// The most events one answer holds.
pub const MAX_EVENTS: usize = 2_000;

/// One pointer sample or click: recording time, and position as fractions of the frame.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub t_us: Micros,
    pub x: f64,
    pub y: f64,
}

/// Everything recorded alongside one capture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureEvents {
    pub version: u32,
    /// The recorded frame in pixels.
    pub frame: [u32; 2],
    /// Signals this recording does not have, by name ("keys" always).
    pub unavailable: Vec<String>,
    /// Pointer positions while the pointer was over the window, when it moved.
    pub cursor: Vec<Point>,
    /// Primary-button presses over the window.
    pub clicks: Vec<Point>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cursor,
    Click,
}

/// An event where the edit plays it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PlacedEvent {
    pub kind: Kind,
    /// Timeline time.
    pub at_us: Micros,
    /// Fractions of the recorded frame.
    pub source: [f64; 2],
    /// Fractions of the canvas, or none where the clip's crop or the canvas edge hides it.
    pub canvas: Option<[f64; 2]>,
}

impl CaptureEvents {
    /// Reads and checks an events file; a newer version is refused rather than misread.
    pub fn from_json(bytes: &[u8]) -> Result<Self, EditError> {
        let events: Self = serde_json::from_slice(bytes).map_err(|e| {
            EditError::Invalid(format!("The capture events could not be read: {e}"))
        })?;
        if events.version > EVENTS_VERSION {
            return invalid("These capture events come from a newer Cueframe Studio.");
        }
        let inside = |p: &Point| (0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y);
        if events.frame.contains(&0) || !events.cursor.iter().chain(&events.clicks).all(inside) {
            return invalid("The capture events are out of range.");
        }
        Ok(events)
    }

    /// Events `clip` plays between timeline `start_us` and `end_us`, in time order, at most
    /// `limit` of them, and whether more were left out. `canvas` is the project's canvas size.
    pub fn on_timeline(
        &self,
        clip: &Clip,
        canvas: (u32, u32),
        start_us: Micros,
        end_us: Micros,
        limit: usize,
    ) -> (Vec<PlacedEvent>, bool) {
        let placed = Placed::new(canvas, (self.frame[0], self.frame[1]), &clip.picture);
        let crop = clip.picture.crop;
        let (from, to) = (clip.source_in_us, clip.source_in_us + clip.source_len());
        let mut found: Vec<PlacedEvent> =
            [(Kind::Cursor, &self.cursor), (Kind::Click, &self.clicks)]
                .into_iter()
                .flat_map(|(kind, points)| points.iter().map(move |p| (kind, p)))
                .filter(|(_, p)| (from..to).contains(&p.t_us))
                .map(|(kind, p)| {
                    let shown = p.x >= crop.left
                        && p.x <= 1.0 - crop.right
                        && p.y >= crop.top
                        && p.y <= 1.0 - crop.bottom;
                    let (cx, cy) = placed.to_canvas((p.x, p.y));
                    let on_canvas = (0.0..=1.0).contains(&cx) && (0.0..=1.0).contains(&cy);
                    PlacedEvent {
                        kind,
                        at_us: clip.timeline_at(p.t_us),
                        source: [p.x, p.y],
                        canvas: (shown && on_canvas).then_some([cx, cy]),
                    }
                })
                .filter(|e| (start_us..end_us).contains(&e.at_us))
                .collect();
        found.sort_by_key(|e| (e.at_us, e.kind == Kind::Cursor));
        let more = found.len() > limit;
        found.truncate(limit);
        (found, more)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{Crop, Picture};

    const S: Micros = 1_000_000;

    fn events() -> CaptureEvents {
        CaptureEvents {
            version: 1,
            frame: [1600, 900],
            unavailable: vec!["keys".into()],
            cursor: (0..10)
                .map(|i| Point {
                    t_us: i * S,
                    x: 0.1 * i as f64,
                    y: 0.5,
                })
                .collect(),
            clicks: vec![Point {
                t_us: 4 * S,
                x: 0.25,
                y: 0.75,
            }],
        }
    }

    #[test]
    fn trims_speed_and_placement_keep_events_on_what_they_point_at() {
        let events = events();
        // Source 2–8 s played at 2× from timeline 10 s: 3 s on the timeline.
        let mut clip = Clip::new(uuid::Uuid::new_v4(), 10 * S, 2 * S, 3 * S);
        clip.speed = 2.0;
        let (all, more) = events.on_timeline(&clip, (1920, 1080), 0, 100 * S, MAX_EVENTS);
        assert!(!more);
        let times: Vec<_> = all.iter().map(|e| (e.kind, e.at_us)).collect();
        assert_eq!(
            times[0],
            (Kind::Cursor, 10 * S),
            "source 2 s plays at the clip start"
        );
        let click = all.iter().find(|e| e.kind == Kind::Click).unwrap();
        assert_eq!(click.at_us, 11 * S, "source 4 s, 2 s in at 2×");
        // 16:9 into 16:9 fills the canvas, so frame and canvas fractions agree.
        assert_eq!(click.canvas, Some([0.25, 0.75]));
        assert_eq!(
            all.len(),
            7,
            "cursor at 2..7 s and the click; 8 s is past the out-point"
        );

        // Half size in the top-left quarter: the click lands a quarter as far in.
        clip.picture = Picture {
            x: -0.25,
            y: -0.25,
            scale: 0.5,
            crop: Crop::default(),
        };
        let (moved, _) = events.on_timeline(&clip, (1920, 1080), 0, 100 * S, MAX_EVENTS);
        let click = moved
            .iter()
            .find(|e| e.kind == Kind::Click)
            .unwrap()
            .canvas
            .unwrap();
        assert!(
            (click[0] - 0.125).abs() < 1e-9 && (click[1] - 0.375).abs() < 1e-9,
            "{click:?}"
        );

        // A crop hiding the left third hides the click there but keeps its timing and source.
        clip.picture = Picture {
            crop: Crop {
                left: 0.3,
                ..Crop::default()
            },
            ..Picture::default()
        };
        let (cropped, _) = events.on_timeline(&clip, (1920, 1080), 0, 100 * S, MAX_EVENTS);
        let click = cropped.iter().find(|e| e.kind == Kind::Click).unwrap();
        assert_eq!((click.canvas, click.source), (None, [0.25, 0.75]));

        // A portrait canvas letterboxes the frame: the click moves into the middle band.
        clip.picture = Picture::default();
        let (portrait, _) = events.on_timeline(&clip, (1080, 1920), 0, 100 * S, MAX_EVENTS);
        let click = portrait
            .iter()
            .find(|e| e.kind == Kind::Click)
            .unwrap()
            .canvas
            .unwrap();
        assert!((click[1] - (0.5 + 0.25 * 1080.0 * 9.0 / 16.0 / 1920.0)).abs() < 1e-9);

        // A bounded range and a limit.
        let (window, more) = events.on_timeline(&clip, (1920, 1080), 11 * S, 12 * S, 1);
        assert_eq!((window.len(), more), (1, true));
        assert_eq!(
            (window[0].kind, window[0].at_us),
            (Kind::Click, 11 * S),
            "clicks first"
        );
    }

    #[test]
    fn newer_or_out_of_range_events_are_refused() {
        let mut events = events();
        assert_eq!(
            CaptureEvents::from_json(&serde_json::to_vec(&events).unwrap()).unwrap(),
            events
        );
        events.version = EVENTS_VERSION + 1;
        assert!(CaptureEvents::from_json(&serde_json::to_vec(&events).unwrap()).is_err());
        events.version = 1;
        events.clicks[0].x = 1.5;
        assert!(CaptureEvents::from_json(&serde_json::to_vec(&events).unwrap()).is_err());
        assert!(CaptureEvents::from_json(b"{\"version\":1,\"keys\":[]}").is_err());
    }
}

//! Video thumbnails for timeline clips. Each is one decoded frame, keyed by the asset and the
//! frame's presentation time, so a trimmed in-point or a replaced source asks for different
//! frames and never reuses a stale picture. Decoding runs one at a time off the UI thread and the
//! cache holds at most [`CAPACITY`] pictures, dropping the least recently used.

use crate::video::VideoInfo;
use cueframe_core::{Micros, Project, TrackKind};
use iced::widget::image::Handle;
use std::collections::HashMap;
use uuid::Uuid;

/// About 23 MB of 160 × 90 pictures.
pub const CAPACITY: usize = 400;
/// Decoded width in pixels.
pub const WIDTH: u32 = 160;
/// Space each thumbnail takes on a clip, in timeline pixels.
pub const SLOT_PX: f32 = 80.0;

pub type Key = (Uuid, Micros);

#[derive(Default)]
pub struct Thumbs {
    pictures: HashMap<Key, (Handle, u64)>,
    clock: u64,
    /// Frames that could not be decoded; never asked for again.
    failed: std::collections::HashSet<Key>,
    /// The one decode in flight.
    pub decoding: Option<Key>,
}

impl Thumbs {
    /// The picture for this key.
    pub fn get(&self, key: Key) -> Option<&Handle> {
        self.pictures.get(&key).map(|(handle, _)| handle)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.pictures.len()
    }

    pub fn touch(&mut self, keys: &[Key]) {
        for key in keys {
            self.clock += 1;
            if let Some((_, used)) = self.pictures.get_mut(key) {
                *used = self.clock;
            }
        }
    }

    pub fn insert(&mut self, key: Key, handle: Handle) {
        self.clock += 1;
        self.pictures.insert(key, (handle, self.clock));
        while self.pictures.len() > CAPACITY {
            let oldest = self
                .pictures
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                self.pictures.remove(&oldest);
            }
        }
    }

    pub fn fail(&mut self, key: Key) {
        self.failed.insert(key);
    }

    /// Forgets one asset's pictures and failures, so they are read again.
    pub fn forget(&mut self, asset: Uuid) {
        self.pictures.retain(|(id, _), _| *id != asset);
        self.failed.retain(|(id, _)| *id != asset);
    }

    /// Forgets pictures of assets the project no longer has.
    pub fn retain_assets(&mut self, project: &Project) {
        self.pictures
            .retain(|(asset, _), _| project.asset(*asset).is_some());
    }

    /// The first wanted picture that is neither cached nor decoding.
    pub fn missing(&self, wanted: &[Key]) -> Option<Key> {
        wanted
            .iter()
            .find(|key| !self.pictures.contains_key(key) && !self.failed.contains(key))
            .copied()
    }
}

/// Where thumbnails go on one clip: offsets in pixels from the clip's left edge and the source
/// time each shows. The first is always the clip's source in-point. Only slots that overlap the
/// visible pixel range `view` (in timeline pixels) are returned.
pub fn slots(
    start_us: Micros,
    end_us: Micros,
    source_in_us: Micros,
    speed: f64,
    px_per_s: f32,
    view: (f32, f32),
) -> Vec<(f32, Micros)> {
    let left = start_us as f32 / 1e6 * px_per_s;
    let width = (end_us - start_us) as f32 / 1e6 * px_per_s;
    let count = (width / SLOT_PX).ceil().max(1.0) as usize;
    (0..count)
        .map(|i| i as f32 * SLOT_PX)
        .filter(|offset| left + offset + SLOT_PX >= view.0 && left + offset <= view.1)
        .map(|offset| {
            let into = (f64::from(offset) / f64::from(px_per_s) * 1e6) as Micros;
            let into = into.min(end_us - start_us - 1);
            (
                offset,
                source_in_us + (into as f64 * speed).round() as Micros,
            )
        })
        .collect()
}

/// Every thumbnail the visible timeline wants, as (asset, frame presentation time).
pub fn wanted(
    project: &Project,
    videos: &HashMap<Uuid, std::sync::Arc<VideoInfo>>,
    px_per_s: f32,
    view: (f32, f32),
) -> Vec<Key> {
    let mut keys = Vec::new();
    for clip in project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video)
        .flat_map(|t| &t.clips)
    {
        let Some(info) = videos.get(&clip.asset_id) else {
            continue;
        };
        for (_, source) in slots(
            clip.start_us,
            clip.end_us(),
            clip.source_in_us,
            clip.speed,
            px_per_s,
            view,
        ) {
            let pts = info.frames[info.frame_index(source).unwrap_or(0)];
            let key = (clip.asset_id, pts);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_thumbnail_shows_the_in_point_and_only_visible_slots_are_sampled() {
        let s = 1_000_000;
        // 4 s at 40 px/s is 160 px: two slots.
        let all = slots(10 * s, 14 * s, 0, 1.0, 40.0, (0.0, 10_000.0));
        assert_eq!(all, vec![(0.0, 0), (80.0, 2 * s)]);
        // Trimming the start moves the in-point, and the first slot follows it.
        let trimmed = slots(11 * s, 14 * s, s, 1.0, 40.0, (0.0, 10_000.0));
        assert_eq!(trimmed[0], (0.0, s));
        // Off screen, nothing is wanted.
        assert_eq!(slots(10 * s, 14 * s, 0, 1.0, 40.0, (0.0, 300.0)), vec![]);
        // A long clip zoomed in only samples what shows.
        let long = slots(0, 600 * s, 0, 1.0, 400.0, (1_000.0, 2_000.0));
        assert!(long.len() <= 14, "{}", long.len());
    }

    #[test]
    fn the_cache_stays_bounded_and_forgets_removed_assets() {
        let mut thumbs = Thumbs::default();
        let asset = Uuid::new_v4();
        let picture = || Handle::from_rgba(1, 1, vec![0, 0, 0, 255]);
        for pts in 0..(CAPACITY as u64 + 50) {
            thumbs.insert((asset, pts), picture());
        }
        assert_eq!(thumbs.len(), CAPACITY);
        assert!(thumbs.get((asset, 0)).is_none(), "oldest dropped first");
        thumbs.touch(&[(asset, 50)]);
        thumbs.insert((asset, 9_999), picture());
        assert!(thumbs.get((asset, 50)).is_some(), "recently used kept");
        thumbs.retain_assets(&Project::new("Empty"));
        assert_eq!(thumbs.len(), 0);
        assert_eq!(thumbs.missing(&[(asset, 1)]), Some((asset, 1)));
    }
}

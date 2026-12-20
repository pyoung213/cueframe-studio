//! How tall each track is drawn. A preference of this computer, kept beside the panel widths, not
//! part of the project.

use crate::Message;
use crate::timeline::LANE_H;
use iced::widget::{Space, mouse_area};
use iced::{Element, Length, mouse};
use std::collections::HashMap;
use std::path::Path;
use uuid::Uuid;

const TALLEST: f32 = 260.0;
const FILE: &str = ".lanes.json";

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Heights(HashMap<Uuid, f32>);

impl Heights {
    pub fn read(root: &Path) -> Self {
        std::fs::read(root.join(FILE))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        std::fs::write(root.join(FILE), serde_json::to_vec(self)?)
    }

    pub fn of(&self, track: Uuid) -> f32 {
        let height = self.0.get(&track).copied().unwrap_or(LANE_H);
        if height.is_finite() {
            height.clamp(LANE_H, TALLEST)
        } else {
            LANE_H
        }
    }

    pub fn set(&mut self, track: Uuid, height: f32) {
        self.0.insert(track, height.clamp(LANE_H, TALLEST).round());
    }

    pub fn reset(&mut self, track: Uuid) {
        self.0.remove(&track);
    }
}

/// A divider being dragged: the track above it, its height at the start, and where the pointer
/// was first seen.
#[derive(Clone, Copy, Debug)]
pub struct Resize {
    pub track: Uuid,
    pub height: f32,
    pub from: Option<f32>,
}

#[derive(Clone, Copy, Debug)]
pub enum Change {
    Start(Uuid),
    Reset(Uuid),
}

/// The strip under a track's header that resizes it. Double-click puts it back.
pub fn divider<'a>(track: Uuid) -> Element<'a, Message> {
    mouse_area(Space::new().width(Length::Fill).height(6))
        .interaction(mouse::Interaction::ResizingVertically)
        .on_press(Message::Lane(Change::Start(track)))
        .on_double_click(Message::Lane(Change::Reset(track)))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights_return_after_a_restart_within_usable_limits() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut heights = Heights::read(&root);
        heights.set(a, 150.0);
        heights.set(b, -20.0);
        heights.save(&root).unwrap();
        let read = Heights::read(&root);
        assert_eq!([read.of(a), read.of(b)], [150.0, LANE_H]);
        std::fs::remove_dir_all(root).unwrap();
    }
}

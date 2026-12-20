//! Which side panels fit beside the canvas. The canvas keeps at least [`MIN_CANVAS`]; secondary
//! panels collapse before it shrinks further: the story panel first, then the inspector. An open
//! drawer (Media or Narration) takes the story panel's place, since the person asked for
//! it; each drawer has the width its content needs.

/// The smallest window Studio supports; every control stays reachable from here up.
pub const SMALLEST: iced::Size = iced::Size::new(900.0, 650.0);

pub const MEDIA: f32 = 460.0;

pub const NARRATION: f32 = 720.0;
pub const STORY: f32 = 300.0;
pub const INSPECTOR: f32 = 380.0;
pub const MIN_CANVAS: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panels {
    pub story: bool,
    pub inspector: bool,
}

pub fn panels(
    inspecting: bool,
    width: f32,
    story_open: bool,
    drawer: Option<f32>,
    sizes: Widths,
) -> Panels {
    let drawer_open = drawer.is_some();
    let left = drawer.map_or(0., |width| width + DIVIDER);
    let right = sizes.width(Side::Inspector, width) + DIVIDER;
    let inspector = inspecting && width - left >= right + MIN_CANVAS;
    let room = width - left - if inspector { right } else { 0.0 };
    Panels {
        story: story_open
            && !drawer_open
            && room - sizes.width(Side::Story, width) - DIVIDER >= MIN_CANVAS,
        inspector,
    }
}

pub fn show_clip(
    kind: cueframe_core::TrackKind,
    width: f32,
    requested: Option<bool>,
    drawing: bool,
) -> bool {
    use cueframe_core::TrackKind;
    match kind {
        TrackKind::Video => true,
        TrackKind::Music => !drawing && requested.unwrap_or(false),
        TrackKind::Recording | TrackKind::Narration => {
            !drawing && requested.unwrap_or(width >= INSPECTOR + MIN_CANVAS)
        }
    }
}

use crate::{Message, style};
use iced::widget::{Space, container, mouse_area};
use iced::{Element, Length, mouse};

const DIVIDER: f32 = 6.;
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub enum Side {
    Story,
    Media,
    Narration,
    Inspector,
}
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct Widths {
    story: Option<f32>,
    media: Option<f32>,
    narration: Option<f32>,
    inspector: Option<f32>,
}
impl Side {
    fn range(self) -> (f32, f32, f32) {
        match self {
            Self::Story => (260., STORY, 480.),
            Self::Media => (360., MEDIA, 660.),
            Self::Narration => (380., 420., 820.),
            Self::Inspector => (360., INSPECTOR, 580.),
        }
    }
    pub fn divider(self) -> Element<'static, Message> {
        let rail = container(Space::new())
            .width(DIVIDER)
            .height(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(style::LINE.into()),
                ..iced::widget::container::Style::default()
            });
        mouse_area(rail)
            .interaction(mouse::Interaction::ResizingHorizontally)
            .on_press(Message::ResizeStart(self))
            .on_double_click(Message::ResetPanel(self))
            .into()
    }
}

impl Widths {
    pub fn read(root: &std::path::Path) -> Self {
        std::fs::read(root.join(".panels.json"))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }
    pub fn save(self, root: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        std::fs::write(root.join(".panels.json"), serde_json::to_vec(&self)?)
    }
    pub fn set(&mut self, side: Side, value: Option<f32>) {
        let (min, _, max) = side.range();
        let field = match side {
            Side::Story => &mut self.story,
            Side::Media => &mut self.media,
            Side::Narration => &mut self.narration,
            Side::Inspector => &mut self.inspector,
        };
        *field = value.map(|width| width.clamp(min, max));
    }
    pub fn width(self, side: Side, window: f32) -> f32 {
        let (min, default, max) = side.range();
        let saved = match side {
            Side::Story => self.story,
            Side::Media => self.media,
            Side::Narration => self.narration,
            Side::Inspector => self.inspector,
        };
        saved
            .unwrap_or(default)
            .clamp(min, max)
            .min((window - MIN_CANVAS - DIVIDER).max(min))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_editing_keeps_the_waveform_available() {
        use cueframe_core::TrackKind::{Music, Narration, Recording, Video};
        assert!(show_clip(Narration, 1280.0, None, false));
        assert!(!show_clip(Music, 1280.0, None, false));
        assert!(show_clip(Video, 1280.0, None, false));
        for kind in [Narration, Recording, Music] {
            assert!(!show_clip(kind, 640.0, None, false));
            assert!(show_clip(kind, 640.0, Some(true), false));
            assert!(!show_clip(kind, 1280.0, Some(true), true));
            assert!(!show_clip(kind, 1280.0, Some(false), false));
        }
    }

    fn panels(inspecting: bool, width: f32, story: bool, drawer: Option<f32>) -> Panels {
        super::panels(inspecting, width, story, drawer, Widths::default())
    }

    #[test]
    fn width_restore_and_reset() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let mut sizes = Widths::default();
        sizes.set(Side::Narration, Some(790.));
        sizes.save(&root).unwrap();
        let mut sizes = Widths::read(&root);
        assert!(sizes.width(Side::Narration, 900.) < 420.);
        assert_eq!(sizes.width(Side::Narration, 1440.), 790.);
        sizes.set(Side::Narration, None);
        assert_eq!(sizes, Widths::default());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn shown(story: bool, inspector: bool) -> Panels {
        Panels { story, inspector }
    }

    #[test]
    fn side_panels_collapse_before_the_canvas_shrinks() {
        assert_eq!(panels(true, 1440.0, true, None), shown(true, true));
        assert_eq!(panels(true, 1000.0, true, None), shown(false, true));
        assert_eq!(panels(true, 600.0, true, None), shown(false, false));
        assert!(
            !panels(true, 1440.0, false, None).story,
            "hidden by the person"
        );
        // A drawer replaces the story panel and may push the inspector out.
        assert_eq!(panels(true, 1440.0, true, Some(MEDIA)), shown(false, true));
        assert_eq!(panels(true, 1050.0, true, Some(MEDIA)), shown(false, false));
        assert!(!panels(false, 1440.0, true, None).inspector);
        assert!(panels(false, 1000.0, true, None).story);
    }
}

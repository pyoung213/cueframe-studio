//! Which side panels fit beside the canvas. The canvas keeps at least [`MIN_CANVAS`]; secondary
//! panels collapse before it shrinks further: the story panel first, then the inspector. An open
//! drawer (Media or Narration) takes the story panel's place, since the person asked for
//! it; each drawer has the width its content needs.

/// The smallest window Studio supports; every control stays reachable from here up.
pub const SMALLEST: iced::Size = iced::Size::new(900.0, 650.0);

pub const MEDIA: f32 = 460.0;

pub const NARRATION: f32 = 720.0;
pub fn narration_width(window: f32) -> f32 {
    if window >= NARRATION + MIN_CANVAS {
        NARRATION
    } else {
        window.min(400.0)
    }
}

pub const STORY: f32 = 300.0;
pub const INSPECTOR: f32 = 380.0;
pub const MIN_CANVAS: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panels {
    pub story: bool,
    pub inspector: bool,
}

pub fn panels(inspecting: bool, width: f32, story_open: bool, drawer: Option<f32>) -> Panels {
    let drawer_open = drawer.is_some();
    let left = drawer.unwrap_or(0.0);
    let inspector = inspecting && width - left >= INSPECTOR + MIN_CANVAS;
    let room = width - left - if inspector { INSPECTOR } else { 0.0 };
    Panels {
        story: story_open && !drawer_open && room - STORY >= MIN_CANVAS,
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

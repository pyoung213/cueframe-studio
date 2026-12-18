//! Which side panels fit beside the canvas. The canvas keeps at least [`MIN_CANVAS`]; secondary
//! panels collapse before it shrinks further: the story panel first, then the inspector. An open
//! drawer (Media, Narration or Voices) takes the story panel's place, since the person asked for
//! it; each drawer has the width its content needs.

pub const MEDIA: f32 = 460.0;
pub const VOICES: f32 = 600.0;
pub const NARRATION: f32 = 720.0;
pub const STORY: f32 = 300.0;
pub const INSPECTOR: f32 = 320.0;
pub const MIN_CANVAS: f32 = 480.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Panels {
    pub story: bool,
    pub inspector: bool,
}

pub fn panels(width: f32, story_open: bool, drawer: Option<f32>) -> Panels {
    let drawer_open = drawer.is_some();
    let left = drawer.unwrap_or(0.0);
    let inspector = width - left - INSPECTOR >= MIN_CANVAS;
    let room = width - left - if inspector { INSPECTOR } else { 0.0 };
    Panels {
        story: story_open && !drawer_open && room - STORY >= MIN_CANVAS,
        inspector,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(story: bool, inspector: bool) -> Panels {
        Panels { story, inspector }
    }

    #[test]
    fn side_panels_collapse_before_the_canvas_shrinks() {
        assert_eq!(panels(1440.0, true, None), shown(true, true));
        assert_eq!(panels(1000.0, true, None), shown(false, true));
        assert_eq!(panels(700.0, true, None), shown(false, false));
        assert!(!panels(1440.0, false, None).story, "hidden by the person");
        // A drawer replaces the story panel and may push the inspector out.
        assert_eq!(panels(1440.0, true, Some(MEDIA)), shown(false, true));
        assert_eq!(panels(1100.0, true, Some(MEDIA)), shown(false, false));
        assert!(!panels(1440.0, true, Some(NARRATION)).inspector);
    }
}

//! Burns a caption into a composed frame. Preview, export and agents' frames all call this one
//! function, so a caption sits in the same place, proportionally, at every size. Text is shaped and
//! rasterised with cosmic-text in the project's caption font when it is installed, else Fira Sans
//! (bundled with iced), and wraps inside safe margins: 10% of the width at each side and 7% of the
//! height from the top or bottom edge. Tall frames keep clear of the controls phones lay over
//! them: 10% from the top and 18% from the bottom.

use crate::video::Frame;
use cueframe_core::captions::{Position, Preset, Style};
use iced::advanced::graphics::text::{cosmic_text as ct, font_system};
use std::sync::{Mutex, OnceLock};

const SIDE_MARGIN: f32 = 0.10;
const EDGE_MARGIN: f32 = 0.07;
const TALL_TOP: f32 = 0.10;
const TALL_BOTTOM: f32 = 0.18;

/// The safe distance from the top and bottom edges of a `width` × `height` frame.
fn edges(width: f32, height: f32) -> (f32, f32) {
    if height > width {
        (TALL_TOP, TALL_BOTTOM)
    } else {
        (EDGE_MARGIN, EDGE_MARGIN)
    }
}

/// The installed family called `name`, ignoring case, as the font database spells it.
fn installed(fonts: &ct::FontSystem, name: &str) -> Option<String> {
    fonts.db().faces().find_map(|face| {
        face.families
            .iter()
            .find(|(family, _)| family.eq_ignore_ascii_case(name.trim()))
            .map(|(family, _)| family.clone())
    })
}

/// Whether captions can use the font family `name`; when not, they use Fira Sans and the saved
/// style keeps naming `name`.
pub fn font_available(name: &str) -> bool {
    let mut fonts = font_system().write().expect("font system");
    installed(fonts.raw(), name).is_some()
}

fn cache() -> &'static Mutex<ct::SwashCache> {
    static CACHE: OnceLock<Mutex<ct::SwashCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ct::SwashCache::new()))
}

/// Draws `text` onto `frame` in `style`. The frame's shorter side sets the type size, so
/// portrait frames get the same size type as landscape ones of the same width.
pub fn caption(frame: &mut Frame, text: &str, style: Style, font: Option<&str>) {
    if text.trim().is_empty() || frame.width == 0 || frame.height == 0 {
        return;
    }
    let (w, h) = (frame.width as f32, frame.height as f32);
    let short = w.min(h);
    let size = short
        * if style.preset == Preset::Large {
            0.062
        } else {
            0.048
        };
    let max_width = w * (1.0 - 2.0 * SIDE_MARGIN);
    let mut fonts = font_system().write().expect("font system");
    let fonts = fonts.raw();
    let mut buffer = ct::Buffer::new(fonts, ct::Metrics::new(size, size * 1.25));
    buffer.set_size(fonts, Some(max_width), None);
    buffer.set_wrap(fonts, ct::Wrap::WordOrGlyph);
    let family = font
        .and_then(|name| installed(fonts, name))
        .unwrap_or_else(|| "Fira Sans".to_owned());
    let attrs = ct::Attrs::new().family(ct::Family::Name(&family));
    buffer.set_text(
        fonts,
        text,
        &attrs,
        ct::Shaping::Advanced,
        Some(ct::Align::Center),
    );
    buffer.shape_until_scroll(fonts, false);
    let (mut height, mut left, mut right) = (0.0_f32, f32::MAX, 0.0_f32);
    for run in buffer.layout_runs() {
        height = height.max(run.line_top + run.line_height);
        if let (Some(first), Some(last)) = (run.glyphs.first(), run.glyphs.last()) {
            left = left.min(first.x);
            right = right.max(last.x + last.w);
        }
    }
    if right <= left {
        return;
    }
    let (top_margin, bottom_margin) = edges(w, h);
    let top = match style.position {
        Position::Bottom => h * (1.0 - bottom_margin) - height,
        Position::Top => h * top_margin,
    };
    let origin_x = w * SIDE_MARGIN;
    if style.preset != Preset::Clean {
        let pad = size * 0.35;
        fill(
            frame,
            (origin_x + left - pad, top - pad * 0.6),
            (origin_x + right + pad, top + height + pad * 0.6),
            [0, 0, 0, 165],
        );
    }
    let mut cache = cache().lock().expect("glyph cache");
    let mut glyphs: Vec<(i32, i32, u8)> = Vec::new();
    buffer.draw(
        fonts,
        &mut cache,
        ct::Color::rgb(255, 255, 255),
        |x, y, gw, gh, color| {
            if gw == 1 && gh == 1 && color.a() > 0 {
                glyphs.push((x, y, color.a()));
            }
        },
    );
    let at = |x: i32, y: i32| ((origin_x as i32 + x), (top as i32 + y));
    if style.preset == Preset::Clean {
        // A soft dark edge keeps white text readable on light pictures.
        let reach = (size / 18.0).round().max(1.0) as i32;
        for &(x, y, a) in &glyphs {
            for (dx, dy) in [
                (reach, reach),
                (-reach, reach),
                (reach, -reach),
                (-reach, -reach),
            ] {
                let (px, py) = at(x + dx, y + dy);
                blend(frame, px, py, [0, 0, 0, (u16::from(a) * 3 / 4) as u8]);
            }
        }
    }
    for &(x, y, a) in &glyphs {
        let (px, py) = at(x, y);
        blend(frame, px, py, [255, 255, 255, a]);
    }
}

fn blend(frame: &mut Frame, x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 || color[3] == 0 {
        return;
    }
    let at = (y as usize * frame.width as usize + x as usize) * 4;
    let alpha = u16::from(color[3]);
    for (channel, value) in frame.rgba[at..at + 3].iter_mut().zip(color) {
        *channel = ((u16::from(value) * alpha + u16::from(*channel) * (255 - alpha)) / 255) as u8;
    }
}

fn fill(frame: &mut Frame, (x0, y0): (f32, f32), (x1, y1): (f32, f32), color: [u8; 4]) {
    let clamp = |v: f32, max: u32| v.round().clamp(0.0, max as f32) as i32;
    for y in clamp(y0, frame.height)..clamp(y1, frame.height) {
        for x in clamp(x0, frame.width)..clamp(x1, frame.width) {
            blend(frame, x, y, color);
        }
    }
}

/// The caption on screen at `t`, when burn-in is on.
pub fn text_at(cues: &[cueframe_core::captions::Cue], style: Style, t: u64) -> Option<String> {
    style
        .burn_in
        .then(|| cueframe_core::captions::cue_at(cues, t).map(|c| c.text.clone()))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn black(width: u32, height: u32) -> Frame {
        let mut rgba = vec![0; (width * height * 4) as usize];
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Frame {
            width,
            height,
            rgba,
        }
    }

    /// The box around pixels brighter than the background, as fractions of the frame.
    fn lit(frame: &Frame) -> Option<(f32, f32, f32, f32)> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
        for (i, pixel) in frame.rgba.as_chunks::<4>().0.iter().enumerate() {
            if pixel[0] > 128 {
                let (x, y) = (i as u32 % frame.width, i as u32 / frame.width);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            }
        }
        (x1 >= x0).then(|| {
            let (w, h) = (frame.width as f32, frame.height as f32);
            (x0 as f32 / w, y0 as f32 / h, x1 as f32 / w, y1 as f32 / h)
        })
    }

    #[test]
    fn preview_and_export_place_a_caption_alike_and_inside_safe_margins() {
        let style = Style {
            burn_in: true,
            ..Style::default()
        };
        let line = "Open the dashboard\nand choose Reports";
        let mut preview = black(960, 540);
        let mut export = black(1920, 1080);
        caption(&mut preview, line, style, None);
        caption(&mut export, line, style, None);
        let (a, b) = (lit(&preview).unwrap(), lit(&export).unwrap());
        for (p, e) in [(a.0, b.0), (a.1, b.1), (a.2, b.2), (a.3, b.3)] {
            assert!((p - e).abs() < 0.01, "preview {a:?} export {b:?}");
        }
        assert!(
            b.0 >= SIDE_MARGIN - 0.01 && b.2 <= 1.0 - SIDE_MARGIN + 0.01,
            "{b:?}"
        );
        assert!(
            b.3 <= 1.0 - EDGE_MARGIN + 0.01 && b.1 > 0.7,
            "bottom third: {b:?}"
        );
        let mut top = black(1920, 1080);
        caption(
            &mut top,
            line,
            Style {
                position: Position::Top,
                preset: Preset::Boxed,
                ..style
            },
            None,
        );
        let t = lit(&top).unwrap();
        assert!(t.1 >= EDGE_MARGIN - 0.03 && t.3 < 0.3, "{t:?}");
    }

    #[test]
    fn captions_stay_inside_the_safe_area_of_every_shape() {
        // As long as a caption gets: two full lines.
        let line = "Out here, even the water seems to listen,\nand the northern lights keep their own hour";
        for aspect in cueframe_core::reframe::Aspect::ALL {
            let (w, h) = aspect.canvas();
            let (top_margin, bottom_margin) = edges(w as f32, h as f32);
            for position in [Position::Bottom, Position::Top] {
                let mut frame = black(w / 2, h / 2);
                let style = Style {
                    burn_in: true,
                    preset: Preset::Large,
                    position,
                };
                caption(&mut frame, line, style, None);
                let lit = lit(&frame).unwrap();
                let pad = 0.03;
                assert!(lit.0 >= SIDE_MARGIN - pad && lit.2 <= 1.0 - SIDE_MARGIN + pad);
                assert!(
                    lit.1 >= top_margin - pad && lit.3 <= 1.0 - bottom_margin + pad,
                    "{aspect:?} {position:?}: {lit:?}"
                );
            }
        }
    }

    #[test]
    fn long_lines_wrap_inside_portrait_frames_and_off_draws_nothing() {
        let style = Style {
            burn_in: true,
            preset: Preset::Large,
            ..Style::default()
        };
        let long = "Every report can be exported, scheduled and shared with your whole team from one place";
        let mut portrait = black(1080, 1920);
        caption(&mut portrait, long, style, None);
        let box_ = lit(&portrait).unwrap();
        assert!(
            box_.0 >= SIDE_MARGIN - 0.05 && box_.2 <= 1.0 - SIDE_MARGIN + 0.05,
            "{box_:?}"
        );
        assert!(box_.3 - box_.1 > 0.05, "several lines: {box_:?}");
        let cues = vec![cueframe_core::captions::Cue {
            key: cueframe_core::captions::CueKey {
                asset: uuid::Uuid::nil(),
                start: 0,
                end: 1,
                words: 1,
            },
            start_us: 1_000,
            end_us: 2_000,
            speaker: None,
            text: "Hi".into(),
            corrected: false,
            estimated: false,
        }];
        assert_eq!(text_at(&cues, style, 1_500).as_deref(), Some("Hi"));
        assert_eq!(
            text_at(&cues, style, 2_000),
            None,
            "a cue ends before its end time"
        );
        assert_eq!(text_at(&cues, Style::default(), 1_500), None, "burn-in off");
    }

    #[test]
    fn a_missing_font_falls_back_to_the_bundled_one() {
        let style = Style {
            burn_in: true,
            ..Style::default()
        };
        let draw = |font: Option<&str>| {
            let mut frame = black(640, 360);
            caption(&mut frame, "Brand check", style, font);
            frame.rgba
        };
        assert!(!font_available("No Such Font Family 9"));
        assert_eq!(
            draw(Some("No Such Font Family 9")),
            draw(None),
            "drawn as without a font"
        );
        // Any installed family is found whatever its case.
        let family = {
            let mut fonts = font_system().write().expect("font system");
            fonts
                .raw()
                .db()
                .faces()
                .next()
                .map(|f| f.families[0].0.clone())
        };
        if let Some(family) = family {
            assert!(font_available(&family.to_uppercase()));
            assert_eq!(draw(Some(&family.to_lowercase())), draw(Some(&family)));
        }
    }
}

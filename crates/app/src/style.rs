//! The look: one dark palette with a teal accent, from the concept art in `docs/Design`.

use iced::widget::{button, container, text_editor};
use iced::{Background, Border, Color, Element, Font, Theme, color};

pub const SMALL: f32 = 12.;
pub const TITLE: f32 = 14.;
pub const GAP: f32 = 6.;
pub const CONTROL: f32 = 30.;
const RADIUS: f32 = 5.;

pub const BACKGROUND: Color = color!(0x0010_1216);
pub const PANEL: Color = color!(0x18_1b_21);
pub const RAISED: Color = color!(0x0024_2932);
pub const LINE: Color = color!(0x30_36_40);
pub const TEXT: Color = color!(0xe6_eb_ee);
pub const MUTED: Color = color!(0xa2_ab_ba);
pub const ACCENT: Color = color!(0x57_dd_c1);
pub const ACCENT_DIM: Color = color!(0x1d_3b_39);
pub const WARNING: Color = color!(0xe0_a6_3a);
pub const DANGER: Color = color!(0xe5_60_5a);

pub const BOLD: Font = Font {
    weight: iced::font::Weight::Semibold,
    ..Font::DEFAULT
};

pub fn theme() -> Theme {
    Theme::custom(
        "Cueframe",
        iced::theme::Palette {
            background: BACKGROUND,
            text: TEXT,
            primary: ACCENT,
            success: ACCENT,
            warning: WARNING,
            danger: DANGER,
        },
    )
}

pub fn panel(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(PANEL)),
        border: Border::default().color(LINE).width(1),
        ..container::Style::default()
    }
}

pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(RAISED)),
        border: Border::default().rounded(7).color(LINE).width(1),
        ..container::Style::default()
    }
}

pub fn editor(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let mut style = text_editor::default(theme, status);
    style.background = Background::Color(RAISED);
    style.border = if matches!(status, text_editor::Status::Focused { .. }) {
        Border::default().rounded(RADIUS).color(ACCENT).width(2)
    } else {
        Border::default().rounded(RADIUS).color(LINE).width(1)
    };
    style
}

fn control(status: button::Status, fill: Color, ink: Color, selected: bool) -> button::Style {
    let (surface, text_color, edge, width) = match status {
        button::Status::Disabled => (PANEL, color!(0x78_82_91), LINE, 1.),
        button::Status::Pressed => (BACKGROUND, ACCENT, ACCENT, 2.),
        button::Status::Hovered => (
            if ink == BACKGROUND {
                color!(0x81_eb_d6)
            } else {
                LINE
            },
            if ink == BACKGROUND { BACKGROUND } else { TEXT },
            MUTED,
            1.,
        ),
        button::Status::Active if selected => (fill, ink, ACCENT, 1.5),
        button::Status::Active => (fill, ink, if fill == PANEL { PANEL } else { LINE }, 1.),
    };
    button::Style {
        background: Some(surface.into()),
        text_color,
        border: Border::default().rounded(RADIUS).width(width).color(edge),
        ..button::Style::default()
    }
}

pub fn nav(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        if active {
            control(status, ACCENT_DIM, ACCENT, true)
        } else {
            control(status, PANEL, TEXT, false)
        }
    }
}

pub fn switch(active: bool, accent: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if active {
            control(status, accent, BACKGROUND, true)
        } else {
            ghost(theme, status)
        }
    }
}

pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    control(status, RAISED, TEXT, false)
}
pub fn primary(_: &Theme, status: button::Status) -> button::Style {
    control(status, ACCENT, BACKGROUND, true)
}
pub fn chip(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if active {
            nav(true)(theme, status)
        } else {
            ghost(theme, status)
        }
    }
}

pub fn measure(content: &str, size: f32) -> f32 {
    use iced::advanced::text::{self, Paragraph};
    <iced::Renderer as text::Renderer>::Paragraph::with_text(text::Text {
        content,
        bounds: iced::Size::INFINITE,
        size: size.into(),
        line_height: text::LineHeight::default(),
        font: Font::DEFAULT,
        align_x: text::Alignment::Left,
        align_y: iced::alignment::Vertical::Top,
        shaping: text::Shaping::Basic,
        wrapping: text::Wrapping::None,
    })
    .min_width()
}

pub fn fit(label: &str, width: f32, size: f32) -> String {
    let line = label.lines().next().unwrap_or_default();
    if measure(line, size) <= width {
        return line.into();
    }
    let available = width - measure("…", size);
    if available < 0. {
        return String::new();
    }
    let ends: Vec<_> = line.char_indices().map(|(start, _)| start).collect();
    let count = ends.partition_point(|end| measure(&line[..*end], size) <= available);
    format!("{}…", line[..ends[count.saturating_sub(1)]].trim_end())
}

pub fn label<'a, M: 'a>(content: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, M> {
    iced::widget::text(content).size(SMALL).color(MUTED).into()
}

pub fn heading<'a, M: 'a>(content: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, M> {
    iced::widget::text(content).size(TITLE).font(BOLD).into()
}

/// 83.4 s as "1:23.4".
pub fn time(us: u64) -> String {
    let tenths = us / 100_000;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// A time to the millisecond, for placing edits.
/// How long ago something happened, as people say it.
pub fn ago(when: std::time::SystemTime) -> String {
    let seconds = when.elapsed().map_or(0, |d| d.as_secs());
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3_600 => (seconds / 60, "minute"),
        3_600..86_400 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

pub fn exact_time(us: u64) -> String {
    let ms = us.saturating_add(500) / 1000;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// A marked clip's fill: dark enough that white names and waveforms stay readable on it.
pub fn clip_color(color: cueframe_core::ClipColor) -> Color {
    use cueframe_core::ClipColor;
    match color {
        ClipColor::Red => Color::from_rgb8(0x7a, 0x2e, 0x2e),
        ClipColor::Orange => Color::from_rgb8(0x7d, 0x4a, 0x1f),
        ClipColor::Yellow => Color::from_rgb8(0x6b, 0x5c, 0x1a),
        ClipColor::Green => Color::from_rgb8(0x2f, 0x5e, 0x2c),
        ClipColor::Teal => Color::from_rgb8(0x1b, 0x5c, 0x5a),
        ClipColor::Blue => Color::from_rgb8(0x24, 0x45, 0x7a),
        ClipColor::Purple => Color::from_rgb8(0x50, 0x33, 0x75),
        ClipColor::Pink => Color::from_rgb8(0x74, 0x2d, 0x5a),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn times_read_as_minutes_seconds_and_tenths() {
        assert_eq!(super::time(83_400_000), "1:23.4");
        assert_eq!(super::time(0), "0:00.0");
    }
}

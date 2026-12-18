//! The look: one dark palette with a teal accent, from the concept art in `docs/Design`.

use iced::widget::{button, container, text_editor};
use iced::{Background, Border, Color, Element, Font, Theme, color};

pub const BACKGROUND: Color = color!(0x12_15_17);
pub const PANEL: Color = color!(0x19_1d_20);
pub const RAISED: Color = color!(0x21_26_2a);
pub const LINE: Color = color!(0x2a_30_34);
pub const TEXT: Color = color!(0xe6_eb_ee);
pub const MUTED: Color = color!(0x8d_98_9e);
pub const ACCENT: Color = color!(0x22_c7_a9);
pub const ACCENT_DIM: Color = color!(0x17_3d_37);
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
        border: Border::default().rounded(10).color(LINE).width(1),
        ..container::Style::default()
    }
}

pub fn editor(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let mut style = text_editor::default(theme, status);
    style.background = Background::Color(RAISED);
    style.border = Border::default().rounded(10).color(LINE).width(1);
    style
}

/// A quiet button that lights up teal when it is the current choice.
pub fn nav(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = button::text(theme, status);
        style.border = Border::default().rounded(8);
        if active {
            style.background = Some(Background::Color(ACCENT_DIM));
            style.text_color = ACCENT;
        } else if matches!(status, button::Status::Hovered) {
            style.background = Some(Background::Color(RAISED));
        }
        style
    }
}

pub fn ghost(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = button::secondary(theme, status);
    style.background = Some(Background::Color(match status {
        button::Status::Hovered => LINE,
        _ => RAISED,
    }));
    style.text_color = if matches!(status, button::Status::Disabled) {
        MUTED
    } else {
        TEXT
    };
    style.border = Border::default().rounded(8).color(LINE).width(1);
    style
}

pub fn primary(theme: &Theme, status: button::Status) -> button::Style {
    let mut style = button::primary(theme, status);
    style.border = Border::default().rounded(8);
    style.text_color = Color::from_rgb8(6, 26, 22);
    style
}

pub fn chip(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let mut style = if active {
            primary(theme, status)
        } else {
            ghost(theme, status)
        };
        style.border = style.border.rounded(14);
        style
    }
}

pub fn label<'a, M: 'a>(content: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, M> {
    iced::widget::text(content).size(12).color(MUTED).into()
}

pub fn heading<'a, M: 'a>(content: impl iced::widget::text::IntoFragment<'a>) -> Element<'a, M> {
    iced::widget::text(content).size(14).font(BOLD).into()
}

/// 83.4 s as "1:23.4".
pub fn time(us: u64) -> String {
    let tenths = us / 100_000;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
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

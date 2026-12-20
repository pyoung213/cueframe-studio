//! The menu a right click opens on a clip. Each item is a registered action, so it runs, shows
//! its shortcut and is refused exactly as the palette and the keyboard do.

use super::{Message, Studio, palette, style};
use cueframe_core::ClipColor;
use iced::widget::{Space, button, column, container, mouse_area, opaque, pin, row, stack, text};
use iced::{Alignment, Element, Length, Task};
use palette::Act;

const WIDTH: f32 = 248.0;
const ROW: f32 = 29.0;
const ITEMS: [Act; 6] = [
    Act::Split,
    Act::TrimStart,
    Act::TrimEnd,
    Act::RenameClip,
    Act::Automation,
    Act::Delete,
];
const HEIGHT: f32 = ROW * ITEMS.len() as f32 + 34.0 + 12.0;

impl Studio {
    pub(super) fn clip_menu(&self) -> Option<Element<'_, Message>> {
        let at = self.menu?;
        let (_, clip) = self.selected.and_then(|at| self.clip(at))?;
        let mut items = column![];
        for act in ITEMS {
            let Some(entry) = palette::entry(act) else {
                continue;
            };
            let applies = self.applies(act);
            let name = match act {
                Act::Automation => "Show automation",
                _ => entry.name,
            };
            items = items.push(
                button(
                    row![
                        text(name).size(12).width(Length::Fill),
                        text(entry.keys.map(palette::label).unwrap_or_default())
                            .size(12)
                            .color(style::MUTED),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(ROW)
                .padding([6, 10])
                .style(style::nav(false))
                .on_press_maybe(applies.then_some(Message::Act(act))),
            );
        }
        items = items.push(container(swatches(clip.color)).padding([6, 4]));
        let menu = container(items)
            .width(WIDTH)
            .height(HEIGHT)
            .padding(6)
            .style(style::card);
        // Open upwards from the pointer: the timeline is at the bottom of the window.
        let x = at.x.min(self.window_width - WIDTH - 8.0).max(8.0);
        let y = (at.y - HEIGHT).max(8.0);
        let away = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
            .on_press(Message::CloseMenu)
            .on_right_press(Message::CloseMenu);
        Some(stack![opaque(away), pin(opaque(menu)).x(x).y(y)].into())
    }

    /// Opens the clip's name in its panel, ready to type.
    pub(super) fn rename_clip(&mut self) -> Task<Message> {
        self.menu = None;
        self.track_editor = None;
        self.drawing = None;
        self.clip_visible = Some(true);
        self.clip_details = true;
        iced::widget::operation::focus("clip-label")
            .chain(iced::widget::operation::select_all("clip-label"))
    }
}

/// Kept beside the menu so both places that color a clip look the same.
pub fn swatches(chosen: Option<ClipColor>) -> Element<'static, Message> {
    std::iter::once(None)
        .chain(ClipColor::ALL.into_iter().map(Some))
        .fold(row![].spacing(4), |row, color| {
            row.push(swatch(color, chosen == color))
        })
        .into()
}

fn swatch(color: Option<ClipColor>, chosen: bool) -> Element<'static, Message> {
    let fill = color.map_or(style::PANEL, style::clip_color);
    button(text(if color.is_none() { "–" } else { "" }).size(11))
        .width(22)
        .height(22)
        .padding(0)
        .style(move |_, _| button::Style {
            background: Some(iced::Background::Color(fill)),
            text_color: style::MUTED,
            border: iced::Border {
                color: if chosen { style::TEXT } else { style::LINE },
                width: if chosen { 2.0 } else { 1.0 },
                radius: 11.0.into(),
            },
            ..button::Style::default()
        })
        .on_press(Message::ClipColor(color))
        .into()
}

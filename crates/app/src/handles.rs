//! Handles over the preview for the selected picture clip: drag inside its box to move it,
//! drag the lower-right corner to scale it. Each drag is one change, reported while dragging
//! and once more when let go, like a slider.

use crate::compose::{CANVAS, fit, place};
use cueframe_core::Picture;
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

const CORNER: f32 = 10.0;

pub struct Handles<M> {
    pub picture: Picture,
    /// The source picture's size, or the canvas when it is not known yet.
    pub source: (u32, u32),
    pub moved: Box<dyn Fn(Picture) -> M>,
    pub released: M,
}

#[derive(Clone, Copy)]
enum Grab {
    Move,
    Scale,
}

#[derive(Default)]
pub struct State {
    drag: Option<(Grab, Point, Picture)>,
}

/// Where the 16:9 canvas shows inside `bounds` (the preview fits it without cropping).
fn shown(bounds: Size) -> Rectangle {
    let (w, h) = (CANVAS.0 as f32, CANVAS.1 as f32);
    let scale = (bounds.width / w).min(bounds.height / h);
    let size = Size::new(w * scale, h * scale);
    Rectangle::new(
        Point::new(
            (bounds.width - size.width) / 2.0,
            (bounds.height - size.height) / 2.0,
        ),
        size,
    )
}

impl<M> Handles<M> {
    /// The visible part of the picture, in preview pixels.
    fn picture_box(&self, bounds: Size) -> Rectangle {
        let area = shown(bounds);
        let (x, y, width, height, [left, top, right, bottom]) =
            place(fit(self.source, CANVAS), CANVAS, self.picture.placement());
        let scale = area.width / CANVAS.0 as f32;
        Rectangle::new(
            Point::new(
                area.x + (x as f32 + left as f32) * scale,
                area.y + (y as f32 + top as f32) * scale,
            ),
            Size::new(
                (right.min(width) - left) as f32 * scale,
                (bottom.min(height) - top) as f32 * scale,
            ),
        )
    }
}

impl<M: Clone> canvas::Program<M> for Handles<M> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let area = self.picture_box(bounds.size());
                let corner = Point::new(area.x + area.width, area.y + area.height);
                let grab = if at.distance(corner) <= CORNER * 1.5 {
                    Grab::Scale
                } else if area.contains(at) {
                    Grab::Move
                } else {
                    return None;
                };
                state.drag = Some((grab, at, self.picture));
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (grab, from, start) = state.drag?;
                let at = cursor.position_in(bounds).unwrap_or(from);
                let area = shown(bounds.size());
                let (dx, dy) = (
                    f64::from((at.x - from.x) / area.width),
                    f64::from((at.y - from.y) / area.height),
                );
                let mut next = start;
                match grab {
                    Grab::Move => {
                        next.x = (start.x + dx).clamp(-1.0, 1.0);
                        next.y = (start.y + dy).clamp(-1.0, 1.0);
                    }
                    Grab::Scale => {
                        // The corner moves half as far as the size grows around the centre.
                        let grown = start.scale * (1.0 + 2.0 * dx.max(dy));
                        next.scale = (grown * 100.0).round() / 100.0;
                        next.scale = next.scale.clamp(0.1, 4.0);
                    }
                }
                let round = |v: f64| (v * 1000.0).round() / 1000.0;
                next.x = round(next.x);
                next.y = round(next.y);
                (next != self.picture)
                    .then(|| canvas::Action::publish((self.moved)(next)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                Some(canvas::Action::publish(self.released.clone()))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let accent = theme.extended_palette().primary.base.color;
        let mut frame = Frame::new(renderer, bounds.size());
        let area = self.picture_box(bounds.size());
        frame.stroke(
            &Path::rectangle(area.position(), area.size()),
            Stroke::default().with_width(1.5).with_color(accent),
        );
        let corner = Point::new(
            area.x + area.width - CORNER / 2.0,
            area.y + area.height - CORNER / 2.0,
        );
        frame.fill_rectangle(corner, Size::new(CORNER, CORNER), accent);
        frame.fill_rectangle(
            Point::new(corner.x + 2.0, corner.y + 2.0),
            Size::new(CORNER - 4.0, CORNER - 4.0),
            Color::WHITE,
        );
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if let Some((grab, ..)) = state.drag {
            return match grab {
                Grab::Move => mouse::Interaction::Grabbing,
                Grab::Scale => mouse::Interaction::ResizingDiagonallyDown,
            };
        }
        let Some(at) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        let area = self.picture_box(bounds.size());
        let corner = Point::new(area.x + area.width, area.y + area.height);
        if at.distance(corner) <= CORNER * 1.5 {
            mouse::Interaction::ResizingDiagonallyDown
        } else if area.contains(at) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

//! Handles over the preview for the selected picture clip: drag inside its box to move it,
//! drag the lower-right corner to scale it. Each drag is one change, reported while dragging
//! and once more when let go, like a slider.

use crate::compose::{fit, place};
use cueframe_core::Picture;
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

const CORNER: f32 = 10.0;

pub struct Handles<M> {
    pub picture: Picture,
    /// The source picture's size, or the canvas when it is not known yet.
    pub source: (u32, u32),
    /// The cut's output size.
    pub canvas: (u32, u32),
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

/// Where the canvas shows inside `bounds` (the preview fits it without cropping).
fn shown(bounds: Size, canvas: (u32, u32)) -> Rectangle {
    let (w, h) = (canvas.0 as f32, canvas.1 as f32);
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
        let area = shown(bounds, self.canvas);
        let (x, y, width, height, [left, top, right, bottom]) = place(
            fit(self.source, self.canvas),
            self.canvas,
            self.picture.placement(),
        );
        let scale = area.width / self.canvas.0 as f32;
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
                let area = shown(bounds.size(), self.canvas);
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

/// Drag a box on the preview to choose a focus; reports it, in canvas fractions, on release.
/// The box is kept in canvas fractions, so any preview size gives the same target.
pub struct FocusDraw<M> {
    pub canvas: (u32, u32),
    pub drawn: Box<dyn Fn(cueframe_core::camera::Focus) -> M>,
}

#[derive(Default)]
pub struct DrawState {
    from: Option<Point>,
    to: Option<Point>,
}

/// The canvas fraction under `at`, clamped to the canvas.
fn fraction(bounds: Size, canvas: (u32, u32), at: Point) -> (f64, f64) {
    let area = shown(bounds, canvas);
    (
        f64::from(((at.x - area.x) / area.width).clamp(0.0, 1.0)),
        f64::from(((at.y - area.y) / area.height).clamp(0.0, 1.0)),
    )
}

impl<M> canvas::Program<M> for FocusDraw<M> {
    type State = DrawState;

    fn update(
        &self,
        state: &mut DrawState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                *state = DrawState {
                    from: Some(at),
                    to: Some(at),
                };
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                state.from?;
                state.to = cursor.position_in(bounds).or(state.to);
                Some(canvas::Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (from, to) = (state.from.take()?, state.to.take()?);
                let (a, b) = (
                    fraction(bounds.size(), self.canvas, from),
                    fraction(bounds.size(), self.canvas, to),
                );
                let focus = cueframe_core::camera::Focus {
                    x: a.0.min(b.0),
                    y: a.1.min(b.1),
                    width: (a.0 - b.0).abs(),
                    height: (a.1 - b.1).abs(),
                };
                // A click or a sliver is not a box.
                (focus.width >= 0.02 && focus.height >= 0.02)
                    .then(|| canvas::Action::publish((self.drawn)(focus)))
                    .or(Some(canvas::Action::request_redraw()))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &DrawState,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let accent = theme.extended_palette().primary.base.color;
        let mut frame = Frame::new(renderer, bounds.size());
        let area = shown(bounds.size(), self.canvas);
        frame.stroke(
            &Path::rectangle(area.position(), area.size()),
            Stroke::default()
                .with_width(1.0)
                .with_color(Color { a: 0.5, ..accent }),
        );
        if let (Some(from), Some(to)) = (state.from, state.to) {
            let corner = Point::new(from.x.min(to.x), from.y.min(to.y));
            let size = Size::new((from.x - to.x).abs(), (from.y - to.y).abs());
            frame.fill_rectangle(corner, size, Color { a: 0.15, ..accent });
            frame.stroke(
                &Path::rectangle(corner, size),
                Stroke::default().with_width(1.5).with_color(accent),
            );
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &DrawState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.is_over(bounds) {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}

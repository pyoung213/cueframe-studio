//! A rotary knob: drag up or down to turn it, double-click to reset. It reports every
//! turn while dragging and once more when let go.

use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke, path::Arc};
use iced::{Point, Radians, Rectangle, Renderer, Theme};
use std::time::{Duration, Instant};

const SWEEP: f32 = 270.0;
/// Pixels of vertical drag for the whole range.
const DRAG_PX: f32 = 160.0;

pub struct Knob<M> {
    pub value: f32,
    pub min: f32,
    pub reset: f32,
    pub enabled: bool,
    pub turned: Box<dyn Fn(f32) -> M>,
    pub released: M,
    /// What a right click asks for.
    pub menu: M,
    /// What a clip's curve plays now instead of `value`.
    pub live: Option<f32>,
}

#[derive(Default)]
pub struct State {
    drag: Option<(f32, f32)>,
    last_press: Option<Instant>,
}

/// Keeps a knob value in range, on a 0.01 grid.
pub fn clamp(value: f32, min: f32) -> f32 {
    (value.clamp(min, 1.0) * 100.0).round() / 100.0
}

/// Degrees clockwise from straight up for a value.
fn angle(value: f32, min: f32) -> f32 {
    -SWEEP / 2.0 + (value - min) / (1.0 - min) * SWEEP
}

fn radians(degrees: f32) -> Radians {
    Radians((degrees - 90.0).to_radians())
}

impl<M: Clone> canvas::Program<M> for Knob<M> {
    type State = State;

    fn update(
        &self,
        state: &mut State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<M>> {
        if !self.enabled {
            return None;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                let now = Instant::now();
                if state
                    .last_press
                    .is_some_and(|t| now - t < Duration::from_millis(350))
                {
                    // Dragging on from the reset value; letting go reports it.
                    state.last_press = None;
                    state.drag = Some((at.y, self.reset));
                    return Some(canvas::Action::publish((self.turned)(self.reset)).and_capture());
                }
                state.last_press = Some(now);
                state.drag = Some((at.y, self.value));
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                cursor.position_in(bounds)?;
                Some(canvas::Action::publish(self.menu.clone()).and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let (y, start) = state.drag?;
                let delta = (bounds.y + y - position.y) / DRAG_PX * (1.0 - self.min);
                let next = clamp(start + delta, self.min);
                ((next - self.value).abs() > f32::EPSILON)
                    .then(|| canvas::Action::publish((self.turned)(next)).and_capture())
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
        let palette = theme.extended_palette();
        let mut frame = Frame::new(renderer, bounds.size());
        let center = frame.center();
        let radius = bounds.width.min(bounds.height) / 2.0 - 4.0;
        let arc = |from: f32, to: f32| {
            Path::new(|b| {
                b.arc(Arc {
                    center,
                    radius,
                    start_angle: radians(from.min(to)),
                    end_angle: radians(from.max(to)),
                });
            })
        };
        let accent = if self.enabled {
            palette.primary.base.color
        } else {
            palette.background.strong.color
        };
        frame.fill(
            &Path::circle(center, radius - 6.0),
            palette.background.weak.color,
        );
        frame.stroke(
            &arc(-SWEEP / 2.0, SWEEP / 2.0),
            Stroke::default()
                .with_width(4.0)
                .with_color(palette.background.strong.color),
        );
        let origin = angle(if self.min < 0.0 { 0.0 } else { self.min }, self.min);
        let at = angle(self.value, self.min);
        if (at - origin).abs() > 0.5 {
            frame.stroke(
                &arc(origin, at),
                Stroke::default().with_width(4.0).with_color(accent),
            );
        }
        // The knob stays where it is set; the curve's value is a bead on its rim.
        if let Some(live) = self.live {
            let at = radians(angle(live, self.min)).0;
            let bead = Point::new(center.x + radius * at.cos(), center.y + radius * at.sin());
            frame.fill(&Path::circle(bead, 4.5), palette.background.base.color);
            frame.fill(&Path::circle(bead, 3.5), crate::timeline::CURVE);
        }
        let tip = radians(at).0;
        let pointer = Point::new(
            center.x + (radius - 12.0) * tip.cos(),
            center.y + (radius - 12.0) * tip.sin(),
        );
        frame.stroke(
            &Path::line(center, pointer),
            Stroke::default()
                .with_width(3.0)
                .with_color(palette.background.base.text)
                .with_line_cap(canvas::LineCap::Round),
        );
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if !self.enabled {
            mouse::Interaction::default()
        } else if state.drag.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::ResizingVertically
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stay_in_range_on_a_hundredth_grid() {
        assert!((clamp(1.7, -1.0) - 1.0).abs() < f32::EPSILON);
        assert!((clamp(-0.5, 0.0)).abs() < f32::EPSILON);
        assert!((clamp(0.123, -1.0) - 0.12).abs() < 1e-6);
    }

    #[test]
    fn the_sweep_is_centred_on_straight_up() {
        assert!((angle(0.0, -1.0)).abs() < f32::EPSILON);
        assert!((angle(-1.0, -1.0) + 135.0).abs() < f32::EPSILON);
        assert!((angle(1.0, 0.0) - 135.0).abs() < f32::EPSILON);
    }
}

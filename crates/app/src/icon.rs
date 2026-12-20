use crate::palette::{Act, hint};
use crate::{Message, style};
use iced::widget::canvas::{Frame, Geometry, Path, Stroke};
use iced::widget::{button, canvas, container, text, tooltip};
use iced::{Color, Element, Point, Rectangle, Renderer, Size, Theme, mouse};

#[derive(Clone, Copy)]
pub enum Icon {
    Grip,
    Video,
    Voice,
    Music,
    Mic,
    Start,
    Play,
    Pause,
    Record,
    Cut,
    Trash,
    Curve,
    Pencil,
    Story,
    Plus,
    Minus,
    Mixer,
    Close,
    Fit,
    Magnet,
    Loop,
}

struct Glyph(Icon, Color);

impl canvas::Program<Message> for Glyph {
    type State = ();
    fn draw(
        &self,
        (): &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(bounds.width / 20.0);
        self.paint(&mut frame);
        vec![frame.into_geometry()]
    }
}

impl Glyph {
    fn polyline(frame: &mut Frame, points: &[(f32, f32)], stroke: Stroke<'_>) {
        frame.stroke(
            &Path::new(|path| {
                path.move_to(Point::from(points[0]));
                for &point in &points[1..] {
                    path.line_to(Point::from(point));
                }
            }),
            stroke,
        );
    }
    fn grip(&self, frame: &mut Frame) {
        for y in [4.0, 10.0, 16.0] {
            for x in [7.0, 13.0] {
                frame.fill(&Path::circle(Point::new(x, y), 1.35), self.1);
            }
        }
    }
    #[allow(clippy::too_many_lines, reason = "one arm for each icon")]
    fn paint(&self, frame: &mut Frame) {
        let color = self.1;
        let stroke = Stroke::default()
            .with_width(1.65)
            .with_color(color)
            .with_line_cap(canvas::LineCap::Round);
        let line = |frame: &mut Frame, points: &[(f32, f32)]| Self::polyline(frame, points, stroke);
        let dot =
            |frame: &mut Frame, x, y, r| frame.fill(&Path::circle(Point::new(x, y), r), color);
        let rect =
            |x, y, w, h| Path::rounded_rectangle(Point::new(x, y), Size::new(w, h), 1.5.into());
        match self.0 {
            Icon::Grip => self.grip(frame),
            Icon::Voice => {
                for (x, h) in [(2., 2.), (6., 5.), (10., 8.), (14., 4.), (18., 1.)] {
                    line(frame, &[(x, 10. - h), (x, 10. + h)]);
                }
            }
            Icon::Video => {
                frame.stroke(&rect(2., 5., 11., 10.), stroke);
                line(frame, &[(13., 9.), (18., 6.), (18., 14.), (13., 11.)]);
            }
            Icon::Music => {
                line(frame, &[(7., 15.), (7., 5.), (17., 3.), (17., 13.)]);
                dot(frame, 4.8, 15., 2.8);
                dot(frame, 14.8, 13., 2.8);
            }
            Icon::Mic => {
                frame.stroke(&rect(7., 2., 6., 10.), stroke);
                frame.stroke(
                    &Path::new(|p| {
                        p.move_to(Point::new(4., 9.));
                        p.bezier_curve_to(
                            Point::new(4., 17.),
                            Point::new(16., 17.),
                            Point::new(16., 9.),
                        );
                    }),
                    stroke,
                );
                line(frame, &[(10., 15.), (10., 18.)]);
            }
            Icon::Start => {
                line(frame, &[(4., 4.), (4., 16.)]);
                line(frame, &[(15., 4.), (7., 10.), (15., 16.), (15., 4.)]);
            }
            Icon::Play => frame.fill(
                &Path::new(|p| {
                    p.move_to(Point::new(5., 2.));
                    p.line_to(Point::new(18., 10.));
                    p.line_to(Point::new(5., 18.));
                    p.close();
                }),
                color,
            ),
            Icon::Pause => {
                for x in [5., 12.] {
                    frame.fill(&rect(x, 3., 3., 14.), color);
                }
            }
            Icon::Record => dot(frame, 10., 10., 6.),
            Icon::Cut => {
                for y in [5., 15.] {
                    frame.stroke(&Path::circle(Point::new(5., y), 2.7), stroke);
                }
                line(frame, &[(7., 7.), (17., 17.)]);
                line(frame, &[(7., 13.), (17., 3.)]);
            }
            Icon::Trash => {
                line(frame, &[(5., 6.), (6., 17.), (14., 17.), (15., 6.)]);
                line(frame, &[(3., 5.), (17., 5.)]);
                line(frame, &[(8., 2.), (12., 2.)]);
            }
            Icon::Curve => {
                let nodes = [(2., 14.), (8., 6.), (13., 12.), (18., 4.)];
                line(frame, &nodes);
                for (x, y) in nodes {
                    dot(frame, x, y, 2.);
                }
            }
            Icon::Pencil => {
                line(
                    frame,
                    &[
                        (3., 17.),
                        (4., 13.),
                        (14., 3.),
                        (17., 6.),
                        (7., 16.),
                        (3., 17.),
                    ],
                );
                line(frame, &[(12., 5.), (15., 8.)]);
            }
            Icon::Story => {
                frame.stroke(&rect(2., 3., 16., 14.), stroke);
                line(frame, &[(8., 3.), (8., 17.)]);
            }
            Icon::Plus | Icon::Minus => {
                line(frame, &[(4., 10.), (16., 10.)]);
                if matches!(self.0, Icon::Plus) {
                    line(frame, &[(10., 4.), (10., 16.)]);
                }
            }
            Icon::Mixer => {
                for (x, y) in [(4., 6.), (10., 14.), (16., 8.)] {
                    line(frame, &[(x, 3.), (x, 17.)]);
                    dot(frame, x, y, 2.5);
                }
            }
            Icon::Fit => {
                line(frame, &[(2., 4.), (2., 16.)]);
                line(frame, &[(18., 4.), (18., 16.)]);
                line(frame, &[(5., 10.), (15., 10.)]);
                line(frame, &[(8., 7.), (5., 10.), (8., 13.)]);
                line(frame, &[(12., 7.), (15., 10.), (12., 13.)]);
            }
            Icon::Loop => {
                line(frame, &[(12., 2.), (16., 5.), (12., 8.)]);
                line(frame, &[(16., 5.), (5., 5.), (3., 7.), (3., 10.)]);
                line(frame, &[(8., 12.), (4., 15.), (8., 18.)]);
                line(frame, &[(4., 15.), (15., 15.), (17., 13.), (17., 10.)]);
            }
            Icon::Magnet => {
                frame.stroke(
                    &Path::new(|p| {
                        p.move_to(Point::new(4., 3.));
                        p.line_to(Point::new(4., 10.));
                        p.bezier_curve_to(
                            Point::new(4., 18.),
                            Point::new(16., 18.),
                            Point::new(16., 10.),
                        );
                        p.line_to(Point::new(16., 3.));
                    }),
                    stroke.with_width(3.),
                );
            }
            Icon::Close => {
                line(frame, &[(5., 5.), (15., 15.)]);
                line(frame, &[(5., 15.), (15., 5.)]);
            }
        }
    }
}

impl Icon {
    pub fn view<'a>(self, color: Color) -> Element<'a, Message> {
        canvas(Glyph(self, color)).width(16).height(16).into()
    }
    pub fn tool<'a>(self, label: &'static str, action: Message) -> Element<'a, Message> {
        self.optional_tool(label, Some(action))
    }
    pub fn optional_tool<'a>(
        self,
        label: &'static str,
        action: Option<Message>,
    ) -> Element<'a, Message> {
        let play = matches!(self, Self::Play | Self::Pause);
        let icon = self.view(if action.is_none() {
            style::MUTED
        } else if play {
            style::BACKGROUND
        } else {
            style::TEXT
        });
        let button = button(icon)
            .width(style::CONTROL)
            .height(style::CONTROL)
            .padding(7)
            .style(if play { style::primary } else { style::ghost })
            .on_press_maybe(action);
        Self::labelled(button, label)
    }
    /// A tool that stays on until pressed again.
    pub fn toggle<'a>(
        self,
        label: &'static str,
        on: bool,
        action: Message,
    ) -> Element<'a, Message> {
        let icon = self.view(if on { style::ACCENT } else { style::MUTED });
        let button = button(icon)
            .width(style::CONTROL)
            .height(style::CONTROL)
            .padding(7)
            .style(style::nav(on))
            .on_press(action);
        Self::labelled(button, label)
    }
    fn labelled<'a>(
        button: button::Button<'a, Message>,
        label: &'static str,
    ) -> Element<'a, Message> {
        let act = match label {
            "Play" | "Pause" => Some(Act::PlayPause),
            "Go to start" => Some(Act::ToStart),
            "Loop" => Some(Act::Loop),
            "Split at playhead" => Some(Act::Split),
            "Delete clip" => Some(Act::Delete),
            "Snapping" => Some(Act::Snap),
            "Zoom in" => Some(Act::ZoomIn),
            "Zoom out" => Some(Act::ZoomOut),
            "Fit project" => Some(Act::Fit),
            _ => None,
        };
        tooltip(
            container(button).id(label),
            text(act.map_or_else(|| label.to_owned(), |act| hint(label, act))).size(style::SMALL),
            tooltip::Position::Top,
        )
        .style(style::card)
        .padding(6)
        .gap(5)
        .into()
    }
}

//! The settings inside a rack device: an EQ drawn as its response, with bands to drag, and knobs
//! with typed values for the others. Every control reads and writes the same units.

use crate::{Adjust, Message, Studio, knob, media, style, timeline};
use cueframe_core::devices::{Band, Compressor, Delay, Equalizer, Limiter, Reverb, Shape, Utility};
use cueframe_core::{Effects, Stage, Track};
use iced::mouse;
use iced::widget::canvas::{self, Event, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{Space, button, column, row, text, text_input};
use iced::{Alignment, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use std::ops::RangeInclusive;
use std::time::Instant;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Frequency,
    Gain,
    Q,
    Output,
    Threshold,
    Ratio,
    Knee,
    Attack,
    Release,
    Makeup,
    Ceiling,
    Drive,
    Recovery,
    Level,
    Pan,
    Width,
    Decay,
    RoomDamping,
    RoomMix,
    Time,
    Feedback,
    EchoDamping,
    EchoMix,
}

#[derive(Clone, Debug)]
pub enum Action {
    Open(Option<Stage>),
    Pick(usize),
    /// A band dragged to a frequency and gain.
    Drag(usize, f32, f32),
    Turn(Field, f32),
    Done,
    Typed(Field, String),
    Enter(Field),
    Shape(Shape),
    Add(f32, f32),
    Remove(usize),
    Toggle,
    Reset,
    PingPong,
    /// Takes an added device out of the rack.
    TakeOut,
}

const fn fields(stage: Stage) -> &'static [Field] {
    match stage {
        Stage::Cleanup => &[],
        Stage::Equalizer => &[Field::Frequency, Field::Gain, Field::Q, Field::Output],
        Stage::Compressor => &[
            Field::Threshold,
            Field::Ratio,
            Field::Knee,
            Field::Attack,
            Field::Release,
            Field::Makeup,
        ],
        Stage::Limiter => &[Field::Drive, Field::Ceiling, Field::Recovery],
        Stage::Utility => &[Field::Level, Field::Pan, Field::Width],
        Stage::Reverb => &[Field::Decay, Field::RoomDamping, Field::RoomMix],
        Stage::Delay => &[
            Field::Time,
            Field::Feedback,
            Field::EchoDamping,
            Field::EchoMix,
        ],
    }
}

impl Field {
    const fn name(self) -> &'static str {
        match self {
            Self::Frequency => "Frequency",
            Self::Gain | Self::Level => "Gain",
            Self::Q => "Q",
            Self::Output => "Output",
            Self::Threshold => "Threshold",
            Self::Ratio => "Ratio",
            Self::Knee => "Knee",
            Self::Attack => "Attack",
            Self::Release | Self::Recovery => "Release",
            Self::Makeup => "Makeup",
            Self::Ceiling => "Ceiling",
            Self::Drive => "Input",
            Self::Pan => "Pan",
            Self::Width => "Width",
            Self::Decay => "Decay",
            Self::RoomDamping | Self::EchoDamping => "Damping",
            Self::RoomMix | Self::EchoMix => "Mix",
            Self::Time => "Time",
            Self::Feedback => "Feedback",
        }
    }

    /// The unit, the range in the project's units, how many of the shown unit make one of those,
    /// and the decimals shown.
    const fn shown(self) -> (&'static str, RangeInclusive<f32>, f32, usize) {
        match self {
            Self::Frequency => ("Hz", Band::FREQUENCY_HZ, 1.0, 0),
            Self::Gain => ("dB", Band::GAIN_DB, 1.0, 1),
            Self::Q => ("", Band::Q, 1.0, 2),
            Self::Output => ("dB", Equalizer::OUTPUT_DB, 1.0, 1),
            Self::Threshold => ("dB", Compressor::THRESHOLD_DB, 1.0, 1),
            Self::Ratio => (": 1", Compressor::RATIO, 1.0, 1),
            Self::Knee => ("dB", Compressor::KNEE_DB, 1.0, 1),
            Self::Attack => ("ms", Compressor::ATTACK_MS, 1.0, 1),
            Self::Release => ("ms", Compressor::RELEASE_MS, 1.0, 0),
            Self::Makeup => ("dB", Compressor::MAKEUP_DB, 1.0, 1),
            Self::Ceiling => ("dB", Limiter::CEILING_DB, 1.0, 1),
            Self::Drive => ("dB", Limiter::INPUT_DB, 1.0, 1),
            Self::Recovery => ("ms", Limiter::RELEASE_MS, 1.0, 0),
            Self::Level => ("dB", Utility::GAIN_DB, 1.0, 1),
            Self::Pan => ("L / R", Utility::PAN, 100.0, 0),
            Self::Width => ("%", Utility::WIDTH, 100.0, 0),
            Self::Decay => ("s", Reverb::DECAY_S, 1.0, 1),
            Self::RoomDamping => ("Hz", Reverb::DAMPING_HZ, 1.0, 0),
            Self::RoomMix => ("%", Reverb::MIX, 100.0, 0),
            Self::Time => ("ms", Delay::TIME_MS, 1.0, 0),
            Self::Feedback => ("%", Delay::FEEDBACK, 100.0, 0),
            Self::EchoDamping => ("Hz", Delay::DAMPING_HZ, 1.0, 0),
            Self::EchoMix => ("%", Delay::MIX, 100.0, 0),
        }
    }

    /// Frequencies, times, Q and ratios turn by proportion, so low values are as easy to set.
    const fn proportional(self) -> bool {
        matches!(
            self,
            Self::Frequency
                | Self::Q
                | Self::Ratio
                | Self::Attack
                | Self::Release
                | Self::Recovery
                | Self::Decay
                | Self::RoomDamping
                | Self::Time
                | Self::EchoDamping
        )
    }

    /// Where a value sits on a knob, 0 to 1, or −1 to 1 around an even middle.
    fn turned(self, value: f32) -> f32 {
        let (_, range, ..) = self.shown();
        let (low, high) = range.into_inner();
        let part = if self.proportional() {
            (value / low).ln() / (high / low).ln()
        } else {
            (value - low) / (high - low)
        };
        if low < 0.0 && high > 0.0 {
            part * 2.0 - 1.0
        } else {
            part
        }
    }

    fn value(self, turned: f32) -> f32 {
        let (_, range, scale, decimals) = self.shown();
        let (low, high) = range.into_inner();
        let part = if low < 0.0 && high > 0.0 {
            turned.midpoint(1.0)
        } else {
            turned
        };
        let value = if self.proportional() {
            low * (high / low).powf(part)
        } else {
            low + part * (high - low)
        };
        let grid = 10f32.powi(decimals as i32) * scale;
        ((value * grid).round() / grid).clamp(low, high)
    }

    fn write(self, value: f32) -> String {
        let (_, _, scale, decimals) = self.shown();
        // Adding zero turns −0 into 0.
        let grid = 10f32.powi(decimals as i32);
        let value = (value * scale * grid).round() / grid + 0.0;
        format!("{value:.decimals$}")
    }

    fn read(self, typed: &str) -> Result<f32, String> {
        let (unit, range, scale, _) = self.shown();
        let typed = typed.trim().to_lowercase().replace(',', ".");
        let typed = typed.replace('−', "-");
        let (number, thousand) = match (self, typed.trim_end_matches("hz").trim().strip_suffix('k'))
        {
            (Self::Frequency | Self::RoomDamping | Self::EchoDamping, Some(number)) => {
                (number.to_owned(), 1_000.0)
            }
            _ => (
                typed
                    .trim_end_matches(&unit.to_lowercase())
                    .trim()
                    .to_owned(),
                1.0,
            ),
        };
        let value = number.trim().parse::<f32>().ok();
        value
            .map(|value| value * thousand / scale)
            .filter(|value| range.contains(value))
            .ok_or_else(|| {
                format!(
                    "{} goes from {} to {} {unit}.",
                    self.name(),
                    self.write(*range.start()),
                    self.write(*range.end())
                )
            })
    }

    fn get(self, effects: &Effects, band: usize) -> f32 {
        let equalizer = effects.equalizer();
        let band = equalizer.bands.get(band).copied();
        let band = band.unwrap_or(Band::new(Shape::Bell, 1_000.0, 0.0, 1.0));
        let (compressor, limiter) = (effects.compressor(), effects.limiter());
        let (utility, room, echo) = (effects.utility(), effects.reverb(), effects.delay());
        match self {
            Self::Frequency => band.frequency_hz,
            Self::Gain => band.gain_db,
            Self::Q => band.q,
            Self::Output => equalizer.output_db,
            Self::Threshold => compressor.threshold_db,
            Self::Ratio => compressor.ratio,
            Self::Knee => compressor.knee_db,
            Self::Attack => compressor.attack_ms,
            Self::Release => compressor.release_ms,
            Self::Makeup => compressor.makeup_db,
            Self::Ceiling => limiter.ceiling_db,
            Self::Drive => limiter.input_db,
            Self::Recovery => limiter.release_ms,
            Self::Level => utility.gain_db,
            Self::Pan => utility.pan,
            Self::Width => utility.width,
            Self::Decay => room.decay_s,
            Self::RoomDamping => room.damping_hz,
            Self::RoomMix => room.mix,
            Self::Time => echo.time_ms,
            Self::Feedback => echo.feedback,
            Self::EchoDamping => echo.damping_hz,
            Self::EchoMix => echo.mix,
        }
    }

    fn set(self, effects: &mut Effects, index: usize, value: f32) {
        let mut equalizer = effects.equalizer();
        let (mut compressor, mut limiter) = (effects.compressor(), effects.limiter());
        let mut utility = effects.utility();
        let (mut room, mut echo) = (effects.reverb(), effects.delay());
        let mut unused = 0.0;
        let band = equalizer.bands.get_mut(index);
        let place = match self {
            Self::Frequency => band.map_or(&mut unused, |band| &mut band.frequency_hz),
            Self::Gain => band.map_or(&mut unused, |band| &mut band.gain_db),
            Self::Q => band.map_or(&mut unused, |band| &mut band.q),
            Self::Output => &mut equalizer.output_db,
            Self::Threshold => &mut compressor.threshold_db,
            Self::Ratio => &mut compressor.ratio,
            Self::Knee => &mut compressor.knee_db,
            Self::Attack => &mut compressor.attack_ms,
            Self::Release => &mut compressor.release_ms,
            Self::Makeup => &mut compressor.makeup_db,
            Self::Ceiling => &mut limiter.ceiling_db,
            Self::Drive => &mut limiter.input_db,
            Self::Recovery => &mut limiter.release_ms,
            Self::Level => &mut utility.gain_db,
            Self::Pan => &mut utility.pan,
            Self::Width => &mut utility.width,
            Self::Decay => &mut room.decay_s,
            Self::RoomDamping => &mut room.damping_hz,
            Self::RoomMix => &mut room.mix,
            Self::Time => &mut echo.time_ms,
            Self::Feedback => &mut echo.feedback,
            Self::EchoDamping => &mut echo.damping_hz,
            Self::EchoMix => &mut echo.mix,
        };
        *place = value;
        match self {
            Self::Frequency | Self::Gain | Self::Q | Self::Output => {
                effects.devices.equalizer = Some(equalizer);
            }
            Self::Ceiling | Self::Drive | Self::Recovery => effects.devices.limiter = Some(limiter),
            Self::Level | Self::Pan | Self::Width => effects.devices.utility = Some(utility),
            Self::Decay | Self::RoomDamping | Self::RoomMix => effects.devices.reverb = Some(room),
            Self::Time | Self::Feedback | Self::EchoDamping | Self::EchoMix => {
                effects.devices.delay = Some(echo);
            }
            _ => effects.devices.compressor = Some(compressor),
        }
    }
}

/// Whether a device has anything to set. Cleanup only removes a constant offset.
pub const fn editable(stage: Stage) -> bool {
    !fields(stage).is_empty()
}

const fn shape_name(shape: Shape) -> &'static str {
    match shape {
        Shape::LowCut => "Low cut",
        Shape::LowShelf => "Low shelf",
        Shape::Bell => "Bell",
        Shape::Notch => "Notch",
        Shape::HighShelf => "High shelf",
        Shape::HighCut => "High cut",
    }
}

impl Studio {
    /// The open device and the rack it is in.
    fn device(&self) -> Option<(Uuid, Stage, Effects)> {
        let id = self.track_editor?;
        let stage = self.rack.open?;
        let effects = self.shown().track(id).ok()?.effects.clone()?;
        Some((id, stage, effects))
    }

    pub(super) fn device_action(&mut self, action: Action) {
        if let Action::Open(stage) = action {
            self.rack.open = stage;
            self.rack.band = 0;
            self.rack.typed = None;
            return;
        }
        let Some((id, stage, mut effects)) = self.device() else {
            return;
        };
        let band = self.rack.band;
        let live = matches!(action, Action::Drag(..) | Action::Turn(..));
        match action {
            Action::Open(_) => {}
            Action::Pick(band) => {
                (self.rack.band, self.rack.typed) = (band, None);
                return;
            }
            Action::Done => {
                self.finish_adjusting();
                return;
            }
            Action::Typed(field, typed) => {
                self.rack.typed = Some((field, typed));
                return;
            }
            Action::Enter(field) => {
                let Some((_, typed)) = self.rack.typed.clone().filter(|(at, _)| *at == field)
                else {
                    return;
                };
                match field.read(&typed) {
                    Ok(value) => field.set(&mut effects, band, value),
                    Err(error) => {
                        self.notice = Some(error);
                        return;
                    }
                }
            }
            Action::Drag(index, frequency_hz, gain_db) => {
                self.rack.band = index;
                Field::Frequency.set(&mut effects, index, frequency_hz);
                Field::Gain.set(&mut effects, index, gain_db);
            }
            Action::Turn(field, value) => field.set(&mut effects, band, value),
            Action::Shape(shape) => {
                let mut equalizer = effects.equalizer();
                if let Some(band) = equalizer.bands.get_mut(band) {
                    *band = Band::new(shape, band.frequency_hz, band.gain_db, band.q);
                }
                effects.devices.equalizer = Some(equalizer);
            }
            Action::Add(frequency_hz, gain_db) => {
                let mut equalizer = effects.equalizer();
                self.rack.band = equalizer.bands.len().min(Equalizer::MAX_BANDS - 1);
                equalizer
                    .bands
                    .push(Band::new(Shape::Bell, frequency_hz, gain_db, 1.0));
                effects.devices.equalizer = Some(equalizer);
            }
            Action::Remove(index) => {
                let mut equalizer = effects.equalizer();
                if index < equalizer.bands.len() {
                    equalizer.bands.remove(index);
                }
                self.rack.band = band.min(equalizer.bands.len().saturating_sub(1));
                effects.devices.equalizer = Some(equalizer);
            }
            Action::Toggle => effects.toggle(stage),
            Action::PingPong => {
                let delay = effects.delay();
                effects.devices.delay = Some(Delay {
                    ping_pong: !delay.ping_pong,
                    ..delay
                });
            }
            Action::TakeOut => {
                effects.remove(stage);
                self.rack.open = None;
            }
            Action::Reset => {
                effects.reset(stage);
                self.rack.band = 0;
            }
        }
        self.rack.typed = None;
        // Setting a device that is not in the rack yet puts it there.
        if !effects.order.contains(&stage) && effects.edited(stage) {
            effects.toggle(stage);
        }
        self.adjust(Adjust::Effects(id, effects));
        if !live {
            self.finish_adjusting();
        }
    }

    /// The open device in place of the rack.
    pub(super) fn device_view(&self, track: &Track) -> Option<Element<'_, Message>> {
        let stage = self.rack.open?;
        let effects = track.effects.as_ref()?;
        let send = |action| Message::Device(action);
        let enabled = effects.enabled(stage);
        let dry = self.rack.dry == Some(track.id);
        let mut header = row![
            button(text("‹ Rack").size(12))
                .style(style::ghost)
                .on_press(send(Action::Open(None))),
            text(format!(
                "{} · {}",
                style::fit(&track.name, 145., 14.),
                stage.name()
            ))
            .font(style::BOLD)
            .size(14),
            button(text(if enabled { "On" } else { "Bypassed" }).size(11))
                .style(style::chip(enabled))
                .on_press(send(Action::Toggle)),
            button(text(if dry { "Hear effects" } else { "Compare dry" }).size(11))
                .style(style::chip(dry))
                .on_press(Message::Rack(crate::rack::Action::Dry(track.id))),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if effects.edited(stage) {
            header = header.push(
                button(text(format!("Reset to {}", effects.preset.name())).size(12))
                    .style(style::ghost)
                    .on_press(send(Action::Reset)),
            );
        }
        if stage == Stage::Delay {
            let on = effects.delay().ping_pong;
            header = header.push(
                button(text("Ping-pong").size(11))
                    .style(style::chip(on))
                    .on_press(send(Action::PingPong)),
            );
        }
        if stage.added() {
            header = header.push(
                button(text("Take out").size(12))
                    .style(style::ghost)
                    .on_press(send(Action::TakeOut)),
            );
        }
        header = header.push(Space::new().width(Length::Fill));
        if let Some(shown) = self.reduction(track.id, stage) {
            header = header.push(shown);
        }
        header =
            header.push(crate::icon::Icon::Close.tool("Close rack", Message::TrackEditor(None)));
        let body = match stage {
            Stage::Equalizer => self.equalizer_view(effects),
            _ => row(fields(stage).iter().map(|field| self.dial(effects, *field)))
                .spacing(10)
                .into(),
        };
        Some(column![header, body].spacing(8).into())
    }

    /// How far the compressor or limiter turns the sound down now.
    fn reduction(&self, track: Uuid, stage: Stage) -> Option<Element<'_, Message>> {
        let which = match stage {
            Stage::Compressor => 0,
            Stage::Limiter => 1,
            _ => return None,
        };
        let playing = self.playing.as_ref();
        let meter = playing.and_then(|playing| playing.levels.track(track));
        let reduction = meter.map_or(0.0, |meter| meter.reduction[which]);
        let bar = canvas::Canvas::new(Reduction(reduction / 24.0))
            .width(120)
            .height(6);
        Some(
            row![
                style::label("Gain reduction"),
                bar,
                text(if reduction < 0.05 {
                    "0.0 dB".into()
                } else {
                    format!("−{reduction:.1} dB")
                })
                .size(12)
                .width(58)
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// A knob and the same value to type.
    fn dial<'a>(&self, effects: &Effects, field: Field) -> Element<'a, Message> {
        let value = field.get(effects, self.rack.band);
        let mut plain = effects.clone();
        if let Some(stage) = self.rack.open {
            plain.reset(stage);
        }
        let (unit, range, ..) = field.shown();
        let min = if *range.start() < 0.0 && *range.end() > 0.0 {
            -1.0
        } else {
            0.0
        };
        let turn = move |turned| Message::Device(Action::Turn(field, field.value(turned)));
        let reset = field.turned(field.get(&plain, self.rack.band));
        column![
            canvas::Canvas::new(knob::Knob {
                value: field.turned(value),
                min,
                reset,
                enabled: true,
                turned: Box::new(turn),
                released: Message::Device(Action::Done),
                menu: turn(reset),
                live: None,
            })
            .width(46)
            .height(46),
            style::label(field.name()),
            self.typed_value(effects, field),
            style::label(unit),
        ]
        .spacing(2)
        .align_x(Alignment::Center)
        .width(82)
        .into()
    }

    fn typed_value<'a>(&self, effects: &Effects, field: Field) -> Element<'a, Message> {
        let value = self
            .rack
            .typed
            .as_ref()
            .filter(|(typed, _)| *typed == field)
            .map_or_else(
                || field.write(field.get(effects, self.rack.band)),
                |(_, typed)| typed.clone(),
            );
        text_input("", &value)
            .id(format!("device-{}", field.name()))
            .size(12)
            .width(62)
            .on_input(move |typed| Message::Device(Action::Typed(field, typed)))
            .on_submit(Message::Device(Action::Enter(field)))
            .into()
    }

    fn equalizer_view(&self, effects: &Effects) -> Element<'_, Message> {
        let equalizer = effects.equalizer();
        let picked = self.rack.band;
        let mut side = column![].spacing(6).width(330);
        if let Some(band) = equalizer.bands.get(picked) {
            let shapes = Shape::ALL.into_iter().map(|shape| {
                button(text(shape_name(shape)).size(11))
                    .padding([3, 6])
                    .style(style::nav(band.shape == shape))
                    .on_press(Message::Device(Action::Shape(shape)))
                    .into()
            });
            side = side.push(row(shapes).spacing(2).wrap().vertical_spacing(2));
            let mut values = row![].spacing(8).align_y(Alignment::Center);
            for field in fields(Stage::Equalizer) {
                if *field == Field::Gain && !band.shape.has_gain() {
                    continue;
                }
                let (unit, ..) = field.shown();
                let name = if unit.is_empty() {
                    field.name().to_owned()
                } else {
                    format!("{} {unit}", field.name())
                };
                values = values.push(
                    column![style::label(name), self.typed_value(effects, *field)].spacing(2),
                );
            }
            side = side.push(values);
            side = side.push(
                button(text(format!("Remove band {}", picked + 1)).size(12))
                    .style(style::ghost)
                    .on_press(Message::Device(Action::Remove(picked))),
            );
        } else {
            side = side.push(style::label("Double-click the graph to add a band."));
        }
        row![
            canvas::Canvas::new(Graph {
                equalizer,
                picked,
                enabled: effects.enabled(Stage::Equalizer),
            })
            .width(Length::Fill)
            .height(128),
            side
        ]
        .spacing(16)
        .into()
    }
}

struct Reduction(f32);

impl canvas::Program<Message> for Reduction {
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
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), style::LINE);
        let width = bounds.width * self.0.clamp(0.0, 1.0);
        // From the right: it grows as the sound is turned down.
        frame.fill_rectangle(
            Point::new(bounds.width - width, 0.0),
            Size::new(width, bounds.height),
            style::WARNING,
        );
        vec![frame.into_geometry()]
    }
}

/// The EQ's response over frequency, with a numbered handle for each band.
struct Graph {
    equalizer: Equalizer,
    picked: usize,
    enabled: bool,
}

const LOW_HZ: f32 = 20.0;
const HIGH_HZ: f32 = 20_000.0;
const REACH_DB: f32 = 18.0;
const HANDLE: f32 = 9.0;

fn x_of(hz: f32, width: f32) -> f32 {
    (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln() * width
}

fn hz_at(x: f32, width: f32) -> f32 {
    let hz = LOW_HZ * (HIGH_HZ / LOW_HZ).powf((x / width).clamp(0.0, 1.0));
    hz.round().clamp(LOW_HZ, HIGH_HZ)
}

fn y_of(db: f32, height: f32) -> f32 {
    (0.5 - db.clamp(-REACH_DB, REACH_DB) / (2.0 * REACH_DB)) * height
}

fn db_at(y: f32, height: f32) -> f32 {
    let db = (0.5 - y / height) * 2.0 * REACH_DB;
    (db.clamp(-REACH_DB, REACH_DB) * 10.0).round() / 10.0
}

impl Graph {
    fn handle(band: &Band, size: Size) -> Point {
        let db = if band.shape.has_gain() {
            band.gain_db
        } else {
            0.0
        };
        Point::new(
            x_of(band.frequency_hz, size.width),
            y_of(db, size.height).clamp(HANDLE, size.height - HANDLE),
        )
    }

    fn hit(&self, at: Point, size: Size) -> Option<usize> {
        let distance = |index: usize| Self::handle(&self.equalizer.bands[index], size).distance(at);
        (0..self.equalizer.bands.len())
            .filter(|index| distance(*index) <= HANDLE + 4.0)
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
    }
}

#[derive(Default)]
struct Held {
    /// The band held and the pointer's distance from its handle.
    band: Option<(usize, iced::Vector)>,
    moved: bool,
    pressed: Option<(Point, Instant)>,
}

impl canvas::Program<Message> for Graph {
    type State = Held;

    fn update(
        &self,
        state: &mut Held,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let size = bounds.size();
        let send = |action| Some(canvas::Action::publish(Message::Device(action)).and_capture());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let at = cursor.position_in(bounds)?;
                if let Some(index) = self.hit(at, size) {
                    let handle = Self::handle(&self.equalizer.bands[index], size);
                    state.band = Some((index, at - handle));
                    state.moved = false;
                    return send(Action::Pick(index));
                }
                let now = Instant::now();
                let again = state.pressed.is_some_and(|(place, when)| {
                    place.distance(at) < 6.0 && when.elapsed() <= timeline::TWICE
                });
                state.pressed = (!again).then_some((at, now));
                if again {
                    return send(Action::Add(
                        hz_at(at.x, size.width),
                        db_at(at.y, size.height),
                    ));
                }
                Some(canvas::Action::capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                let index = self.hit(cursor.position_in(bounds)?, size)?;
                send(Action::Remove(index))
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (index, grip) = state.band?;
                let band = self.equalizer.bands.get(index)?;
                let at = cursor.position_from(bounds.position())? - grip;
                let gain_db = if band.shape.has_gain() {
                    db_at(at.y, size.height)
                } else {
                    band.gain_db
                };
                state.moved = true;
                send(Action::Drag(index, hz_at(at.x, size.width), gain_db))
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.band.take()?;
                state
                    .moved
                    .then(|| canvas::Action::publish(Message::Device(Action::Done)))
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _: &Held,
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        frame.fill_rectangle(Point::ORIGIN, size, style::BACKGROUND);
        let faint = Color {
            a: 0.6,
            ..style::LINE
        };
        let label = |frame: &mut Frame, content: String, position| {
            frame.fill_text(Text {
                content,
                position,
                color: style::MUTED,
                size: 10.0.into(),
                ..Text::default()
            });
        };
        for (hz, name) in [
            (50.0, "50"),
            (100.0, "100"),
            (200.0, "200"),
            (500.0, "500"),
            (1_000.0, "1k"),
            (2_000.0, "2k"),
            (5_000.0, "5k"),
            (10_000.0, "10k"),
        ] {
            let x = x_of(hz, size.width);
            frame.fill_rectangle(Point::new(x, 0.0), Size::new(1.0, size.height), faint);
            label(
                &mut frame,
                name.into(),
                Point::new(x + 3.0, size.height - 14.0),
            );
        }
        for db in [-12.0_f32, 0.0, 12.0] {
            let y = y_of(db, size.height);
            frame.fill_rectangle(Point::new(0.0, y), Size::new(size.width, 1.0), faint);
            label(&mut frame, format!("{db:+.0}"), Point::new(3.0, y - 12.0));
        }
        let steps = (size.width / 2.0).ceil().max(2.0) as usize;
        let at = |step: usize| step as f32 / steps as f32 * size.width;
        let frequencies: Vec<f32> = (0..=steps)
            .map(|step| LOW_HZ * (HIGH_HZ / LOW_HZ).powf(step as f32 / steps as f32))
            .collect();
        let response =
            cueframe_audio::tone::response(&self.equalizer, &frequencies, media::RATE as f32);
        let curve = Path::new(|path| {
            for (step, db) in response.iter().enumerate() {
                let point = Point::new(at(step), y_of(*db, size.height));
                if step == 0 {
                    path.move_to(point);
                } else {
                    path.line_to(point);
                }
            }
        });
        let color = if self.enabled {
            style::ACCENT
        } else {
            style::MUTED
        };
        frame.stroke(&curve, Stroke::default().with_color(color).with_width(2.0));
        for (index, band) in self.equalizer.bands.iter().enumerate() {
            let center = Self::handle(band, size);
            let picked = index == self.picked;
            frame.fill(&Path::circle(center, HANDLE), style::PANEL);
            frame.stroke(
                &Path::circle(center, HANDLE),
                Stroke::default()
                    .with_color(if picked { style::TEXT } else { color })
                    .with_width(if picked { 2.0 } else { 1.5 }),
            );
            frame.fill_text(Text {
                content: (index + 1).to_string(),
                position: Point::new(center.x - 3.0, center.y - 7.0),
                color: style::TEXT,
                size: 11.0.into(),
                ..Text::default()
            });
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Held,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.band.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let over = cursor
            .position_in(bounds)
            .and_then(|at| self.hit(at, bounds.size()));
        if over.is_some() {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::{Desk, finished_cut};
    use cueframe_core::Preset;
    use iced::Vector;

    #[test]
    fn knobs_and_typing_agree_on_every_value() {
        let effects = Effects::new(Preset::Podcast);
        for stage in Stage::ALL {
            for &field in fields(stage) {
                let (_, range, ..) = field.shown();
                for value in [*range.start(), field.get(&effects, 1), *range.end()] {
                    let turned = field.value(field.turned(value));
                    let typed = field.read(&field.write(value)).unwrap();
                    let close = |other: f32| (other - value).abs() <= value.abs() * 0.01 + 0.05;
                    assert!(
                        close(turned) && close(typed),
                        "{field:?} {value} {turned} {typed}"
                    );
                    let mut changed = effects.clone();
                    field.set(&mut changed, 1, value);
                    assert!(close(field.get(&changed, 1)), "{field:?}");
                    changed.validate().unwrap();
                }
            }
        }
        assert_eq!(Field::Frequency.read("3.5k"), Ok(3_500.0));
        assert_eq!(Field::Frequency.read("120 Hz"), Ok(120.0));
        for refused in ["30k", "5", "nan", "inf", "high"] {
            assert!(Field::Frequency.read(refused).is_err(), "{refused}");
        }
    }

    fn opened(stage: Stage) -> Desk {
        let mut desk = Desk::new(finished_cut(), iced::Size::new(1440., 900.));
        let id = desk.studio.session.project().tracks[1].id;
        desk.apply(vec![Message::TrackEditor(Some(id))]);
        desk.click("Podcast");
        desk.apply(vec![Message::Device(Action::Open(Some(stage)))]);
        desk
    }

    fn effects(desk: &Desk) -> Effects {
        let track = &desk.studio.session.project().tracks[1];
        track.effects.clone().unwrap()
    }

    #[test]
    fn eq_bands_are_dragged_typed_added_and_removed_one_step_each() {
        let mut desk = opened(Stage::Equalizer);
        let before = effects(&desk);
        let graph = desk.at("Remove band 1");
        let first = desk.at("‹ Rack");
        // The graph fills the rack left of the band's fields.
        let (left, width) = (first.x, desk.at("Low cut").x - 16.0 - first.x);
        let height = 128.0;
        let top = desk.at("Low cut").y - 3.0;
        assert!(graph.y > top);
        let handle = |hz, db| Point::new(left + x_of(hz, width), top + y_of(db, height));
        let from = handle(350.0, -2.0);
        desk.drag(from, &[from + Vector::new(30.0, 10.0), handle(700.0, 6.0)]);
        let band = effects(&desk).equalizer().bands[2];
        assert!((band.frequency_hz / 700.0 - 1.0).abs() < 0.05, "{band:?}");
        assert!((band.gain_db - 6.0).abs() < 0.5, "{band:?}");
        assert_eq!(effects(&desk).compressor(), before.compressor());

        let field = desk.at("device-Q").center();
        desk.double_click(field);
        desk.typed("2.5");
        desk.key(iced::keyboard::key::Named::Enter);
        assert_eq!(effects(&desk).equalizer().bands[2].q, 2.5);

        desk.double_click(handle(6_000.0, 10.0));
        assert_eq!(effects(&desk).equalizer().bands.len(), 5);
        desk.click("Remove band 5");
        assert_eq!(effects(&desk).equalizer().bands.len(), 4);
        for _ in 0..4 {
            desk.click("Undo");
        }
        assert_eq!(effects(&desk), before, "one step for each");
        assert_eq!(desk.studio.rack.open, Some(Stage::Equalizer), "still open");
    }

    #[test]
    fn one_device_is_reset_and_bypassed_without_touching_the_others() {
        let mut desk = opened(Stage::Compressor);
        let before = effects(&desk);
        let field = desk.at("device-Ratio").center();
        desk.double_click(field);
        desk.typed("8");
        desk.key(iced::keyboard::key::Named::Enter);
        assert_eq!(effects(&desk).compressor().ratio, 8.0);
        desk.click("On");
        assert!(!effects(&desk).enabled(Stage::Compressor));
        desk.click("Bypassed");
        desk.click("Reset to Podcast");
        assert_eq!(effects(&desk), before);

        let field = desk.at("device-Attack").center();
        desk.double_click(field);
        desk.typed("900");
        desk.key(iced::keyboard::key::Named::Enter);
        let notice = desk.studio.notice.take().unwrap();
        assert!(
            notice.contains("Attack goes from 0.1 to 200.0 ms"),
            "{notice}"
        );
        assert_eq!(effects(&desk), before);

        // Utility joins the rack when it is first set.
        desk.click("‹ Rack");
        desk.click("+ Utility");
        let field = desk.at("device-Width").center();
        desk.double_click(field);
        desk.typed("50");
        desk.key(iced::keyboard::key::Named::Enter);
        assert!(effects(&desk).enabled(Stage::Utility));
        assert_eq!(effects(&desk).utility().width, 0.5);

        // A room comes in before the limiter, with its settings open, and leaves in one step.
        desk.click("‹ Rack");
        let before = effects(&desk);
        desk.click("+ Delay");
        desk.click("Ping-pong");
        let field = desk.at("device-Time").center();
        desk.double_click(field);
        desk.typed("450");
        desk.key(iced::keyboard::key::Named::Enter);
        let delay = effects(&desk).delay();
        assert!(delay.ping_pong && (delay.time_ms - 450.0).abs() < 1e-3);
        let order = effects(&desk).order;
        let place = |stage| order.iter().position(|item| *item == stage);
        assert!(place(Stage::Delay) < place(Stage::Limiter));
        desk.click("Take out");
        assert_eq!(effects(&desk), before);
    }
}

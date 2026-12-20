//! Studio in a window that exists only in memory, for tests: the real view, laid out at a real
//! size, driven by pointer and keyboard events. Nothing here opens a window, a microphone, a
//! dialog or a network connection, and a control counts as reachable only where it is drawn.

use super::{Message, Studio, heard, session, style};
use cueframe_core::{
    Asset, AssetKind, Clip, Command, Media, Micros, Performance, Project, Speaker, TrackKind,
};
use iced::advanced::renderer::Headless;
use iced::advanced::widget::operation::{Focusable, Operation, Outcome, Scrollable};
use iced::futures::StreamExt;
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::{Event, Point, Rectangle, Size, Vector, mouse, widget::Id};
use iced_runtime::{Action, UserInterface, user_interface::Cache};
use std::sync::Arc;
use uuid::Uuid;

pub const S: Micros = 1_000_000;

/// A label, control or named area, and the part of it that is actually drawn.
#[derive(Clone, Debug)]
pub struct Found {
    pub name: String,
    pub bounds: Rectangle,
    visible: Option<Rectangle>,
    pub focused: bool,
}

impl Found {
    /// Drawn whole: not cut off by the window, its panel or a scrolled area.
    pub fn whole(&self) -> bool {
        self.visible.is_some_and(|seen| {
            seen.width > 1.0
                && seen.height > 1.0
                && self.bounds.width - seen.width < 1.5
                && self.bounds.height - seen.height < 1.5
        })
    }
}

/// Walks the widget tree collecting what is on screen, narrowing the visible area at each
/// container the way drawing does.
struct Survey {
    found: Vec<Found>,
    clip: Vec<Option<Rectangle>>,
    scrolled: Vector,
    entering: Option<(Rectangle, Vector)>,
}

impl Survey {
    fn new(size: Size) -> Self {
        Self {
            found: Vec::new(),
            clip: vec![Some(Rectangle::with_size(size))],
            scrolled: Vector::ZERO,
            entering: None,
        }
    }

    fn note(&mut self, name: String, bounds: Rectangle, focused: bool) {
        let bounds = bounds - self.scrolled;
        let visible = self
            .clip
            .last()
            .copied()
            .flatten()
            .and_then(|clip| clip.intersection(&bounds));
        self.found.push(Found {
            name,
            bounds,
            visible,
            focused,
        });
    }
}

fn plain_id(id: &Id) -> String {
    let shown = format!("{id:?}");
    shown.split('"').nth(1).unwrap_or(&shown).to_owned()
}

impl Operation for Survey {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let (bounds, shift) = self
            .entering
            .take()
            .map_or((None, Vector::ZERO), |e| (Some(e.0 - self.scrolled), e.1));
        let outer = self.clip.last().copied().flatten();
        self.clip.push(match bounds {
            Some(bounds) => outer.and_then(|outer| outer.intersection(&bounds)),
            None => outer,
        });
        let scrolled = self.scrolled;
        self.scrolled = scrolled + shift;
        operate(self);
        self.scrolled = scrolled;
        self.clip.pop();
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if let Some(id) = id {
            self.note(plain_id(id), bounds, false);
        }
        self.entering = Some((bounds, Vector::ZERO));
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.entering = Some((bounds, translation));
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let name = id.map_or_else(|| "(field)".to_owned(), plain_id);
        self.note(name, bounds, state.is_focused());
    }

    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.note(text.to_owned(), bounds, false);
    }
}

pub struct Desk {
    pub studio: Studio,
    pub size: Size,
    renderer: iced::Renderer,
    cache: Cache,
    cursor: Point,
    modifiers: Modifiers,
    runtime: tokio::runtime::Runtime,
}

impl Desk {
    pub fn new(project: Project, size: Size) -> Self {
        let mut studio = Studio::with_session(session::Session::in_memory(project));
        studio.window_width = size.width;
        let renderer = iced::futures::executor::block_on(iced::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(16.0),
            Some("tiny-skia"),
        ))
        .expect("the software renderer is built in; without it these checks prove nothing");
        let mut desk = Self {
            studio,
            size,
            renderer,
            cache: Cache::default(),
            cursor: Point::ORIGIN,
            modifiers: Modifiers::empty(),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a runtime for editor tasks"),
        };
        desk.apply(vec![Message::Resized(size.width)]);
        assert!(
            desk.survey()
                .iter()
                .any(|f| f.name == "Story" && f.bounds.width > 10.0),
            "text was not measured: no usable font"
        );
        desk
    }

    /// What the events produce, before Studio acts on it.
    pub fn send(&mut self, events: &[Event]) -> Vec<Message> {
        let mut ui = UserInterface::build(
            self.studio.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut messages = Vec::new();
        let (_, statuses) = ui.update(
            events,
            mouse::Cursor::Available(self.cursor),
            &mut self.renderer,
            &mut iced_runtime::core::clipboard::Null,
            &mut messages,
        );
        self.cache = ui.into_cache();
        for (event, status) in events.iter().zip(statuses) {
            messages.extend(heard(event.clone(), status));
        }
        messages
    }

    /// Lets Studio act on messages, including focus changes and whatever follows at once. Work
    /// that would wait on a disk, a device or the voice engine is left undone.
    pub fn apply(&mut self, messages: Vec<Message>) {
        for message in messages {
            let runtime = self.runtime.handle().clone();
            let guard = runtime.enter();
            let task = self.studio.update(message);
            let mut next = Vec::new();
            if let Some(mut stream) = iced_runtime::task::into_stream(task) {
                let mut waiting = std::task::Context::from_waker(std::task::Waker::noop());
                // What a look at the widgets found comes one poll after it.
                let mut answers = 0;
                loop {
                    match stream.poll_next_unpin(&mut waiting) {
                        std::task::Poll::Ready(Some(Action::Output(message))) => next.push(message),
                        std::task::Poll::Ready(Some(Action::Widget(operation))) => {
                            self.operate(operation);
                            answers += 1;
                        }
                        std::task::Poll::Ready(Some(_)) => {}
                        std::task::Poll::Pending if answers > 0 => answers -= 1,
                        std::task::Poll::Pending | std::task::Poll::Ready(None) => break,
                    }
                }
            }
            drop(guard);
            self.apply(next);
        }
    }

    fn operate(&mut self, operation: Box<dyn Operation>) {
        let mut ui = UserInterface::build(
            self.studio.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let mut next = Some(operation);
        while let Some(mut operation) = next.take() {
            ui.operate(&self.renderer, operation.as_mut());
            if let Outcome::Chain(following) = operation.finish() {
                next = Some(following);
            }
        }
        self.cache = ui.into_cache();
    }

    pub fn survey(&mut self) -> Vec<Found> {
        let mut survey = Survey::new(self.size);
        let mut ui = UserInterface::build(
            self.studio.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.operate(&self.renderer, &mut survey);
        self.cache = ui.into_cache();
        survey.found
    }

    /// The one control with this name that is drawn whole, or why there is none.
    pub fn find(&mut self, name: &str) -> Result<Rectangle, String> {
        let all = self.survey();
        let named: Vec<_> = all.iter().filter(|f| f.name == name).collect();
        match named.iter().find(|f| f.whole()) {
            Some(found) => Ok(found.bounds),
            None if named.is_empty() => Err(format!("“{name}” is not on screen")),
            None => Err(format!(
                "“{name}” is cut off: {:?} shows only {:?}",
                named[0].bounds, named[0].visible
            )),
        }
    }

    #[track_caller]
    pub fn at(&mut self, name: &str) -> Rectangle {
        match self.find(name) {
            Ok(bounds) => bounds,
            Err(problem) => panic!("{problem} at {:?}", self.size),
        }
    }

    pub fn hover(&mut self, to: Point) {
        self.cursor = to;
        let messages = self.send(&[Event::Mouse(mouse::Event::CursorMoved { position: to })]);
        self.apply(messages);
    }

    /// A real click at a point; returns what it asked for without doing it.
    pub fn press(&mut self, at: Point) -> Vec<Message> {
        self.hover(at);
        self.send(&[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ])
    }

    /// What clicking a control asks for, without doing it, so nothing opens a system dialog.
    #[track_caller]
    pub fn asks(&mut self, name: &str) -> Vec<Message> {
        let center = self.at(name).center();
        self.press(center)
    }

    #[track_caller]
    pub fn click(&mut self, name: &str) {
        let messages = self.asks(name);
        assert!(!messages.is_empty(), "“{name}” does nothing when clicked");
        self.apply(messages);
    }

    /// Clicks the topmost of several controls with one name, such as a menu's.
    #[track_caller]
    pub fn click_top(&mut self, name: &str) {
        let found = self.survey().into_iter().rev();
        let top = found.into_iter().find(|f| f.name == name && f.whole());
        let center = top.expect("a control with this name").bounds.center();
        self.click_at(center);
    }

    pub fn click_at(&mut self, at: Point) {
        let messages = self.press(at);
        self.apply(messages);
    }

    pub fn press_down(&mut self, at: Point) {
        self.hover(at);
        let down = self.send(&[Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
        self.apply(down);
    }

    pub fn let_go(&mut self) {
        let up = self.send(&[Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))]);
        self.apply(up);
    }

    /// Press, move through each point, and release, acting on messages as they come.
    pub fn drag(&mut self, from: Point, through: &[Point]) {
        self.press_down(from);
        for point in through {
            self.hover(*point);
        }
        self.let_go();
    }

    pub fn right_click(&mut self, at: Point) {
        self.hover(at);
        let messages = self.send(&[
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Right)),
        ]);
        self.apply(messages);
    }

    pub fn double_click(&mut self, at: Point) {
        self.click_at(at);
        self.click_at(at);
    }

    /// Hold these modifier keys for what follows.
    pub fn hold(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
        let messages = self.send(&[Event::Keyboard(keyboard::Event::ModifiersChanged(
            modifiers,
        ))]);
        self.apply(messages);
    }

    fn strike(&mut self, key: Key, text: Option<&str>) {
        let messages = self.send(&[Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: self.modifiers,
            text: text.map(Into::into),
            repeat: false,
        })]);
        self.apply(messages);
    }

    pub fn key(&mut self, key: Named) {
        // A real space bar types as well.
        self.strike(Key::Named(key), (key == Named::Space).then_some(" "));
    }

    pub fn typed(&mut self, text: &str) {
        for letter in text.chars() {
            let letter = letter.to_string();
            self.strike(Key::Character(letter.as_str().into()), Some(&letter));
        }
    }

    pub fn focused(&mut self) -> Option<String> {
        let found = self.survey();
        found.into_iter().find(|f| f.focused).map(|f| f.name)
    }

    /// The timeline point of a time on a track, at a height within the lane.
    #[track_caller]
    pub fn lane_point(&mut self, track: usize, at: Micros, height: f32) -> Point {
        let lanes = self
            .survey()
            .into_iter()
            .find(|f| f.name == "timeline")
            .expect("the timeline is on screen");
        let above = &self.studio.shown().tracks[..track];
        let above = above.iter().map(|t| self.studio.heights.of(t.id));
        let top = super::timeline::RULER_H + above.sum::<f32>();
        let point = Point::new(
            lanes.bounds.x + self.studio.view_scale().x(at),
            lanes.bounds.y + top + height,
        );
        assert!(
            lanes.visible.is_some_and(|seen| seen.contains(point)),
            "{at} µs on track {track} is off screen at {:?}",
            self.size
        );
        point
    }

    /// The window as drawn, at a display scale, as RGBA rows.
    pub fn picture(&mut self, scale: f32) -> (u32, u32, Vec<u8>) {
        let mut ui = UserInterface::build(
            self.studio.view(),
            self.size,
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        // Buttons settle into enabled, hovered or disabled only when a frame is requested.
        let frame = iced::window::Event::RedrawRequested(std::time::Instant::now());
        let _ = ui.update(
            &[Event::Window(frame)],
            mouse::Cursor::Available(self.cursor),
            &mut self.renderer,
            &mut iced_runtime::core::clipboard::Null,
            &mut Vec::new(),
        );
        ui.draw(
            &mut self.renderer,
            &style::theme(),
            &iced::advanced::renderer::Style {
                text_color: style::TEXT,
            },
            mouse::Cursor::Available(self.cursor),
        );
        self.cache = ui.into_cache();
        let (width, height) = (
            (self.size.width * scale) as u32,
            (self.size.height * scale) as u32,
        );
        let pixels = self
            .renderer
            .screenshot(Size::new(width, height), scale, style::BACKGROUND);
        (width, height, pixels)
    }
}

/// A finished 18 s cut made of made-up media: three narrated lines over two shots and music.
/// Tracks are Video, Narration, Music and My Voice, in that order.
pub fn finished_cut() -> Project {
    let mut project = Project::new("After Dark · North Shore");
    let narrator = Speaker::new("Ryan".into(), None);
    let speaker = narrator.id;
    project.set_speaker(narrator).unwrap();
    let mut asset = |name: &str, kind, seconds: Option<u64>| {
        let id = Uuid::new_v4();
        project
            .add_asset(Asset {
                id,
                name: name.into(),
                kind,
                file: format!("{id}.bin"),
                duration_us: seconds.map(|s| s * S),
                sound: None,
            })
            .unwrap();
        id
    };
    let shots = [
        ("The quiet dock", 0, 7),
        ("Northern lights over the bay", 7, 11),
    ]
    .map(|(name, start, length)| (asset(name, AssetKind::Video, Some(20)), start, length));
    let lines = [
        ("The lighthouse keeps its own hours.", 1, 4),
        ("Out here, even the water is listening.", 7, 4),
        ("Look north. The sky is just waking up.", 13, 4),
    ]
    .map(|(words, start, length)| {
        (
            asset(words, AssetKind::Audio, Some(6)),
            words,
            start,
            length,
        )
    });
    let music = asset("Embers", AssetKind::Audio, Some(40));
    let tracks: Vec<Uuid> = project.tracks.iter().map(|t| t.id).collect();
    for (id, start, length) in shots {
        project
            .insert_clip(
                tracks[0],
                Media::Video,
                Clip::new(id, start * S, 0, length * S),
            )
            .unwrap();
    }
    for (id, words, start, length) in lines {
        let mut clip = Clip::new(id, start * S, S / 2, length * S);
        clip.speaker_id = Some(speaker);
        clip.performance = Some(Performance::from_text(words));
        project.insert_clip(tracks[1], Media::Audio, clip).unwrap();
    }
    project
        .insert_clip(tracks[2], Media::Audio, Clip::new(music, 0, 0, 18 * S))
        .unwrap();
    project
        .apply(Command::AddScene {
            name: "The lighthouse".into(),
            start_us: 0,
            end_us: 7 * S,
            id: None,
        })
        .unwrap();
    debug_assert_eq!(project.tracks[1].kind, TrackKind::Narration);
    project
}

/// [`finished_cut`] with its last line timed, "just" unheard and so estimated: two captions over
/// the northern lights, and two lines still without any.
pub fn caption_cut() -> Project {
    use cueframe_core::align::{Alignment, Heard, align};
    let mut project = finished_cut();
    let words = "Look north. The sky is just waking up.";
    let heard = [
        ("Look", 600),
        ("north", 1_000),
        ("The", 2_200),
        ("sky", 2_500),
        ("is", 2_900),
        ("waking", 3_500),
        ("up", 3_900),
    ]
    .map(|(word, ms)| Heard {
        word: word.into(),
        start_us: ms * 1_000,
        end_us: (ms + 250) * 1_000,
    });
    let alignment = Alignment {
        text: words.into(),
        fingerprint: "made up".into(),
        words: align(words, &heard),
    };
    let asset = project.tracks[1].clips[2].asset_id;
    project.set_alignment(asset, alignment).unwrap();
    project
}

/// Made-up waveforms and preview picture for [`finished_cut`], so it draws like a real one.
pub fn dress(desk: &mut Desk) {
    for asset in &desk.studio.session.project().assets {
        if asset.kind == AssetKind::Audio {
            let peaks: Vec<f32> = (0..4000)
                .map(|i| {
                    let t = i as f32 / 40.0;
                    (t.sin() * (t * 3.7).cos()).abs() * 0.8 + 0.05
                })
                .collect();
            desk.studio.cached_peaks.insert(asset.id, Arc::from(peaks));
        }
    }
}

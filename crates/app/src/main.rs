//! Cueframe Studio: a timeline editor for product videos. Pictures on the Video track; sound
//! on Narration, Music and My Voice, mixed live through each voice track's hidden tone chain;
//! narration written, directed and voiced in the app by a voice engine that runs out of sight.

mod audition;
mod burn;
mod candidates;
mod capture;
mod chains;
mod cleaning;
mod clip_menu;
mod compose;
mod cuts;
mod delivery;
#[cfg(test)]
mod desk;
#[cfg(test)]
mod desktop_screens;
#[cfg(test)]
mod desktop_tests;
mod devices;
mod dialogue;
#[cfg(test)]
mod editor_tests;
mod engine;
mod fades;
mod group;
mod handles;
mod icon;
mod jobs;
mod join;
use cueframe_core::Parameter;
use icon::Icon;
mod knob;
mod lanes;
mod layout;
mod library;
mod live;
mod looping;
mod mcp;
mod media;
mod meters;
mod mixer;
mod narration;
mod new_voice;
mod palette;
mod peaks;
mod points;
mod rack;
mod record;
mod render;
mod retake;
mod sample_trim;
mod script;
mod session;
mod speech;
mod store;
mod story;
mod style;
mod take;
mod thumbs;
mod timeline;
#[cfg(test)]
mod timeline_tests;
mod video;
mod visual;
mod voices;
mod words;

use cueframe_core::fade::{Edge, Fade};
use cueframe_core::join::Crossfade;
use cueframe_core::{
    AssetKind, Clip, Command, CommandResult, EditError, Media, Micros, Project, TrackKind,
};
use iced::keyboard::{self, Key, key::Named};
use iced::widget::{
    Space, button, canvas, center, column, container, image, row, scrollable, slider, text,
    text_input,
};
use iced::{Alignment, Background, Border, Element, Length, Subscription, Task, window};
use media::Pcm;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use timeline::{ClipRef, Gesture, Timeline};

/// How wide the track headers beside the lanes are.
const HEADERS: f32 = 178.0;
use uuid::Uuid;

const IMAGE_US: Micros = 5_000_000;

/// The app icon, rendered from `assets/brand/icon.svg` by `scripts/render-icons.sh`.
const ICON: &[u8] = include_bytes!("../../../assets/brand/png/icon-256.png");

fn preview_time(position: Micros, duration: Micros) -> Micros {
    position.min(duration.saturating_sub(1))
}

#[test]
fn hold_last_frame_only_at_end() {
    assert_eq!(preview_time(0, 0), 0);
    assert_eq!(preview_time(99, 200), 99);
    assert_eq!(preview_time(200, 200), 199);
}

/// The column left of the lanes, for the track headers.
fn beside_lanes(content: Element<'_, Message>) -> container::Container<'_, Message> {
    container(content)
        .width(HEADERS)
        .style(|_| container::Style {
            background: Some(style::LINE.into()),
            ..Default::default()
        })
}

fn main() -> iced::Result {
    #[cfg(target_os = "linux")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--portal-record")) {
        if let Some(file) = std::env::args_os().nth(2) {
            capture::linux::run(std::path::Path::new(&file));
        }
        return Ok(());
    }
    let result = iced::application(Studio::new, Studio::update, Studio::view)
        .title("Cueframe Studio")
        .theme(|_: &Studio| style::theme())
        .subscription(Studio::subscription)
        .window(iced::window::Settings {
            size: iced::Size::new(1440.0, 900.0),
            min_size: Some(layout::SMALLEST),
            exit_on_close_request: false,
            // Windows and Linux show it on the window and taskbar; macOS takes the bundle's icon.
            icon: iced::window::icon::from_file_data(ICON, None).ok(),
            ..iced::window::Settings::default()
        })
        .run();
    engine::stop();
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Editor,
    Media,
    Narration,
    Voices,
    Settings(Section),
    Projects,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Project,
    Captions,
    Tools,
    Engine,
}

/// On-device speech recognition's model.
#[derive(Clone, Debug, PartialEq)]
enum SpeechModel {
    Missing,
    Installing,
    Installed,
    Failed(String),
}

enum EngineState {
    Starting,
    Ready,
    Failed(String),
}

#[derive(Clone, Copy, Debug)]
enum Knob {
    Warmth,
    Clarity,
    Air,
    Evenness,
}

/// A live change from a slider or knob; it joins the undo history when let go.
#[derive(Clone, Debug)]
enum Adjust {
    FadeBend(Edge, f32),
    ClipGain(f32),
    DeEss(Uuid, f32),
    Cleanup(Uuid, cueframe_core::cleanup::VoiceCleanup),
    TrackGain(Uuid, f32),
    Tone(Uuid, Knob, f32),
    Effects(Uuid, cueframe_core::Effects),
    Title(String),
    Picture(cueframe_core::Picture),
    Speed(f64),
}

impl Adjust {
    /// The track whose sound settings this changes.
    fn sound_of(&self) -> Option<Uuid> {
        match self {
            Self::TrackGain(track, _)
            | Self::DeEss(track, _)
            | Self::Cleanup(track, _)
            | Self::Tone(track, ..)
            | Self::Effects(track, _) => Some(*track),
            _ => None,
        }
    }
}

struct Speaker {
    sink: rodio::MixerDeviceSink,
    timeline: Option<rodio::Player>,
    preview: Option<rodio::Player>,
}

struct Playing {
    levels: meters::Levels,
    /// Takes settings that change while it plays. A one-off preview has none.
    live: Option<live::Live>,
    clock: mixer::Clock,
    from: Micros,
    /// The stretch it repeats.
    looped: Option<(Micros, Micros)>,
}

const PALETTE_INPUT: &str = "palette";

/// A person's decision on one proposal in a draft.
#[derive(Clone, Copy, Debug)]
enum Verdict {
    Accept,
    Reject,
    Revise,
}

/// Which version the editor shows: the live revision, or a draft and whether it is the draft's
/// own version (`true`) or the work it was forked from.
type ShownKey = (u64, Option<(Uuid, u64, bool)>);

/// Reviewing an agent draft: the editor plays either version without changing live work, and
/// puts the selection back on the way out.
struct Review {
    draft: Uuid,
    after: bool,
    selected: Option<ClipRef>,
    group: Vec<ClipRef>,
    scene: Option<(Uuid, String)>,
    playhead: Micros,
}

/// Keys heard even while a text field has focus: Escape and the palette shortcut.
fn always_heard(event: &keyboard::Event) -> bool {
    let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
        return false;
    };
    matches!(key.as_ref(), Key::Named(Named::Escape))
        || (matches!(key.as_ref(), Key::Character("k")) && modifiers.command())
}

/// A key press Studio acts on: one no text field took, or one always heard.
fn heard(event: iced::Event, status: iced::event::Status) -> Option<Message> {
    match event {
        iced::Event::Keyboard(event @ keyboard::Event::KeyPressed { .. })
            if status == iced::event::Status::Ignored || always_heard(&event) =>
        {
            Some(Message::Key(event))
        }
        _ => None,
    }
}

/// What the preview shows: the composed shot and the caption burned over it.
/// What the preview frame shows: the shot, the caption, the caption font and canvas colour, and
/// the size it is composed at.
type Look = (
    compose::Shot,
    Option<String>,
    (Option<String>, [u8; 3]),
    (u32, u32),
);

type Imported = Result<Vec<(cueframe_core::Asset, Option<Arc<Pcm>>)>, String>;

#[allow(clippy::struct_excessive_bools, reason = "independent editor toggles")]
struct Studio {
    session: session::Session,
    agents: mcp::Agents,
    videos: HashMap<Uuid, Arc<video::VideoInfo>>,
    /// The composed preview picture and the shot it shows.
    frame: Option<(Look, iced::widget::image::Handle)>,
    /// The shot being composed now, so at most one runs and stale ones are skipped.
    decoding: Option<Look>,
    /// Caption cues as of a revision, for burning into the preview.
    preview_cues: (ShownKey, Vec<cueframe_core::captions::Cue>),
    audio: mixer::Audio,
    /// Recordings being listened through for noise and breaths.
    listening: HashSet<Uuid>,
    loading: HashSet<Uuid>,
    page: Page,
    engine: EngineState,
    narration: narration::Narration,
    dialogue: dialogue::Queue,
    voices: voices::Voices,
    /// The one clip being edited. Empty while several are chosen.
    selected: Option<ClipRef>,
    group: Vec<ClipRef>,
    drawing: Option<Uuid>,
    parameter: Parameter,
    /// The control each clip's automation last showed.
    last_parameter: HashMap<Uuid, Parameter>,
    /// Automation draws freehand instead of moving one point.
    pencil: bool,
    /// The automation point being edited by number, and what is being typed for it.
    picked: Option<Micros>,
    point_typed: Option<(points::Field, String)>,
    /// The clip menu's place in the window, while it is open.
    menu: Option<iced::Point>,
    clip_visible: Option<bool>,
    clip_details: bool,
    timing_open: bool,
    track_editor: Option<Uuid>,
    /// Whether every change of the gesture under way is already being heard.
    adjusted_live: Option<bool>,
    pending_rack: Option<Uuid>,
    header_drag: Option<(Uuid, Option<Uuid>)>,
    rename: Option<(Uuid, String)>,
    adding_track: bool,
    solo: Option<Uuid>,
    /// The track inspector shows its preset's stage order.
    rack: rack::Rack,
    /// Dragging on the preview draws a focus: zoom in to it, or only highlight it.
    focus_tool: Option<FocusTool>,
    playhead: Micros,
    scale: timeline::Scale,
    snapping: bool,
    heights: lanes::Heights,
    lane_resize: Option<lanes::Resize>,
    playing: Option<Playing>,
    speaker: Option<Speaker>,
    notice: Option<String>,
    delivery: Option<delivery::Scope>,
    exporting: bool,
    projects: Vec<store::Listed>,
    new_title: String,
    checkpoints: Vec<store::Checkpoint>,
    checkpoint_name: String,
    /// The open project's cuts, read when the Projects page opens.
    cuts: Vec<store::Cut>,
    cut_name: String,
    dub_language: String,
    take: Option<take::Take>,
    thumbs: thumbs::Thumbs,
    /// Waveforms read from the peak cache, drawn until the sound itself is decoded.
    cached_peaks: HashMap<Uuid, Arc<[f32]>>,
    /// The latest sound check of the whole mix, and whether one is running.
    sound_check: Option<Result<cueframe_audio::analysis::Report, String>>,
    checking_sound: bool,
    /// The agent draft being reviewed, if any; the editor then shows it read-only.
    review: Option<Review>,
    /// The last editorial check's findings, until the next check.
    edit_check: Option<Vec<cueframe_core::issues::Finding>>,
    /// Suggested cuts and whether each is chosen; `None` until asked, `Err` if measuring failed.
    /// Window capture: choosing, counting down or recording.
    capture: Capture,
    /// Saved brand styles, read at start and after saving one.
    styles: Vec<cueframe_core::brand::BrandStyle>,
    style_name: String,
    /// The caption font being typed, until Enter.
    font_typed: Option<String>,
    cut_suggestions: Option<Result<Vec<(cueframe_core::suggest::Suggestion, bool)>, String>>,
    suggesting: bool,
    /// The note sent with "Ask to revise".
    revise_note: String,
    /// A clip label being typed, saved on Enter.
    label_draft: Option<(ClipRef, String)>,
    /// A fade length being typed for the selected clip, until Enter.
    fade_typed: Option<(Edge, String)>,
    /// Escape just dropped a timeline drag, so the same press must not also clear the selection.
    drag_dropped: bool,
    /// The marked range's in and out points, in timeline time.
    marks: (Option<Micros>, Option<Micros>),
    /// The command palette's query and highlighted row, while it is open.
    palette: Option<(String, usize)>,
    /// The selected scene and the name being typed for it; a clip selection takes precedence.
    scene: Option<(Uuid, String)>,
    /// The word last picked in the story panel.
    phrase_end: Option<usize>,
    pause_ms: String,
    story_pick: Option<(ClipRef, usize)>,
    /// Where a range preview stops playing.
    preview_until: Option<Micros>,
    /// What playback repeats, while the loop is on.
    looping: Option<looping::Loop>,
    /// Whether the story panel is open. Hiding it keeps the selection.
    story_open: bool,
    bank: candidates::Bank,
    library: library::Library,
    widths: layout::Widths,
    resizing: Option<layout::Side>,
    window_width: f32,
    /// Fingerprints of the audio files that have word timings, to tell when they went stale.
    fingerprints: HashMap<Uuid, String>,
    /// The asset whose words are being timed, and the last problem doing so.
    timing_words: Option<Uuid>,
    /// Stops the word timing under way.
    stop_words: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// On-device speech recognition: installed, or being installed.
    speech: SpeechModel,
    words_problem: Option<String>,
}

#[derive(Clone, Debug)]
enum Message {
    EngineStarted(Result<(), String>),
    Narration(narration::Message),
    NarrationResult(Uuid, narration::Message),
    VoicePlayback,
    Voices(voices::Message),
    Page(Page),
    DrawGain(Option<Uuid>),
    Automate(Parameter),
    PointTyped(points::Field, String),
    PointSet(points::Field),
    CloseMenu,
    ShowClip(bool),
    ClipDetails,
    ToggleTiming,
    ListenClip,
    Timeline(Gesture),
    Decoded(Uuid, Result<Arc<Pcm>, String>),
    CachedPeaks(Uuid, Option<Arc<[f32]>>),
    Probed(Uuid, Result<Arc<video::VideoInfo>, String>),
    FrameDecoded(Look, Result<Arc<video::Frame>, String>),
    Candidate(candidates::Action),
    Library(library::Action),
    Import,
    Imported(Vec<Imported>),
    Add(Uuid, TrackKind),
    PlayPause,
    ToStart,
    /// One frame forward (`true`) or back.
    Step(bool),
    Frame,
    Zoom(f32),
    Split,
    Delete,
    Undo,
    Redo,
    Adjust(Adjust),
    AdjustDone,
    Mute(Uuid),
    TrackEffects(Uuid, Option<cueframe_core::Effects>),
    TrackDucking(Uuid, Option<f32>),
    Rack(rack::Action),
    Device(devices::Action),
    Chains(chains::Action),
    Cleaning(cleaning::Action),
    /// A recording's noise and breaths are known.
    Listened(Uuid),
    Solo(Uuid),
    TrackEditor(Option<Uuid>),
    HeaderPress(Uuid),
    HeaderOver(Option<Uuid>),
    HeaderRelease,
    OpenRack(Uuid),
    HeaderCancel,
    RenameTrack(Uuid),
    TrackName(String),
    CommitName,
    CheckNameFocus,
    NameFocused(bool),
    NewTrack,
    TrackCommand(Command),
    /// One edit to the timeline from the inspector, applied as is.
    ClipCommand(Command),
    FocusTool(Option<FocusTool>),
    FocusDrawn(cueframe_core::camera::Focus),
    EditNarration,
    TurnGap(Uuid, i64),
    ListenTurn(Uuid),
    Export,
    Output(Option<delivery::Scope>),
    SaveOutput,
    ExportTo(delivery::Request, Option<PathBuf>),
    Exported(Result<PathBuf, String>),
    NewTitle(String),
    CreateProject,
    OpenProject(PathBuf),
    CheckpointName(String),
    SaveCheckpoint,
    RestoreCheckpoint(Uuid),
    Key(keyboard::Event),
    Agent(mcp::Event),
    SentenceRendered(Uuid, Result<Box<mcp::RenderedSentence>, String>),
    JobRendered(Uuid, Result<mcp::Output, String>),
    AgentAccess(session::Access),
    AcceptDraft(Uuid),
    DiscardDraft(Uuid),
    Take(take::Message),
    ResetPeaks,
    ShowAnalysis,
    Finding(u64),
    CheckSound,
    ToggleStory,
    ResizeStart(layout::Side),
    ResizePanel(iced::Point),
    ResizeEnd,
    ResetPanel(layout::Side),
    Resized(f32),
    Story(story::Action),
    SceneName(String),
    PaletteQuery(String),
    /// Send the palette's text to the connected agent.
    AskAgent(String),
    CancelRequest,
    /// Open review of a draft, or close it.
    Review(Option<Uuid>),
    Decide(Uuid, Uuid, Verdict),
    Reconcile(Uuid),
    ReviseNote(String),
    CheckEdit,
    SuggestCuts,
    Capture(Capturing),
    /// Preview camera moves suggested from a capture's clicks in a draft.
    SuggestCamera(Uuid, Uuid),
    /// Preview fitting a scene's footage to its narration in a draft.
    FitScene(Uuid),
    Brand(BrandEdit),
    CutsSuggested(Result<Vec<cueframe_core::suggest::Suggestion>, String>),
    ToggleCut(usize),
    ApplyCuts,
    CutName(String),
    NewCut,
    /// Make a new cut framed for this shape from the open one.
    ShapeCut(cueframe_core::reframe::Aspect),
    DubLanguage(String),
    /// Make a new cut from the open one to translate into the typed language.
    DubCut,
    OpenCut(Uuid),
    RemoveCut(Uuid),
    /// Show the draft (`true`) or the work it was forked from.
    ReviewVersion(bool),
    /// Play a change: in the draft or, for something removed, the earlier version.
    ReviewPlay(bool, Micros, Micros),
    FadeTyped(Edge, String),
    FadeSet(Edge),
    Crossfade(Edge, join::Change),
    ClipLabelTyped(String),
    ClipLabelSave,
    ClipColor(Option<cueframe_core::ClipColor>),
    /// Run the palette's highlighted action.
    PaletteRun,
    Act(palette::Act),
    /// Clear every selection.
    Deselect,
    TimeWords(Uuid),
    StopWords,
    InstallSpeech,
    SpeechInstalled(Result<(), String>),
    WordsTimed(Uuid, Result<cueframe_core::align::Alignment, String>),
    Fingerprinted(HashMap<Uuid, String>),
    SoundChecked(
        delivery::Request,
        Result<cueframe_audio::analysis::Report, String>,
    ),
    Seek(Micros),
    Fit,
    ToggleSnap,
    ToggleLoop,
    Lane(lanes::Change),
    Thumb(thumbs::Key, Result<Arc<video::Frame>, String>),
    Dismiss,
    Close,
}

impl Studio {
    fn with_session(session: session::Session) -> Self {
        Self {
            session,
            agents: mcp::Agents::default(),
            videos: HashMap::new(),
            frame: None,
            decoding: None,
            preview_cues: ((u64::MAX, None), Vec::new()),
            audio: mixer::Audio::new(),
            listening: HashSet::new(),
            loading: HashSet::new(),
            page: Page::Editor,
            engine: EngineState::Starting,
            narration: narration::Narration::new(),
            dialogue: dialogue::Queue::default(),
            voices: voices::Voices::new(),
            selected: None,
            group: Vec::new(),
            drawing: None,
            parameter: Parameter::Volume,
            last_parameter: HashMap::new(),
            pencil: false,
            picked: None,
            point_typed: None,
            menu: None,
            clip_visible: None,
            clip_details: false,
            timing_open: false,
            track_editor: None,
            adjusted_live: None,
            pending_rack: None,
            header_drag: None,
            rename: None,
            adding_track: false,
            solo: None,
            rack: rack::Rack::default(),
            focus_tool: None,
            playhead: 0,
            scale: timeline::Scale::new(1440.0 - HEADERS),
            snapping: true,
            heights: lanes::Heights::default(),
            lane_resize: None,
            playing: None,
            speaker: None,
            notice: None,
            delivery: None,
            exporting: false,
            projects: Vec::new(),
            new_title: String::new(),
            checkpoints: Vec::new(),
            checkpoint_name: String::new(),
            cuts: Vec::new(),
            cut_name: String::new(),
            dub_language: String::new(),
            take: None,
            thumbs: thumbs::Thumbs::default(),
            cached_peaks: HashMap::new(),
            sound_check: None,
            checking_sound: false,
            story_pick: None,
            phrase_end: None,
            pause_ms: String::new(),
            scene: None,
            palette: None,
            marks: (None, None),
            label_draft: None,
            fade_typed: None,
            drag_dropped: false,
            review: None,
            revise_note: String::new(),
            edit_check: None,
            capture: Capture::Idle,
            styles: Vec::new(),
            style_name: String::new(),
            font_typed: None,
            cut_suggestions: None,
            suggesting: false,
            preview_until: None,
            looping: None,
            story_open: true,
            bank: candidates::Bank::default(),
            library: library::Library::default(),
            widths: layout::Widths::default(),
            resizing: None,
            window_width: 1440.0,
            fingerprints: HashMap::new(),
            timing_words: None,
            stop_words: std::sync::Arc::default(),
            speech: SpeechModel::Missing,
            words_problem: None,
        }
    }

    fn new() -> (Self, Task<Message>) {
        let (dir, project, notice) = match store::last() {
            Some((dir, project)) => (dir, project, None),
            None => match store::create("Untitled project") {
                Ok((dir, project)) => (dir, project, None),
                Err(error) => (
                    std::env::temp_dir(),
                    Project::new("Untitled project"),
                    Some(error),
                ),
            },
        };
        let mut studio = Self::with_session(session::Session::new(dir, project));
        studio.widths = layout::Widths::read(&store::root());
        studio.heights = lanes::Heights::read(&store::root());
        studio.notice = notice;
        studio.styles = store::styles();
        if speech::installed() {
            studio.speech = SpeechModel::Installed;
        }
        let load = studio.load_audio();
        let words = studio.check_words();
        (
            studio,
            Task::batch([
                load,
                words,
                Task::perform(engine::start(), Message::EngineStarted),
            ]),
        )
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::event::listen_with(|event, _, _| match event {
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Message::Library(library::Action::Import(vec![path])))
                }
                _ => None,
            }),
            window::close_requests().map(|_| Message::Close),
            window::resize_events().map(|(_, size)| Message::Resized(size.width)),
            // Escape and the palette shortcut work even while a text field has focus.
            iced::event::listen_with(|event, status, _| heard(event, status)),
            self.voices.subscription().map(Message::Voices),
            Subscription::run(mcp::listen).map(Message::Agent),
        ];
        if self.rack.dragging.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => Some(Message::Rack(rack::Action::Release)),
                _ => None,
            }));
        }
        if self.library.dragging.is_some() {
            subscriptions.push(iced::event::listen_with(|event, status, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) if status == iced::event::Status::Ignored => {
                    Some(Message::Library(library::Action::End))
                }
                iced::Event::Window(window::Event::Unfocused) => {
                    Some(Message::Library(library::Action::End))
                }
                _ => None,
            }));
        }
        if self.resizing.is_some() || self.lane_resize.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::ResizePanel(position))
                }
                iced::Event::Mouse(
                    iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)
                    | iced::mouse::Event::CursorLeft,
                )
                | iced::Event::Window(window::Event::Unfocused) => Some(Message::ResizeEnd),
                _ => None,
            }));
        }
        if self.header_drag.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => Some(Message::HeaderRelease),
                iced::Event::Window(window::Event::Unfocused)
                | iced::Event::Mouse(iced::mouse::Event::CursorLeft) => Some(Message::HeaderCancel),
                _ => None,
            }));
        }
        if self.rename.is_some() {
            subscriptions.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => {
                    Some(Message::CheckNameFocus)
                }
                _ => None,
            }));
        }
        if self.voices.playing || self.narration.playing || self.library.preview.is_some() {
            subscriptions.push(
                iced::time::every(Duration::from_millis(100)).map(|_| Message::VoicePlayback),
            );
        }
        if self.playing.is_some() {
            subscriptions.push(window::frames().map(|_| Message::Frame));
        }
        if self.take.as_ref().is_some_and(take::Take::recording) {
            subscriptions.push(
                iced::time::every(Duration::from_millis(50))
                    .map(|_| Message::Take(take::Message::Tick)),
            );
        }
        if self.narration.waiting() {
            subscriptions.push(
                iced::time::every(Duration::from_secs(1))
                    .map(|_| Message::Narration(narration::Message::Tick)),
            );
        }
        Subscription::batch(subscriptions)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        if self
            .review
            .as_ref()
            .is_some_and(|r| self.session.draft(r.draft).is_none())
        {
            // The agent dropped or promoted the draft under review.
            self.end_review();
        }
        if matches!(
            message,
            Message::HeaderPress(_)
                | Message::RenameTrack(_)
                | Message::Timeline(_)
                | Message::Page(_)
                | Message::TrackEditor(_)
                | Message::OpenProject(_)
        ) {
            self.pending_rack = None;
        }
        let previous = self.selected;
        let revision = self.session.revision();
        let rack_target = self.track_editor;
        let task = self.handle(message);
        self.follow_loop();
        self.tidy_group();
        if rack_target != self.track_editor {
            let monitored = chains::monitors(&self.rack);
            self.rack = rack::Rack::default();
            if monitored {
                self.restart();
            }
        }
        if self.session.revision() != revision {
            self.sound_check = None;
        }
        if previous != self.selected {
            self.clip_visible = None;
            self.fade_typed = None;
            self.clip_details = false;
            self.timing_open = false;
            self.drawing = None;
            self.picked = None;
            self.point_typed = None;
            if self
                .story_pick
                .is_some_and(|(at, _)| Some(at) == self.selected)
            {
                self.clip_visible = Some(true);
            }
        }
        Task::batch([
            task,
            self.refresh_frame(),
            self.refresh_thumbs(),
            self.listen(),
        ])
    }

    #[allow(clippy::too_many_lines)]
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::EngineStarted(Ok(())) => {
                self.engine = EngineState::Ready;
                self.narration.ready = true;
                return voices::Voices::load().map(Message::Voices);
            }
            Message::EngineStarted(Err(error)) => self.engine = EngineState::Failed(error),
            Message::Narration(narration::Message::Dialogue(message)) => {
                return self.dialogue_update(message);
            }
            Message::NarrationResult(id, message) => return self.narration_result(id, message),
            Message::Narration(message) => return self.narration_update(message),
            Message::Voices(message) => return self.voice_update(message),
            Message::VoicePlayback => return self.voice_playback(),
            Message::Page(page) => self.navigate(page),
            Message::Timeline(gesture) => self.gesture(gesture),
            Message::CheckpointName(name) => self.checkpoint_name = name,
            Message::SaveCheckpoint => {
                match store::save_checkpoint(
                    self.session.dir(),
                    &self.checkpoint_name,
                    self.session.project(),
                ) {
                    Ok(_) => {
                        self.checkpoint_name.clear();
                        self.checkpoints = store::checkpoints(self.session.dir());
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::RestoreCheckpoint(id) => {
                let restored =
                    store::load_checkpoint(self.session.dir(), id, self.session.project())
                        .and_then(|project| {
                            self.session
                                .restore(session::Actor::Person, project)
                                .map_err(|e| e.to_string())
                        });
                match restored {
                    Ok(()) => {
                        self.after_history();
                        return self.load_audio();
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::Decoded(id, result) => {
                self.loading.remove(&id);
                match result {
                    Ok(pcm) => {
                        self.cached_peaks.remove(&id);
                        self.audio.insert(id, pcm);
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::CachedPeaks(id, peaks) => {
                if let Some(peaks) = peaks
                    && !self.audio.contains_key(&id)
                {
                    self.cached_peaks.insert(id, peaks);
                }
            }
            Message::Probed(id, result) => {
                self.loading.remove(&id);
                match result {
                    Ok(info) => {
                        self.videos.insert(id, info);
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::FrameDecoded(look, result) => {
                if self.decoding.as_ref() != Some(&look) {
                    return Task::none();
                }
                self.decoding = None;
                match result {
                    Ok(frame) => {
                        let handle = iced::widget::image::Handle::from_rgba(
                            frame.width,
                            frame.height,
                            frame.rgba.clone(),
                        );
                        self.frame = Some((look, handle));
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::Candidate(action) => {
                if let Err(reason) = self.candidate_action(action) {
                    self.notice = Some(reason);
                }
            }
            Message::Library(action) => return self.library_action(action),
            Message::Import => return Self::import(),
            Message::Imported(results) => {
                let mut failed = Vec::new();
                let mut decoded = Vec::new();
                self.edit(|project| {
                    for result in results {
                        let added = result.and_then(|assets| {
                            for (asset, pcm) in assets {
                                let id = asset.id;
                                project.add_asset(asset).map_err(|e| e.to_string())?;
                                decoded.extend(pcm.map(|pcm| (id, pcm)));
                            }
                            Ok(())
                        });
                        if let Err(error) = added {
                            failed.push(error);
                        }
                    }
                    Ok(())
                });
                self.audio.extend(decoded);
                if !failed.is_empty() {
                    self.notice = Some(failed.join(" · "));
                    self.library.failures.extend(failed);
                }
                return self.load_audio();
            }
            Message::Add(asset, kind) => self.add_to_timeline(asset, kind),
            Message::PlayPause => {
                if self.playing.is_some() {
                    self.stop();
                } else {
                    self.play();
                }
            }
            Message::ToStart => self.seek(0),
            Message::Step(forward) => {
                self.stop();
                self.playhead = self.step_target(forward);
            }
            Message::Frame => self.advance_playback(),
            Message::Zoom(px) => self.zoom_at_playhead(px),
            Message::Fit => self.scale = self.scale.fitted(self.shown().duration_us()),
            Message::ToggleSnap => self.snapping = !self.snapping,
            Message::ToggleLoop => self.toggle_loop(),
            Message::Lane(change) => self.resize_lane(change),
            Message::Split => {
                if let Some(ClipRef { track, clip }) = self.selected
                    && let Some(result) = self.command(Command::Split {
                        track,
                        clip,
                        at_us: self.playhead,
                        right: None,
                    })
                    && let Some(&right) = result.created.first()
                {
                    self.selected = Some(ClipRef { track, clip: right });
                }
            }
            Message::Delete => {
                self.delete_chosen();
            }
            Message::Undo => {
                if !self.reviewing() && self.session.undo(session::Actor::Person) == Ok(true) {
                    self.after_history();
                    return self.refresh_voice_link();
                }
            }
            Message::Redo => {
                if !self.reviewing() && self.session.redo(session::Actor::Person) == Ok(true) {
                    self.after_history();
                    return self.refresh_voice_link();
                }
            }
            Message::Adjust(adjust) => self.adjust(adjust),
            Message::PointTyped(field, typed) => self.point_typed = Some((field, typed)),
            Message::PointSet(field) => self.set_point(field),
            Message::CloseMenu => self.menu = None,
            Message::FadeTyped(edge, typed) => self.fade_typed = Some((edge, typed)),
            Message::FadeSet(edge) => self.set_typed_fade(edge),
            Message::Crossfade(edge, change) => self.change_crossfade(edge, change),
            Message::AdjustDone => self.finish_adjusting(),
            Message::HeaderPress(_)
            | Message::HeaderOver(_)
            | Message::OpenRack(_)
            | Message::HeaderRelease
            | Message::HeaderCancel
            | Message::RenameTrack(_)
            | Message::TrackName(_)
            | Message::CommitName
            | Message::NameFocused(false)
            | Message::CheckNameFocus => return self.edit_header(message),
            Message::NewTrack => {
                self.track_editor = None;
                self.adding_track = true;
            }
            Message::ClipCommand(command) => {
                self.command(command);
            }
            Message::FocusTool(tool) => self.focus_tool = tool,
            Message::FocusDrawn(focus) => self.add_focus(focus),
            Message::TrackCommand(command) => {
                let reorder = matches!(command, Command::ReorderTrack { .. });
                if let Some(result) = self.command(command)
                    && !reorder
                {
                    self.adding_track = false;
                    self.track_editor = result
                        .created
                        .first()
                        .and_then(|id| self.session.project().track(*id).ok())
                        .map(|track| track.id);
                }
            }
            Message::Solo(track) => {
                self.solo = (self.solo != Some(track)).then_some(track);
                self.restart();
            }
            Message::TrackDucking(track, duck_db) => {
                self.command(Command::Ducking { track, duck_db });
            }
            Message::TrackEffects(track, effects) => self.set_effects(track, effects),
            Message::Rack(action) => self.rack_action(action),
            Message::Device(action) => self.device_action(action),
            Message::Chains(action) => self.chain_action(action),
            Message::Cleaning(action) => self.cleaning_action(action),
            Message::Listened(id) => self.listened(id),
            Message::Mute(track) => {
                if let Ok(lane) = self.session.project().track(track) {
                    self.command(Command::Mute {
                        track,
                        muted: !lane.muted,
                    });
                }
            }
            Message::TurnGap(turn, gap_us) => {
                self.command(Command::SetTurnGap { turn, gap_us });
            }
            Message::ListenTurn(turn) => {
                if let Some((_, clip)) = self.shown().turn_clip(turn) {
                    let start = clip.start_us.saturating_sub(1_500_000);
                    let end = clip.end_us() + 500_000;
                    self.stop();
                    self.seek(start);
                    self.preview_until = Some(end);
                    self.play();
                }
            }
            Message::EditNarration => {
                let opened = self.selected.and_then(|target| {
                    let (_, clip) = self.clip(target)?;
                    Some((target, clip.performance.clone()?, clip.voice_id.clone()))
                });
                if let Some((target, performance, voice_id)) = opened {
                    if let Some((_, original)) = self.clip(target) {
                        self.bank.open(
                            self.session.dir(),
                            self.session.project(),
                            target,
                            original.clone(),
                        );
                    }
                    self.page = Page::Narration;
                    return self
                        .narration
                        .open(performance, target, voice_id, &self.voices.profiles)
                        .map(Message::Narration);
                }
            }
            Message::Export => return self.handle(Message::Output(Some(delivery::Scope::Mix))),
            Message::Output(scope) => {
                self.delivery = scope;
                self.sound_check = None;
            }
            Message::SaveOutput => {
                let request = self.delivery_request();
                let findings = store::check_edit(self.session.dir(), self.session.project());
                let errors: Vec<_> = findings
                    .iter()
                    .filter(|f| f.severity == cueframe_core::issues::Severity::Error)
                    .collect();
                if let Some(first) = errors.first() {
                    let more = if errors.len() > 1 {
                        format!(" and {} more. See Edit check.", errors.len() - 1)
                    } else {
                        String::new()
                    };
                    self.notice = Some(format!(
                        "Export would fail: {} (at {}){more}",
                        first.message,
                        style::time(first.start_us),
                    ));
                    self.edit_check = Some(findings);
                    return Task::none();
                }
                let dir = store::exports_dir(self.session.dir());
                let _ = std::fs::create_dir_all(&dir);
                let has_picture = self
                    .session
                    .project()
                    .tracks
                    .iter()
                    .any(|t| t.kind == TrackKind::Video && !t.clips.is_empty());
                let extension = if has_picture { "webm" } else { "wav" };
                let name = format!("{}.{extension}", self.session.project().title);
                return Task::perform(
                    async move {
                        rfd::AsyncFileDialog::new()
                            .set_title("Export")
                            .add_filter("Video (WebM: VP9 and Opus)", &["webm"])
                            .add_filter("Sound only (WAV)", &["wav"])
                            .add_filter("Captions (SubRip)", &["srt"])
                            .add_filter("Captions (WebVTT)", &["vtt"])
                            .set_directory(dir)
                            .set_file_name(name)
                            .save_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    move |path| Message::ExportTo(request, path),
                );
            }
            Message::NameFocused(true) | Message::ExportTo(_, None) => {}
            Message::ExportTo(request, Some(path)) => {
                if request != self.delivery_request() || self.delivery.is_none() {
                    self.notice = Some("Output or project changed. Review export again.".into());
                    return Task::none();
                }
                let captions = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(str::to_ascii_lowercase)
                    .filter(|e| e == "srt" || e == "vtt");
                if let Some(format) = captions {
                    let (cues, stale) = self.session.project().captions();
                    let body = if format == "srt" {
                        cueframe_core::captions::srt(&cues)
                    } else {
                        cueframe_core::captions::vtt(&cues)
                    };
                    self.notice = Some(if cues.is_empty() {
                        "No captions yet: time the words of the narration or recordings first."
                            .to_owned()
                    } else {
                        match std::fs::write(&path, body) {
                            Ok(()) if stale.is_empty() => format!("Exported {}", path.display()),
                            Ok(()) => format!(
                                "Exported {}. {} corrected captions no longer match their words.",
                                path.display(),
                                stale.len()
                            ),
                            Err(e) => format!("Could not save the captions: {e}"),
                        }
                    });
                    return Task::none();
                }
                if let Err(reason) = request.scope.validate(self.session.project()) {
                    self.notice = Some(reason);
                    return Task::none();
                }
                self.delivery = None;
                self.sound_check = None;
                self.exporting = true;
                let solo = request.scope.track();
                let project = self.session.project().clone();
                let audio = self.audio.clone();
                let videos = self.videos.clone();
                let dir = self.session.dir().to_path_buf();
                let as_video = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("webm"));
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let progress = jobs::Progress::default();
                            if as_video {
                                let settings = render::Settings {
                                    size: project.aspect.canvas(),
                                    solo,
                                    ..render::Settings::default()
                                };
                                render::export_video(
                                    &project, &dir, &videos, &audio, &path, &settings, &progress,
                                )
                            } else {
                                mixer::export(&project, &audio, &path, solo, &progress)
                            }
                            .map(|()| path)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    Message::Exported,
                );
            }
            Message::Exported(result) => {
                self.exporting = false;
                self.notice = Some(match result {
                    Ok(path) => format!("Exported {}", path.display()),
                    Err(error) => error,
                });
            }
            Message::NewTitle(title) => self.new_title = title,
            Message::CreateProject => {
                let title = if self.new_title.trim().is_empty() {
                    "Untitled project".to_owned()
                } else {
                    self.new_title.trim().to_owned()
                };
                match store::create(&title) {
                    Ok((dir, project)) => {
                        self.new_title.clear();
                        return self.switch(dir, project);
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::CutName(_)
            | Message::NewCut
            | Message::ShapeCut(_)
            | Message::DubLanguage(_)
            | Message::DubCut
            | Message::OpenCut(_)
            | Message::RemoveCut(_) => {
                return self.cut_message(message);
            }
            Message::OpenProject(dir) => match store::open(&dir) {
                Ok(project) => return self.switch(dir, project),
                Err(error) => self.notice = Some(error),
            },
            Message::Key(_) if self.page == Page::Voices => {}
            Message::Key(event) => return self.key(&event),
            Message::Dismiss => self.notice = None,
            Message::Take(message) => self.take_message(message),
            Message::ResetPeaks => {
                if let Some(playing) = &mut self.playing {
                    playing.levels.reset();
                }
            }
            Message::ShowAnalysis => {
                if self.delivery.is_none() {
                    self.delivery = Some(delivery::Scope::Mix);
                }
                if !self.checking_sound {
                    return self.handle(Message::CheckSound);
                }
            }
            Message::Finding(time) => self.seek_finding(time),
            Message::CheckSound => {
                let request = self.delivery_request();
                self.checking_sound = true;
                let project = self.session.project().clone();
                let audio = self.audio.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            delivery::analyze(&project, &audio, request.scope)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    move |result| Message::SoundChecked(request, result),
                );
            }
            Message::TimeWords(asset) => {
                let Some(found) = self.session.project().asset(asset).cloned() else {
                    return Task::none();
                };
                // Generated narration is aligned to its own script; recordings to what was heard.
                let script = self
                    .session
                    .project()
                    .tracks
                    .iter()
                    .flat_map(|t| &t.clips)
                    .find(|c| c.asset_id == asset)
                    .and_then(|c| c.performance.as_ref())
                    .map(cueframe_core::Performance::plain_text);
                self.timing_words = Some(asset);
                self.words_problem = None;
                self.stop_words = std::sync::Arc::default();
                let dir = self.session.dir().to_path_buf();
                let language = self.session.project().dub.clone();
                let timing = words::time(dir, found, script, language, self.stop_words.clone());
                return Task::perform(timing, move |result| Message::WordsTimed(asset, result));
            }
            Message::StopWords | Message::InstallSpeech | Message::SpeechInstalled(_) => {
                return self.speech_message(message);
            }
            Message::WordsTimed(asset, result) => {
                self.timing_words = None;
                let saved = result.and_then(|alignment| {
                    let fingerprint = alignment.fingerprint.clone();
                    self.session
                        .edit(None, |project| project.set_alignment(asset, alignment))
                        .map_err(|e| e.to_string())?;
                    self.fingerprints.insert(asset, fingerprint);
                    Ok(())
                });
                self.words_problem = saved.err();
            }
            Message::Fingerprinted(found) => self.fingerprints.extend(found),
            Message::SoundChecked(request, report) => {
                self.checking_sound = false;
                if self.delivery_request() == request {
                    self.sound_check = Some(report);
                }
            }
            Message::Seek(at) => self.seek(at),
            Message::ToggleStory => self.story_open = !self.story_open,
            Message::Resized(width) => {
                self.window_width = width;
                self.scale.width = (width - HEADERS).max(1.0);
            }
            Message::ResizeStart(side) => self.resizing = Some(side),
            Message::ResizePanel(at) => self.resize_panel(at),
            Message::ResetPanel(side) => {
                self.widths.set(side, None);
                self.finish_resize();
            }
            Message::ResizeEnd => self.finish_resize(),
            Message::Story(action) => return self.story_action(action),
            Message::SceneName(_)
            | Message::Deselect
            | Message::Automate(_)
            | Message::DrawGain(_)
            | Message::ShowClip(_)
            | Message::ClipDetails
            | Message::ToggleTiming
            | Message::ListenClip
            | Message::TrackEditor(_) => self.selection(message),
            Message::ClipLabelTyped(_) | Message::ClipLabelSave | Message::ClipColor(_) => {
                self.label_clip(message);
            }
            Message::PaletteQuery(query) => self.palette = Some((query, 0)),
            Message::Brand(edit) => return self.brand_message(edit),
            Message::Capture(step) => return self.capture_message(step),
            Message::SuggestCamera(track, clip) => {
                return match self.suggest_camera(track, clip) {
                    Ok((commands, note)) => self.preview_in_draft(commands, note),
                    Err(why) => {
                        self.notice = Some(why);
                        Task::none()
                    }
                };
            }
            Message::FitScene(scene) => {
                let note = self.session.project().plan_fit(scene).map_or_else(
                    |e| e.to_string(),
                    |plan| {
                        format!(
                            "Fitting to the narration: {}. Accept or discard.",
                            plan.describe()
                        )
                    },
                );
                return self.preview_in_draft(vec![Command::FitScene { scene }], note);
            }
            Message::SuggestCuts
            | Message::CutsSuggested(_)
            | Message::ToggleCut(_)
            | Message::ApplyCuts => return self.suggestion_message(message),
            Message::CheckEdit => {
                self.edit_check = Some(store::check_edit(
                    self.session.dir(),
                    self.session.project(),
                ));
            }
            Message::Review(_) | Message::ReviewVersion(_) | Message::ReviewPlay(..) => {
                return self.review_message(message);
            }
            Message::PaletteRun => {
                let picked = self.palette.as_ref().and_then(|(query, row)| {
                    palette::search(query)
                        .into_iter()
                        .filter(|entry| self.applies(entry.act))
                        .nth(*row)
                });
                if let Some(entry) = picked {
                    self.palette = None;
                    return self.act(entry.act);
                }
                if let Some((query, _)) = self.palette.take() {
                    self.ask_agent(&query);
                }
            }
            Message::AskAgent(text) => {
                self.palette = None;
                self.ask_agent(&text);
            }
            Message::CancelRequest => self.agents.cancel_request(),
            Message::Act(act) => {
                self.palette = None;
                return self.act(act);
            }
            Message::Thumb(key, result) => {
                self.thumbs.decoding = None;
                match result {
                    Ok(frame) => self.thumbs.insert(
                        key,
                        iced::widget::image::Handle::from_rgba(
                            frame.width,
                            frame.height,
                            frame.rgba.clone(),
                        ),
                    ),
                    Err(_) => self.thumbs.fail(key),
                }
            }
            Message::Agent(event) => return self.agent(event),
            Message::SentenceRendered(job, result) => {
                self.agents
                    .publish_sentence(job, result, &mut self.session, &mut self.audio);
            }
            Message::JobRendered(job, rendered) => {
                let revision = self.session.revision();
                let spoken = self.agents.publish(job, rendered, &mut self.session);
                self.audio.extend(spoken);
                if self.session.revision() != revision {
                    self.after_history();
                }
            }
            Message::AgentAccess(access) => self.session.set_access(access),
            Message::AcceptDraft(_)
            | Message::Decide(..)
            | Message::Reconcile(_)
            | Message::ReviseNote(_) => return self.draft_message(message),
            Message::DiscardDraft(id) => {
                let _ = self.session.discard_draft(session::Actor::Person, id);
                self.end_review();
            }
            Message::Close => {
                engine::stop();
                mcp::forget();
                return iced::exit();
            }
        }
        Task::none()
    }

    fn agent(&mut self, event: mcp::Event) -> Task<Message> {
        match event {
            mcp::Event::Request {
                connection,
                message,
                reply,
            } => {
                let view = mcp::View {
                    selected: self.selected.map(|at| cueframe_core::ClipAt {
                        track: at.track,
                        clip: at.clip,
                    }),
                    playhead_us: self.playhead,
                    videos: self.videos.clone(),
                    voices: self.voices.profiles.clone(),
                };
                let revision = self.session.revision();
                let answer = self
                    .agents
                    .respond(connection, &message, &mut self.session, &view);
                let _ = reply.send(answer);
                let mut review = Task::none();
                if let Some((asked, answer)) = self.agents.take_answer() {
                    match answer {
                        mcp::Answer::Draft(draft) => {
                            self.notice = Some(format!(
                                "The agent drafted “{asked}”. Review it, then accept or discard."
                            ));
                            review = self.review_message(Message::Review(Some(draft)));
                        }
                        mcp::Answer::Unclear(question) => {
                            self.notice = Some(format!(
                                "The agent asks about “{asked}”: {question} Nothing was changed."
                            ));
                        }
                    }
                }
                let mut tasks: Vec<_> = self
                    .agents
                    .take_starts()
                    .into_iter()
                    .map(|start| self.render_job(start))
                    .collect();
                if self.session.revision() != revision {
                    self.after_history();
                    tasks.push(self.load_audio());
                }
                for request in self.agents.take_retakes() {
                    let job = request.job;
                    tasks.push(Task::perform(request.render(), move |result| {
                        Message::SentenceRendered(job, result)
                    }));
                }
                tasks.push(review);
                return Task::batch(tasks);
            }
            mcp::Event::Closed(connection) => self.agents.closed(connection),
            mcp::Event::Failed(error) => self.notice = Some(error),
        }
        Task::none()
    }

    /// Renders an agent's export off the UI thread into its staging file.
    fn render_job(&self, start: mcp::Start) -> Task<Message> {
        let live = self.session.project().clone();
        let audio = self.audio.clone();
        let videos = self.videos.clone();
        let dir = self.session.dir().to_path_buf();
        let job = start.job;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || start.run(&live, &dir, &videos, &audio))
                    .await
                    .map_err(|e| e.to_string())?
            },
            move |rendered| Message::JobRendered(job, rendered),
        )
    }

    fn import() -> Task<Message> {
        Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .set_title("Import sound or pictures")
                    .add_filter("Sound and pictures", &store::accepted_extensions())
                    .pick_files()
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|file| file.path().to_path_buf())
                    .collect()
            },
            |paths| Message::Library(library::Action::Import(paths)),
        )
    }

    fn voice_playback(&mut self) -> Task<Message> {
        self.preview_tick();
        if let Some(id) = self.library.preview
            && self
                .session
                .project()
                .asset(id)
                .is_some_and(|a| a.kind == AssetKind::Audio)
            && self
                .speaker
                .as_ref()
                .and_then(|s| s.preview.as_ref())
                .is_none_or(rodio::Player::empty)
        {
            self.stop_asset();
        }
        if self.narration.playing {
            self.narration.playing = self
                .speaker
                .as_ref()
                .and_then(|speaker| speaker.preview.as_ref())
                .is_some_and(|player| !player.empty());
        }
        if self.voices.playing {
            if let Some(player) = self
                .speaker
                .as_ref()
                .and_then(|s| s.preview.as_ref())
                .filter(|p| !p.empty())
            {
                self.voices.position = player.get_pos();
            } else {
                return self.voice_update(voices::Message::Stop);
            }
        }
        Task::none()
    }

    fn voice_update(&mut self, message: voices::Message) -> Task<Message> {
        let (task, event) = self.voices.update(message);
        let mut tasks = vec![task.map(Message::Voices)];
        match event {
            Some(voices::Event::Stop) => {
                if let Some(speaker) = &mut self.speaker {
                    speaker.preview = None;
                }
            }
            Some(voices::Event::Pick(voice)) => {
                self.navigate(Page::Narration);
                return self.narration_update(narration::Message::PickVoice(voice));
            }
            Some(voices::Event::Listen(_) | voices::Event::Exchange(..))
                if self.page != Page::Voices => {}
            Some(voices::Event::Changed) => tasks.push(
                self.narration
                    .voices_changed(&self.voices.profiles)
                    .map(Message::Narration),
            ),
            Some(voices::Event::Replace(old, new)) => {
                self.edit(|project| project.replace_voice(&old, &new));
                tasks.push(self.refresh_voice_link());
            }
            Some(voices::Event::Exchange(prompt, reply)) => {
                self.preview_sequence([prompt.to_vec(), reply.to_vec()]);
            }
            Some(voices::Event::Listen(audio)) => self.preview(audio.to_vec()),
            None => {}
        }
        Task::batch(tasks)
    }

    fn edit_header(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::HeaderPress(id) => {
                if !self.reviewing() {
                    self.commit_name();
                    self.header_drag = Some((id, Some(id)));
                }
            }
            Message::HeaderOver(target) => {
                if let Some((_, over)) = &mut self.header_drag {
                    *over = target;
                }
            }
            Message::HeaderRelease => return self.release_header(),
            Message::OpenRack(token) => {
                if self.pending_rack == Some(token) {
                    self.pending_rack = None;
                    if let Some(id) = self.rack.pending.take() {
                        self.selection(Message::TrackEditor(Some(id)));
                    }
                }
            }
            Message::HeaderCancel => self.header_drag = None,
            Message::RenameTrack(id) => return self.rename_track(id),
            Message::TrackName(value) => {
                if let Some((_, name)) = &mut self.rename {
                    *name = value;
                }
            }
            Message::CommitName | Message::NameFocused(false) => self.commit_name(),
            Message::CheckNameFocus => {
                return iced::widget::operation::is_focused("track-name").map(Message::NameFocused);
            }
            _ => unreachable!(),
        }
        Task::none()
    }

    fn rename_track(&mut self, id: Uuid) -> Task<Message> {
        self.header_drag = None;
        if self.reviewing() {
            return Task::none();
        }
        self.commit_name();
        let Ok(track) = self.session.project().track(id) else {
            return Task::none();
        };
        self.rename = Some((id, track.name.clone()));
        iced::widget::operation::focus("track-name")
            .chain(iced::widget::operation::select_all("track-name"))
    }

    fn commit_name(&mut self) {
        if let Some((track, value)) = self.rename.take() {
            let name = value.trim();
            if !name.is_empty()
                && self
                    .session
                    .project()
                    .track(track)
                    .is_ok_and(|lane| lane.name != name)
            {
                self.command(Command::RenameTrack {
                    track,
                    name: name.to_owned(),
                });
            }
        }
    }

    fn release_header(&mut self) -> Task<Message> {
        let Some((track, Some(target))) = self.header_drag.take() else {
            return Task::none();
        };
        if track == target {
            let token = Uuid::new_v4();
            self.pending_rack = Some(token);
            self.rack.pending = Some(track);
            return Task::perform(
                async { tokio::time::sleep(Duration::from_millis(320)).await },
                move |()| Message::OpenRack(token),
            );
        } else if let Some(index) = self
            .session
            .project()
            .tracks
            .iter()
            .position(|lane| lane.id == target)
        {
            self.command(Command::ReorderTrack { track, index });
        }
        Task::none()
    }

    /// The timeline's zoom and scroll, kept within the project as it is now.
    fn view_scale(&self) -> timeline::Scale {
        self.scale.within(self.shown().duration_us())
    }

    /// Zooms around the playhead, bringing it to the middle when it was out of view.
    fn zoom_at_playhead(&mut self, px_per_s: f32) {
        let duration = self.shown().duration_us();
        let mut scale = self.view_scale();
        let mut x = scale.x(self.playhead);
        if !(0.0..=scale.width).contains(&x) {
            let middle = f64::from(scale.width / 2.0);
            scale = scale.scrolled(scale.scroll + f64::from(x) - middle, duration);
            x = scale.x(self.playhead);
        }
        self.scale = scale.zoomed(px_per_s, x, duration);
    }

    fn resize_lane(&mut self, change: lanes::Change) {
        match change {
            lanes::Change::Start(track) => {
                self.lane_resize = Some(lanes::Resize {
                    track,
                    height: self.heights.of(track),
                    from: None,
                });
            }
            lanes::Change::Reset(track) => {
                self.heights.reset(track);
                self.finish_lane();
            }
        }
    }

    fn finish_lane(&mut self) {
        self.lane_resize = None;
        if let Err(error) = self.heights.save(&store::root()) {
            self.notice = Some(format!("Could not save track heights · {error}"));
        }
    }

    fn resize_panel(&mut self, at: iced::Point) {
        let x = at.x;
        if let Some(resize) = &mut self.lane_resize {
            let from = *resize.from.get_or_insert(at.y);
            self.heights.set(resize.track, resize.height + at.y - from);
        }
        if let Some(side) = self.resizing {
            let width = if side == layout::Side::Inspector {
                self.window_width - x
            } else {
                x
            };
            self.widths.set(side, Some(width - 3.));
        }
    }
    fn finish_resize(&mut self) {
        if self.lane_resize.is_some() {
            return self.finish_lane();
        }
        self.resizing = None;
        if let Err(error) = self.widths.save(&store::root()) {
            self.notice = Some(format!("Could not save panel widths · {error}"));
        }
    }

    fn advance_playback(&mut self) {
        if let Some(playing) = &mut self.playing {
            playing.levels.refresh();
            self.playhead = playing.clock.within(playing.from, playing.looped);
            let end = self
                .preview_until
                .unwrap_or_else(|| self.session.project().duration_us());
            if self.playhead >= end {
                if let Some(take) = self.bank.playing {
                    self.stop();
                    if let Err(error) = self.candidate_action(candidates::Action::Compare(
                        (!take.is_nil()).then_some(take),
                    )) {
                        self.notice = Some(error);
                    }
                    return;
                }
                self.playhead = end;
                self.stop();
            }
        }
    }
    fn navigate(&mut self, page: Page) {
        if self.bank.playing.is_some() && page != Page::Narration {
            self.stop();
        }
        self.stop_asset();
        self.library.dragging = None;
        self.header_drag = None;
        self.commit_name();
        self.voices.stop_loop();
        if self.page == Page::Voices || matches!(page, Page::Voices | Page::Settings(_)) {
            self.stop();
            if let Some(speaker) = &mut self.speaker {
                speaker.preview = None;
            }
            self.palette = None;
        }
        if page == Page::Projects {
            self.projects = store::list();
            self.cuts = store::cuts(self.session.dir());
            self.checkpoints = store::checkpoints(self.session.dir());
        }
        self.page = page;
    }

    fn key(&mut self, event: &keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };
        if self.track_editor.is_some()
            && modifiers.alt()
            && matches!(
                key.as_ref(),
                Key::Named(Named::ArrowLeft | Named::ArrowRight)
            )
        {
            self.rack_action(rack::Action::Shift(matches!(
                key.as_ref(),
                Key::Named(Named::ArrowRight)
            )));
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Named(Named::Tab)) {
            return if modifiers.shift() {
                iced::widget::operation::focus_previous()
            } else {
                iced::widget::operation::focus_next()
            };
        }
        if matches!(key.as_ref(), Key::Named(Named::Escape))
            && (std::mem::take(&mut self.drag_dropped) || self.menu.take().is_some())
        {
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Named(Named::Escape))
            && self.palette.is_none()
            && let Some(shelf) = &self.rack.chains
        {
            self.chain_action(if shelf.previews() {
                chains::Action::Cancel
            } else {
                chains::Action::Close
            });
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Named(Named::Escape))
            && (self.rename.is_some() || self.header_drag.is_some())
        {
            self.rename = None;
            self.header_drag = None;
            return Task::none();
        }
        if matches!(self.page, Page::Settings(_)) {
            if matches!(key.as_ref(), Key::Named(Named::Escape)) {
                self.navigate(Page::Editor);
            }
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Character("k")) && modifiers.command() {
            if self.palette.take().is_some() {
                return Task::none();
            }
            self.palette = Some((String::new(), 0));
            return iced::widget::operation::focus(PALETTE_INPUT);
        }
        if let Some((query, _)) = &self.palette {
            // The last row asks an agent, once something is typed.
            let shown = palette::search(query)
                .into_iter()
                .filter(|entry| self.applies(entry.act))
                .count()
                + usize::from(!query.trim().is_empty());
            let Some((_, row)) = &mut self.palette else {
                return Task::none();
            };
            match key.as_ref() {
                Key::Named(Named::Escape) => self.palette = None,
                Key::Named(Named::ArrowDown) => *row = (*row + 1).min(shown.saturating_sub(1)),
                Key::Named(Named::ArrowUp) => *row = row.saturating_sub(1),
                _ => {}
            }
            return Task::none();
        }
        if self.page == Page::Projects {
            return Task::none();
        }
        if matches!(key.as_ref(), Key::Named(Named::Escape)) && self.drawing.take().is_some() {
            // Leave automation first; a second Escape clears the selection.
            self.picked = None;
            return Task::none();
        }
        if self.page == Page::Editor
            && modifiers.command()
            && matches!(key.as_ref(), Key::Character("r"))
            && let Some(id) = self
                .track_editor
                .or_else(|| self.selected.map(|at| at.track))
        {
            return self.rename_track(id);
        }
        match palette::bound(key, *modifiers) {
            Some(act) if self.applies(act) => self.act(act),
            Some(palette::Act::Split) if self.review.is_none() => {
                self.notice = self.split_blocker().map(str::to_owned);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn split_blocker(&self) -> Option<&'static str> {
        match self.selected.and_then(|target| self.clip(target)) {
            Some((_, clip)) => clip.split_blocker(self.playhead),
            None => Some("Select a clip to split."),
        }
    }

    /// Whether an action can run now; the palette greys out those that cannot.
    fn applies(&self, act: palette::Act) -> bool {
        use palette::Act;
        let edits = matches!(
            act,
            Act::Split
                | Act::Delete
                | Act::TrimStart
                | Act::TrimEnd
                | Act::FadeIn
                | Act::FadeOut
                | Act::LiftMarked
                | Act::NewScene
                | Act::SplitScene
                | Act::Undo
                | Act::Redo
        );
        if self.review.is_some() && edits {
            return false;
        }
        let project = self.session.project();
        match act {
            Act::Split => self.split_blocker().is_none(),
            Act::Delete => !self.chosen().is_empty(),
            Act::TrimStart | Act::TrimEnd => self.selected.and_then(|s| self.clip(s)).is_some(),
            Act::FadeIn | Act::FadeOut => self.fade_to_playhead(act == Act::FadeIn).is_some(),
            Act::Crossfade => self.crossfade_edge().is_some(),
            Act::Automation | Act::Pencil => {
                self.review.is_none()
                    && self
                        .selected
                        .and_then(|at| self.clip(at))
                        .is_some_and(|(track, _)| !track.parameters().is_empty())
            }
            Act::Automate(parameter) => self
                .selected
                .and_then(|at| self.clip(at))
                .is_some_and(|(track, _)| track.parameters().contains(&parameter)),
            Act::RenameClip => self.selected.is_some() && self.review.is_none(),
            Act::ClearMarks => self.marks != (None, None),
            Act::LiftMarked => self.marked_range().is_some(),
            Act::PreviousMark | Act::NextMark => self.jump_target(act == Act::NextMark).is_some(),
            Act::Undo => self.session.can_undo(),
            Act::Redo => self.session.can_redo(),
            Act::SplitScene => project
                .scene_at(self.playhead)
                .is_some_and(|scene| self.playhead > scene.start_us),
            Act::NewScene => self.new_scene_range().is_some(),
            Act::Export => !self.exporting,
            Act::CheckSound => !self.checking_sound,
            _ => true,
        }
    }

    /// Run a registered action through the same messages its buttons and keys send.
    #[allow(clippy::too_many_lines, reason = "one arm for each action")]
    fn act(&mut self, act: palette::Act) -> Task<Message> {
        use palette::Act;
        self.menu = None;
        let message = match act {
            Act::PlayPause => Message::PlayPause,
            Act::ToStart => Message::ToStart,
            Act::StepBack => Message::Step(false),
            Act::StepForward => Message::Step(true),
            Act::Split => Message::Split,
            Act::Delete => Message::Delete,
            Act::Undo => Message::Undo,
            Act::Redo => Message::Redo,
            Act::Import => Message::Import,
            Act::Export => Message::Export,
            Act::ZoomIn => Message::Zoom(self.scale.px_per_s * 1.25),
            Act::ZoomOut => Message::Zoom(self.scale.px_per_s / 1.25),
            Act::Fit => Message::Fit,
            Act::Snap => Message::ToggleSnap,
            Act::Loop => Message::ToggleLoop,
            Act::Story => Message::ToggleStory,
            Act::Media => Message::Page(Page::Media),
            Act::Narration => Message::Page(Page::Narration),
            Act::Voices => Message::Page(Page::Voices),
            Act::Projects => Message::Page(Page::Projects),
            Act::CheckSound => Message::CheckSound,
            Act::Deselect => Message::Deselect,
            Act::NewScene => {
                self.new_scene();
                return Task::none();
            }
            Act::TrimStart | Act::TrimEnd => {
                let edge = if act == Act::TrimStart {
                    cueframe_core::marks::Edge::Start
                } else {
                    cueframe_core::marks::Edge::End
                };
                if let Some(ClipRef { track, clip }) = self.selected {
                    match self
                        .session
                        .project()
                        .trim_to(track, clip, edge, self.playhead)
                    {
                        Ok(trim) => {
                            self.command(trim);
                        }
                        Err(error) => self.notice = Some(error.to_string()),
                    }
                }
                return Task::none();
            }
            Act::Automation => {
                let shown = self.drawing.is_some();
                let clip = self.selected.map(|at| at.clip).filter(|_| !shown);
                self.pencil = false;
                Message::DrawGain(clip)
            }
            Act::Pencil => {
                self.pencil = self.drawing.is_none() || !self.pencil;
                Message::DrawGain(self.selected.map(|at| at.clip))
            }
            Act::Automate(parameter) => Message::Automate(parameter),
            Act::RenameClip => return self.rename_clip(),
            Act::FadeIn | Act::FadeOut => {
                if let Some((edge, length_us)) = self.fade_to_playhead(act == Act::FadeIn) {
                    self.set_fade(edge, length_us);
                }
                return Task::none();
            }
            Act::Crossfade => {
                if let Some(edge) = self.crossfade_edge() {
                    let change = if self.crossfade(edge).is_some() {
                        join::Change::Remove
                    } else {
                        join::Change::Add
                    };
                    self.change_crossfade(edge, change);
                }
                return Task::none();
            }
            Act::MarkIn | Act::MarkOut => {
                let at = Some(self.playhead);
                self.marks = if act == Act::MarkIn {
                    (at, self.marks.1.filter(|&out| out > self.playhead))
                } else {
                    (self.marks.0.filter(|&start| start < self.playhead), at)
                };
                return Task::none();
            }
            Act::ClearMarks => {
                self.marks = (None, None);
                return Task::none();
            }
            Act::LiftMarked => {
                if let Some((start_us, end_us)) = self.marked_range()
                    && self
                        .command(Command::LiftRange { start_us, end_us })
                        .is_some()
                {
                    self.marks = (None, None);
                    self.selected = None;
                    return self.update(Message::Seek(start_us));
                }
                return Task::none();
            }
            Act::PreviousMark | Act::NextMark => match self.jump_target(act == Act::NextMark) {
                Some(at) => Message::Seek(at),
                None => return Task::none(),
            },
            Act::SplitScene => {
                if let Some(scene) = self.session.project().scene_at(self.playhead) {
                    let scene = scene.id;
                    self.command(Command::SplitScene {
                        scene,
                        at_us: self.playhead,
                        right: None,
                    });
                }
                return Task::none();
            }
        };
        self.update(message)
    }

    fn marked_range(&self) -> Option<(Micros, Micros)> {
        match self.marks {
            (Some(start), Some(end)) if end > start => Some((start, end)),
            _ => None,
        }
    }

    /// The next or previous marker: scene and clip edges from the project, plus the marks.
    fn jump_target(&self, forward: bool) -> Option<Micros> {
        let extra: Vec<Micros> = [self.marks.0, self.marks.1].into_iter().flatten().collect();
        self.session
            .project()
            .next_mark(self.playhead, forward, &extra)
    }

    /// A new scene spans the selected clip, or runs from the playhead to the next scene or the
    /// end of the project.
    fn new_scene_range(&self) -> Option<(Micros, Micros)> {
        let project = self.session.project();
        if let Some((_, clip)) = self.selected.and_then(|s| self.clip(s)) {
            return Some((clip.start_us, clip.end_us()));
        }
        let end = project
            .scenes
            .iter()
            .map(|s| s.start_us)
            .filter(|&start| start > self.playhead)
            .min()
            .unwrap_or(project.duration_us());
        (end > self.playhead && project.scene_at(self.playhead).is_none())
            .then_some((self.playhead, end))
    }

    fn new_scene(&mut self) {
        let Some((start_us, end_us)) = self.new_scene_range() else {
            return;
        };
        let name = format!("Scene {}", self.session.project().scenes.len() + 1);
        if let Some(result) = self.command(Command::AddScene {
            name: name.clone(),
            start_us,
            end_us,
            id: None,
        }) && let Some(&id) = result.created.first()
        {
            self.selected = None;
            self.scene = Some((id, name));
        }
    }

    /// The palette over the editor: a search field and the matching actions with their keys.
    fn palette_view(&self) -> Option<Element<'_, Message>> {
        let (query, row) = self.palette.as_ref()?;
        let mut list = column![].spacing(2);
        let mut shown = 0;
        for entry in palette::search(query) {
            let applies = self.applies(entry.act);
            let chosen = applies && shown == *row;
            let keys = entry.keys.map(palette::label).unwrap_or_default();
            list = list.push(
                button(
                    row![
                        text(entry.name).size(14).width(Length::Fill),
                        text(keys).size(12).color(style::MUTED),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 10])
                .style(style::nav(chosen))
                .on_press_maybe(applies.then_some(Message::Act(entry.act))),
            );
            shown += usize::from(applies);
        }
        if !query.trim().is_empty() {
            list = list.push(
                button(
                    row![
                        text(format!("Ask agent: “{}”", query.trim()))
                            .size(14)
                            .width(Length::Fill),
                        text("Draft for review").size(12).color(style::MUTED),
                    ]
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([6, 10])
                .style(style::nav(shown == *row))
                .on_press(Message::AskAgent(query.clone())),
            );
        }
        let panel = container(
            column![
                text_input("Search actions, or ask the agent", query)
                    .id(PALETTE_INPUT)
                    .on_input(Message::PaletteQuery)
                    .on_submit(Message::PaletteRun)
                    .padding(10),
                scrollable(list).height(Length::Shrink),
                style::label("↑ ↓ choose · Enter runs · Esc closes"),
            ]
            .spacing(8),
        )
        .width(460)
        .max_height(420)
        .padding(12)
        .style(style::card);
        Some(iced::widget::opaque(
            container(panel)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(iced::Padding::new(0.0).top(80.0)),
        ))
    }

    /// Sends a request with what is selected to the connected agent. Refused, with nothing
    /// changed, when no agent is connected.
    fn ask_agent(&mut self, text: &str) {
        let project = self.session.project();
        let scene = self
            .scene
            .as_ref()
            .and_then(|(id, _)| project.scene(*id).ok())
            .or_else(|| project.scene_at(self.playhead));
        let clip = self.selected.and_then(|timeline::ClipRef { track, clip }| {
            project
                .tracks
                .iter()
                .find(|t| t.id == track)
                .and_then(|t| t.clips.iter().find(|c| c.id == clip))
                .map(|c| {
                    serde_json::json!({ "track": track, "clip": clip, "start_us": c.start_us, "end_us": c.end_us() })
                })
        });
        let context = serde_json::json!({
            "playhead_us": self.playhead,
            "revision": self.session.revision(),
            "scene": scene.map(|s| serde_json::json!({ "id": s.id, "name": s.name, "start_us": s.start_us, "end_us": s.end_us })),
            "clip": clip,
            "marked": match self.marks { (Some(a), Some(b)) => Some([a.min(b), a.max(b)]), _ => None },
        });
        self.notice = Some(match self.agents.ask(text, context, &self.session) {
            Ok(_) => format!(
                "Asked the agent: “{}”. Its draft opens for review here.",
                text.trim()
            ),
            Err(error) => error,
        });
    }

    fn switch(&mut self, dir: PathBuf, project: Project) -> Task<Message> {
        self.stop();
        self.dialogue = dialogue::Queue::default();
        self.narration = narration::Narration::new();
        self.narration.ready = matches!(self.engine, EngineState::Ready);
        self.selection(Message::Deselect);
        self.header_drag = None;
        self.rename = None;
        self.delivery = None;
        self.sound_check = None;
        self.stop_asset();
        self.bank = candidates::Bank::default();
        self.library = library::Library::default();
        self.session.open(dir, project);
        self.agents.jobs_mut().cancel_all();
        self.solo = None;
        self.track_editor = None;
        self.adding_track = false;
        self.audio.clear();
        self.videos.clear();
        self.frame = None;
        self.decoding = None;
        self.loading.clear();
        self.selected = None;
        self.group.clear();
        self.marks = (None, None);
        self.looping = None;
        self.playhead = 0;
        self.scale.scroll = 0.0;
        self.page = Page::Editor;
        self.fingerprints.clear();
        self.timing_words = None;
        self.words_problem = None;
        Task::batch([self.load_audio(), self.check_words()])
    }

    /// Decodes every sound in the library that is not loaded yet, off the UI thread.
    /// Fingerprints the audio behind stored word timings, so stale ones are shown as stale.
    fn check_words(&self) -> Task<Message> {
        let project = self.session.project();
        let files: Vec<_> = project
            .alignments
            .keys()
            .filter(|id| !self.fingerprints.contains_key(id))
            .filter_map(|id| project.asset(*id))
            .map(|a| (a.id, store::media_path(self.session.dir(), a)))
            .collect();
        if files.is_empty() {
            return Task::none();
        }
        Task::perform(words::fingerprints(files), Message::Fingerprinted)
    }

    fn load_audio(&mut self) -> Task<Message> {
        let wanted: Vec<_> = self
            .session
            .project()
            .assets
            .iter()
            .filter(|a| matches!(a.kind, AssetKind::Audio | AssetKind::Video))
            .filter(|a| {
                !self.audio.contains_key(&a.id)
                    && !self.videos.contains_key(&a.id)
                    && !self.loading.contains(&a.id)
            })
            .map(|a| (a.id, a.kind, store::media_path(self.session.dir(), a)))
            .collect();
        let mut tasks = Vec::new();
        for (id, kind, path) in wanted {
            self.loading.insert(id);
            tasks.push(if kind == AssetKind::Video {
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || video::probe(&path).map(Arc::new))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    move |result| Message::Probed(id, result),
                )
            } else {
                let dir = self.session.dir().to_path_buf();
                let (cache_dir, cache_path) = (dir.clone(), path.clone());
                let cached = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            peaks::load(&cache_dir, id, &cache_path).map(Arc::from)
                        })
                        .await
                        .ok()
                        .flatten()
                    },
                    move |peaks| Message::CachedPeaks(id, peaks),
                );
                let decoded = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let pcm = media::decode(&path)?;
                            peaks::remember(&dir, id, &path, &pcm.peaks);
                            Ok(Arc::new(pcm))
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    move |result| Message::Decoded(id, result),
                );
                Task::batch([cached, decoded])
            });
        }
        Task::batch(tasks)
    }

    /// Decodes the next thumbnail the visible timeline is missing, one at a time.
    fn refresh_thumbs(&mut self) -> Task<Message> {
        self.thumbs.retain_assets(self.session.project());
        let mut wanted = thumbs::wanted(
            self.session.project(),
            &self.videos,
            self.scale.px_per_s,
            self.view_scale().view(),
        );
        if self.story_open {
            for scene in &self.shown().scenes {
                if let Some(compose::Shot::Video(id, pts, _)) =
                    compose::shot_at(self.shown(), &self.videos, scene.start_us)
                    && !wanted.contains(&(id, pts))
                    && wanted.len() < thumbs::CAPACITY
                {
                    wanted.push((id, pts));
                }
            }
        }
        if self.page == Page::Media {
            if let Some(id) = self.library.preview
                && self.videos.contains_key(&id)
            {
                wanted.insert(0, (id, self.library.frame));
            }
            let posters = self
                .session
                .project()
                .assets
                .iter()
                .filter(|asset| {
                    asset.kind == AssetKind::Video
                        && self.library.matches(asset)
                        && self.videos.contains_key(&asset.id)
                })
                .map(|asset| (asset.id, 0))
                .take(thumbs::CAPACITY / 2);
            wanted.extend(posters);
            wanted.truncate(thumbs::CAPACITY);
        }
        self.thumbs.touch(&wanted);
        if self.thumbs.decoding.is_some() {
            return Task::none();
        }
        let Some(key) = self.thumbs.missing(&wanted) else {
            return Task::none();
        };
        let (Some(asset), Some(info)) = (
            self.session.project().asset(key.0),
            self.videos.get(&key.0).cloned(),
        ) else {
            return Task::none();
        };
        let path = store::media_path(self.session.dir(), asset);
        self.thumbs.decoding = Some(key);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    video::frame_at(&path, &info, key.1, thumbs::WIDTH).map(Arc::new)
                })
                .await
                .map_err(|e| e.to_string())?
            },
            move |result| Message::Thumb(key, result),
        )
    }

    /// Composes the picture under the playhead, as a render would at preview size, unless it is
    /// showing or a composition is running.
    fn refresh_frame(&mut self) -> Task<Message> {
        let shot = compose::shot_at(
            self.shown(),
            &self.videos,
            preview_time(self.playhead, self.shown().duration_us()),
        );
        let style = self.shown().caption_style;
        if style.burn_in && self.preview_cues.0 != self.shown_key() {
            self.preview_cues = (self.shown_key(), self.shown().captions().0);
        }
        let caption = crate::burn::text_at(&self.preview_cues.1, style, self.playhead);
        let Some(shot) = shot.filter(|shot| *shot != compose::Shot::Empty || caption.is_some())
        else {
            // Nothing to show here: drop the old picture rather than leave it standing in a gap.
            self.frame = None;
            self.decoding = None;
            return Task::none();
        };
        let brand = &self.shown().brand;
        let canvas = self.shown().aspect.canvas();
        let look = (
            shot,
            caption,
            (brand.font.clone(), brand.background),
            (canvas.0 / 2, canvas.1 / 2),
        );
        if self.frame.as_ref().is_some_and(|(l, _)| *l == look) || self.decoding.is_some() {
            return Task::none();
        }
        self.decoding = Some(look.clone());
        let project = self.shown().clone();
        let dir = self.session.dir().to_path_buf();
        let videos = self.videos.clone();
        let task_look = look.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut frame = compose::render(&shot, &project, &dir, &videos, task_look.3)?;
                    if let Some(text) = &task_look.1 {
                        crate::burn::caption(
                            &mut frame,
                            text,
                            project.caption_style,
                            project.brand.font.as_deref(),
                        );
                    }
                    Ok::<_, String>(Arc::new(frame))
                })
                .await
                .map_err(|e| e.to_string())?
            },
            move |result| Message::FrameDecoded(look.clone(), result),
        )
    }

    fn clip(&self, at: ClipRef) -> Option<(&cueframe_core::Track, &Clip)> {
        let track = self
            .session
            .project()
            .tracks
            .iter()
            .find(|t| t.id == at.track)?;
        Some((track, track.clips.iter().find(|c| c.id == at.clip)?))
    }

    /// Applies a change as one undo step, or explains why it was refused.
    fn edit<T>(&mut self, change: impl FnOnce(&mut Project) -> Result<T, EditError>) -> Option<T> {
        if self.reviewing() {
            return None;
        }
        match self.session.edit(None, change) {
            Ok(value) => {
                self.restart();
                Some(value)
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                None
            }
        }
    }

    fn after_history(&mut self) {
        self.solo = self
            .solo
            .filter(|id| self.session.project().track(*id).is_ok());
        self.track_editor = self
            .track_editor
            .filter(|id| self.session.project().track(*id).is_ok());
        self.adding_track = false;
        if self.selected.is_some_and(|s| self.clip(s).is_none()) {
            self.selected = None;
        }
        self.restart();
    }

    fn adjust(&mut self, adjust: Adjust) {
        let heard = adjust.sound_of();
        let command = match adjust {
            Adjust::ClipGain(gain_db) => {
                let Some(ClipRef { track, clip }) = self.selected else {
                    return;
                };
                Command::ClipGain {
                    track,
                    clip,
                    gain_db,
                }
            }
            Adjust::FadeBend(edge, bend) => {
                let Some((_, clip)) = self.selected.and_then(|at| self.clip(at)) else {
                    return;
                };
                if let Some((at, fade)) = self.crossfade(edge) {
                    Command::Crossfade {
                        track: at.track,
                        clip: at.clip,
                        crossfade: Some(Crossfade { bend, ..fade }),
                    }
                } else {
                    let Some(fade) = clip.fade(edge) else {
                        return;
                    };
                    let Ok(points) = clip.with_fade(edge, Fade { bend, ..fade }) else {
                        return;
                    };
                    let Some(ClipRef { track, clip }) = self.selected else {
                        return;
                    };
                    Command::Automation {
                        parameter: Parameter::Volume,
                        track,
                        clip,
                        points,
                    }
                }
            }
            Adjust::DeEss(track, amount) => Command::DeEss { track, amount },
            Adjust::Cleanup(track, cleanup) => Command::VoiceCleanup { track, cleanup },
            Adjust::TrackGain(track, gain_db) => Command::TrackGain { track, gain_db },
            Adjust::Picture(picture) => {
                let Some(ClipRef { track, clip }) = self.selected else {
                    return;
                };
                Command::ClipPicture {
                    track,
                    clip,
                    picture,
                }
            }
            Adjust::Speed(speed) => {
                let Some(ClipRef { track, clip }) = self.selected else {
                    return;
                };
                Command::ClipSpeed { track, clip, speed }
            }
            Adjust::Tone(track, knob, value) => {
                let Ok(lane) = self.session.project().track(track) else {
                    return;
                };
                let mut tone = lane.active_tone();
                match knob {
                    Knob::Warmth => tone.warmth = value,
                    Knob::Clarity => tone.clarity = value,
                    Knob::Air => tone.air = value,
                    Knob::Evenness => tone.evenness = value,
                }
                Command::Tone { track, tone }
            }
            Adjust::Effects(track, effects) => Command::TrackEffects {
                track,
                effects: Some(effects),
            },
            Adjust::Title(title) => {
                if title.trim().is_empty() {
                    return;
                }
                let title: String = title.chars().take(200).collect();
                let _ = self.session.adjust(|project| {
                    project.title = title;
                    Ok(())
                });
                return;
            }
        };
        if let Err(error) = self
            .session
            .adjust(|project| project.apply(command).map(drop))
        {
            self.notice = Some(error.to_string());
            return;
        }
        self.hear(heard);
    }

    /// Plays the new settings of the track being adjusted, if the running mix can.
    fn hear(&mut self, track: Option<Uuid>) {
        let live = self.playing.as_ref().and_then(|playing| {
            let track = self.session.project().track(track?).ok()?;
            Some(playing.live.as_ref()?.send(track))
        });
        self.adjusted_live = Some(self.adjusted_live.unwrap_or(true) && live == Some(true));
    }

    /// Ends a gesture as one undo step. What the running mix could not change is picked up by
    /// starting it again here.
    fn finish_adjusting(&mut self) {
        self.session.finish_gesture();
        if self.adjusted_live.take() != Some(true) {
            self.restart();
        }
    }

    fn command(&mut self, command: Command) -> Option<CommandResult> {
        if self.reviewing() {
            return None;
        }
        let command = compose::with_sources(command, &self.videos);
        match self.session.apply(None, command) {
            Ok(result) => {
                self.restart();
                Some(result)
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                None
            }
        }
    }

    fn set_curve(
        &mut self,
        at: ClipRef,
        parameter: Parameter,
        points: Vec<cueframe_core::GainPoint>,
    ) {
        self.command(Command::Automation {
            parameter,
            track: at.track,
            clip: at.clip,
            points,
        });
    }

    #[allow(clippy::too_many_lines, reason = "one arm for each gesture")]
    fn gesture(&mut self, gesture: Gesture) {
        if self.review.is_some()
            && matches!(
                gesture,
                Gesture::Gain(..)
                    | Gesture::Fade(..)
                    | Gesture::Crossfade(..)
                    | Gesture::MoveOver { .. }
                    | Gesture::Move { .. }
                    | Gesture::Trim { .. }
                    | Gesture::Camera { .. }
            )
        {
            self.notice = Some("Reviewing a draft is read-only. Choose Done to edit.".into());
            return;
        }
        if matches!(gesture, Gesture::Dropped) {
            self.drag_dropped = true;
            return;
        }
        self.drag_dropped = false;
        // Drawing a curve, seeking, looking around and choosing a clip on the rack's own track
        // leave it open.
        let stays =
            matches!(&gesture, Gesture::Select(at, _) if Some(at.track) == self.track_editor);
        if !stays
            && !matches!(
                gesture,
                Gesture::Gain(..)
                    | Gesture::Pick(_)
                    | Gesture::Seek(_)
                    | Gesture::Zoom(..)
                    | Gesture::Scroll(_)
                    | Gesture::Fit
            )
        {
            self.track_editor = None;
        }
        self.adding_track = false;
        match gesture {
            Gesture::Dropped => {}
            Gesture::Zoom(factor, x) => {
                let scale = self.view_scale();
                let duration = self.shown().duration_us();
                self.scale = scale.zoomed(scale.px_per_s * factor, x, duration);
            }
            Gesture::Scroll(to) => {
                self.scale = self.view_scale().scrolled(to, self.shown().duration_us());
            }
            Gesture::Fit => self.scale = self.scale.fitted(self.shown().duration_us()),
            Gesture::Fade(target, points) => {
                self.selected = Some(target);
                self.scene = None;
                self.set_curve(target, Parameter::Volume, points);
            }
            Gesture::Crossfade(at, crossfade) => {
                self.selected = Some(at);
                self.scene = None;
                self.set_crossfade(at, crossfade);
            }
            Gesture::MoveOver { clip, to, start } => {
                let over = Command::MoveOver {
                    track: clip.track,
                    clip: clip.clip,
                    to,
                    start_us: start,
                    shape: cueframe_core::join::Shape::default(),
                };
                if self.command(over).is_some() {
                    self.selected = Some(ClipRef { track: to, ..clip });
                }
            }
            Gesture::PlaceAsset(id, lane, start) => self.drop_asset(id, lane, start),
            Gesture::Gain(target, points, point) => {
                self.set_curve(target, self.parameter, points);
                self.picked = point;
                self.point_typed = None;
            }
            Gesture::Pick(point) => {
                self.picked = Some(point);
                self.point_typed = None;
            }
            Gesture::Menu(target, at) => {
                self.selected = Some(target);
                self.scene = None;
                self.menu = Some(at);
            }
            Gesture::Select(clip, time) => {
                if let Some(at) = time {
                    self.seek(at);
                }
                self.story_pick = None;
                if self.drawing != Some(clip.clip) {
                    self.drawing = None;
                }
                self.selected = Some(clip);
                self.scene = None;
            }
            Gesture::Toggle(at) => self.toggle_clip(at),
            Gesture::Choose(clips, false) => self.choose(clips),
            Gesture::Choose(clips, true) => self.add_clips(clips),
            Gesture::Shift { clips, by_us, copy } => self.shift_clips(clips, by_us, copy),
            Gesture::Background(at) => {
                self.group.clear();
                self.drawing = None;
                self.selected = None;
                self.scene = None;
                self.seek(at);
            }
            Gesture::Seek(at) => self.seek(at),
            Gesture::Move { clip, to, start } => {
                if self
                    .command(Command::Move {
                        track: clip.track,
                        clip: clip.clip,
                        to,
                        start_us: start,
                    })
                    .is_some()
                {
                    self.selected = Some(ClipRef {
                        track: to,
                        clip: clip.clip,
                    });
                }
            }
            Gesture::Trim { clip, start, end } => {
                self.selected = Some(clip);
                self.command(Command::Trim {
                    track: clip.track,
                    clip: clip.clip,
                    start_us: start,
                    end_us: end,
                });
            }
            Gesture::Camera {
                clip: at,
                index,
                start,
                end,
            } => {
                let Some((_, clip)) = self.clip(at) else {
                    return;
                };
                let mut moves = clip.camera.clone();
                let Some(item) = moves.get_mut(index) else {
                    return;
                };
                *item = item.spanning(clip.source_at(start), clip.source_at(end));
                self.command(Command::SetCamera {
                    track: at.track,
                    clip: at.clip,
                    moves,
                });
            }
        }
    }

    /// The next or previous frame of the video under the playhead, or a 30 fps grid step where
    /// no video is showing. Grid steps are computed from frame numbers, so they never drift.
    fn step_target(&self, forward: bool) -> Micros {
        let project = self.session.project();
        let probe = if forward {
            self.playhead
        } else {
            self.playhead.saturating_sub(1)
        };
        let showing = project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Video)
            .flat_map(|t| &t.clips)
            .find(|c| c.start_us <= probe && probe < c.end_us())
            .and_then(|c| Some((c, self.videos.get(&c.asset_id)?)));
        if let Some((clip, info)) = showing {
            let placed = video::Placed {
                start_us: clip.start_us,
                end_us: clip.end_us(),
                source_in_us: clip.source_in_us,
                speed: clip.speed,
            };
            if let Some(at) = video::step(info, placed, self.playhead, forward) {
                return at;
            }
        }
        let grid = |frame: u64| frame * 1_000_000 / 30;
        let frame = self.playhead * 30 / 1_000_000;
        if forward {
            grid(frame + 1).min(project.duration_us().max(self.playhead))
        } else if grid(frame) < self.playhead {
            grid(frame)
        } else {
            grid(frame.saturating_sub(1))
        }
    }

    /// Window capture: list windows, count down from 3, record until Stop, import the file.
    fn capture_message(&mut self, step: Capturing) -> Task<Message> {
        let tick = || {
            Task::perform(
                tokio::time::sleep(std::time::Duration::from_secs(1)),
                |()| Message::Capture(Capturing::Tick),
            )
        };
        match step {
            Capturing::List if cfg!(target_os = "linux") => return self.begin_capture(None),
            Capturing::List => {
                self.capture = Capture::Listing;
                return Task::perform(
                    async {
                        tokio::task::spawn_blocking(capture::windows)
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |windows| Message::Capture(Capturing::Listed(windows)),
                );
            }
            Capturing::Listed(Ok(windows)) if !windows.is_empty() => {
                self.capture = Capture::Choosing(windows);
            }
            Capturing::Listed(result) => {
                self.capture = Capture::Idle;
                self.notice = Some(
                    result
                        .err()
                        .unwrap_or_else(|| "No windows can be recorded.".into()),
                );
            }
            Capturing::Choose(window) => {
                self.capture = Capture::Counting { window, left: 3 };
                return tick();
            }
            Capturing::Tick => match std::mem::take(&mut self.capture) {
                Capture::Counting { window, left } if left > 1 => {
                    self.capture = Capture::Counting {
                        window,
                        left: left - 1,
                    };
                    return tick();
                }
                Capture::Counting { window, .. } => return self.begin_capture(Some(window)),
                other => self.capture = other,
            },
            Capturing::Stop => {
                if let Capture::Recording { stopper, .. } = &mut self.capture {
                    if let Some(stopper) = stopper.take() {
                        capture::stop(stopper);
                    }
                    self.capture = Capture::Stopping;
                }
            }
            Capturing::Cancel => {
                if matches!(
                    self.capture,
                    Capture::Choosing(_) | Capture::Counting { .. }
                ) {
                    self.capture = Capture::Idle;
                }
            }
            Capturing::Done(result) => return self.import_capture(result),
        }
        Task::none()
    }

    fn begin_capture(&mut self, window: Option<capture::Window>) -> Task<Message> {
        let extension = if cfg!(target_os = "linux") {
            "webm"
        } else if cfg!(windows) {
            "mp4"
        } else {
            "mov"
        };
        let file =
            std::env::temp_dir().join(format!("cueframe-capture-{}.{extension}", Uuid::new_v4()));
        match capture::start(window.as_ref(), &file) {
            Ok(mut recording) => {
                let stopper = recording.stopper();
                let label = window.map_or_else(
                    || "Window capture via desktop picker".into(),
                    |window| format!("Recording {}", window.label()),
                );
                self.capture = Capture::Recording { label, stopper };
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || recording.wait())
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |done| Message::Capture(Capturing::Done(done)),
                );
            }
            Err(error) => self.notice = Some(error),
        }
        Task::none()
    }

    /// Imports a finished window recording, or says why there is none.
    fn import_capture(&mut self, result: Result<capture::Recorded, String>) -> Task<Message> {
        self.capture = Capture::Idle;
        let recorded = match result {
            Ok(recorded) => recorded,
            Err(error) => {
                self.notice = Some(error);
                return Task::none();
            }
        };
        self.notice = Some(match &recorded.early {
            Some(why) => format!("{why} Imported the {:.1} s recorded.", recorded.seconds),
            None => format!("Imported a {:.1} s window recording.", recorded.seconds),
        });
        let dir = self.session.dir().to_path_buf();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let imported = store::import(&dir, &recorded.file)
                        .and_then(|assets| {
                            // The video comes last; its events go beside its media file.
                            if let (Some(events), Some((video, _))) =
                                (&recorded.events, assets.last())
                            {
                                store::attach_events(&dir, video, events)?;
                            }
                            Ok(assets)
                        })
                        .map(|assets| {
                            assets
                                .into_iter()
                                .map(|(asset, pcm)| (asset, pcm.map(Arc::new)))
                                .collect()
                        });
                    let _ = std::fs::remove_file(&recorded.file);
                    if let Some(events) = &recorded.events {
                        let _ = std::fs::remove_file(events);
                    }
                    vec![imported]
                })
                .await
                .unwrap_or_default()
            },
            Message::Imported,
        )
    }

    /// The capture bar under the top bar: the window list, the countdown or Stop.
    fn capture_view(&self) -> Option<Element<'_, Message>> {
        let send = |step| Message::Capture(step);
        let cancel = || {
            button(text("Cancel").size(12))
                .style(style::ghost)
                .on_press(send(Capturing::Cancel))
        };
        let bar: Element<'_, Message> = match &self.capture {
            Capture::Idle => return None,
            Capture::Listing => style::label("Looking for windows…"),
            Capture::Choosing(windows) => {
                let mut list = column![
                    row![
                        text("Choose a window to record")
                            .size(13)
                            .font(style::BOLD)
                            .width(Length::Fill),
                        cancel(),
                    ]
                    .align_y(Alignment::Center)
                ]
                .spacing(4);
                for window in windows {
                    list = list.push(
                        button(text(window.label()).size(12))
                            .width(Length::Fill)
                            .style(style::ghost)
                            .on_press(send(Capturing::Choose(window.clone()))),
                    );
                }
                scrollable(list).height(Length::Shrink).into()
            }
            Capture::Counting { window, left } => row![
                text(format!("Recording {} in {left}…", window.app))
                    .size(13)
                    .width(Length::Fill),
                cancel(),
            ]
            .align_y(Alignment::Center)
            .into(),
            Capture::Recording { label, .. } => row![
                text("●").size(12).color(style::DANGER),
                text(label.as_str()).size(13).width(Length::Fill),
                button(text("Stop").size(12))
                    .style(style::primary)
                    .on_press(send(Capturing::Stop)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into(),
            Capture::Stopping => style::label("Finishing the recording…"),
        };
        Some(
            container(bar)
                .padding([8, 16])
                .style(style::panel)
                .max_height(320)
                .into(),
        )
    }

    /// Camera moves suggested from the clip's recorded clicks, with a note for the review, or
    /// why there are none.
    fn suggest_camera(&self, track: Uuid, clip: Uuid) -> Result<(Vec<Command>, String), String> {
        let project = self.session.project();
        let asset = project
            .track(track)
            .ok()
            .and_then(|t| t.clips.iter().find(|c| c.id == clip))
            .and_then(|c| project.asset(c.asset_id))
            .ok_or("Choose a picture clip.")?;
        let events = store::capture_events(self.session.dir(), asset)?.ok_or(
            "This clip was not captured with click data, so nothing is suggested; draw a zoom by hand.",
        )?;
        let found = project
            .suggest_camera(track, clip, &events)
            .map_err(|e| e.to_string())?;
        if found.is_empty() {
            return Err(
                "No clicks show in this clip, so nothing is suggested; draw a zoom by hand.".into(),
            );
        }
        let note = format!(
            "{} suggested camera moves from {} clicks. Accept, adjust or discard them.",
            found.len(),
            found.iter().map(|s| s.clicks).sum::<usize>()
        );
        Ok((found.into_iter().map(|s| s.command).collect(), note))
    }

    /// Applies `commands` to a new draft of the person's and opens it in Review, so the change is
    /// seen before and after and accepted as one undo step, or discarded.
    fn preview_in_draft(&mut self, commands: Vec<Command>, note: String) -> Task<Message> {
        let person = session::Actor::Person;
        let drafted = self.session.fork_draft(person).and_then(|draft| {
            self.session
                .edit_draft(person, draft, None, commands)
                .map(|_| draft)
                .inspect_err(|_| {
                    let _ = self.session.discard_draft(person, draft);
                })
        });
        match drafted {
            Ok(draft) => {
                self.notice = Some(note);
                self.review_message(Message::Review(Some(draft)))
            }
            Err(error) => {
                self.notice = Some(error.to_string());
                Task::none()
            }
        }
    }

    /// Edits the project's look, saves it as a style, or previews a saved style as a draft.
    fn brand_message(&mut self, edit: BrandEdit) -> Task<Message> {
        let mut style = self.session.project().brand_style("This project");
        match edit {
            BrandEdit::FontTyped(font) => {
                self.font_typed = Some(font);
                return Task::none();
            }
            BrandEdit::Font => {
                let typed = self.font_typed.take().unwrap_or_default();
                style.brand.font = Some(typed.trim().to_owned()).filter(|f| !f.is_empty());
            }
            BrandEdit::Background(colour) => style.brand.background = colour,
            BrandEdit::Motion(motion) => style.brand.motion = motion,
            BrandEdit::StyleName(name) => {
                self.style_name = name;
                return Task::none();
            }
            BrandEdit::Save => {
                let saved = self.session.project().brand_style(&self.style_name);
                self.notice = match store::save_style(&saved) {
                    Ok(()) => {
                        self.styles = store::styles();
                        self.style_name.clear();
                        None
                    }
                    Err(error) => Some(error),
                };
                return Task::none();
            }
            BrandEdit::Preview(index) => {
                let Some(saved) = self.styles.get(index).cloned() else {
                    return Task::none();
                };
                let note = match &saved.brand.font {
                    Some(font) if !crate::burn::font_available(font) => format!(
                        "“{font}” is not installed here, so captions use the usual font. The style still names {font}."
                    ),
                    _ => format!(
                        "Previewing “{}”. Accept to apply it as one undo step.",
                        saved.name
                    ),
                };
                return self.preview_in_draft(vec![Command::ApplyBrand { style: saved }], note);
            }
        }
        self.command(Command::ApplyBrand { style });
        Task::none()
    }

    /// The project's look (caption font, canvas colour, camera easing) and the saved styles.
    fn brand_view(&self) -> Element<'_, Message> {
        use cueframe_core::camera::Motion;
        let brand = &self.session.project().brand;
        let chip = |name: &'static str, on: bool, edit: BrandEdit| {
            button(text(name).size(11))
                .padding([2, 8])
                .style(style::chip(on))
                .on_press(Message::Brand(edit))
        };
        let font = self
            .font_typed
            .clone()
            .or_else(|| brand.font.clone())
            .unwrap_or_default();
        let mut panel = column![
            text("Brand style").size(14).font(style::BOLD),
            text_input("Caption font (Fira Sans)", &font)
                .on_input(|f| Message::Brand(BrandEdit::FontTyped(f)))
                .on_submit(Message::Brand(BrandEdit::Font))
                .padding(6),
        ]
        .spacing(6);
        if let Some(missing) = brand
            .font
            .as_ref()
            .filter(|f| !crate::burn::font_available(f))
        {
            panel = panel.push(
                text(format!(
                    "{missing} is not installed; captions use Fira Sans."
                ))
                .size(11)
                .color(style::DANGER),
            );
        }
        let mut colours = row![].spacing(4);
        for (name, rgb) in [
            ("Black", [0, 0, 0]),
            ("Charcoal", [32, 34, 38]),
            ("Navy", [16, 24, 48]),
            ("White", [255, 255, 255]),
        ] {
            colours = colours.push(chip(
                name,
                brand.background == rgb,
                BrandEdit::Background(rgb),
            ));
        }
        let mut easing = row![].spacing(4);
        for (name, motion) in [
            ("Smooth", Motion::Smooth),
            ("Glide", Motion::Glide),
            ("Linear", Motion::Linear),
        ] {
            easing = easing.push(chip(
                name,
                brand.motion == motion,
                BrandEdit::Motion(motion),
            ));
        }
        panel = panel
            .push(style::label("Canvas"))
            .push(row![colours].wrap())
            .push(style::label("Camera moves"))
            .push(easing)
            .push(
                row![
                    text_input("Style name", &self.style_name)
                        .on_input(|n| Message::Brand(BrandEdit::StyleName(n)))
                        .on_submit(Message::Brand(BrandEdit::Save))
                        .padding(6),
                    button(text("Save style").size(12))
                        .style(style::ghost)
                        .on_press(Message::Brand(BrandEdit::Save)),
                ]
                .spacing(6),
            );
        for (index, saved) in self.styles.iter().enumerate() {
            panel = panel.push(
                row![
                    text(&saved.name).size(12).width(Length::Fill),
                    button(text("Preview").size(11))
                        .padding([2, 8])
                        .style(style::ghost)
                        .on_press(Message::Brand(BrandEdit::Preview(index))),
                ]
                .align_y(Alignment::Center),
            );
        }
        panel.into()
    }

    /// Cut suggestions: measure, choose, and apply the chosen ones as one undoable edit.
    fn suggestion_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SuggestCuts => {
                self.suggesting = true;
                let project = self.session.project().clone();
                let dir = self.session.dir().to_path_buf();
                let (videos, audio) = (self.videos.clone(), self.audio.clone());
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let progress = jobs::Progress::default();
                            cuts::suggest(&project, &dir, &videos, &audio, &progress)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                    },
                    Message::CutsSuggested,
                );
            }
            Message::CutsSuggested(found) => {
                self.suggesting = false;
                self.cut_suggestions =
                    Some(found.map(|found| found.into_iter().map(|s| (s, true)).collect()));
            }
            Message::ToggleCut(index) => {
                if let Some(Ok(found)) = &mut self.cut_suggestions
                    && let Some((_, chosen)) = found.get_mut(index)
                {
                    *chosen = !*chosen;
                }
            }
            Message::ApplyCuts => {
                let Some(Ok(found)) = &self.cut_suggestions else {
                    return Task::none();
                };
                let chosen: Vec<_> = found
                    .iter()
                    .filter(|(_, on)| *on)
                    .map(|(s, _)| s.clone())
                    .collect();
                if chosen.is_empty() || self.reviewing() {
                    return Task::none();
                }
                let commands = cueframe_core::Project::cut_commands(&chosen);
                match self
                    .session
                    .apply_batch(session::Actor::Person, None, commands)
                {
                    Ok(_) => {
                        self.cut_suggestions = None;
                        self.restart();
                    }
                    Err(error) => self.notice = Some(error.to_string()),
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// The suggested cuts: each with its reason, a seek button and a choice; the total they
    /// remove; one button that cuts the chosen ones as a single undoable edit.
    fn suggestions_view(&self) -> Element<'_, Message> {
        let mut panel = column![
            row![
                text("Suggested cuts").size(14).font(style::BOLD),
                Space::new().width(Length::Fill),
                button(
                    text(if self.suggesting {
                        "Measuring…"
                    } else {
                        "Find"
                    })
                    .size(12)
                )
                .style(style::ghost)
                .on_press_maybe((!self.suggesting).then_some(Message::SuggestCuts)),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        let found = match &self.cut_suggestions {
            None => return panel.into(),
            Some(Err(error)) => {
                return panel.push(text(error).size(12).color(style::DANGER)).into();
            }
            Some(Ok(found)) if found.is_empty() => {
                return panel
                    .push(style::label("No long pauses or loading screens."))
                    .into();
            }
            Some(Ok(found)) => found,
        };
        let removed: Micros = found
            .iter()
            .filter(|(_, on)| *on)
            .map(|(s, _)| s.end_us - s.start_us)
            .sum();
        for (index, (suggestion, on)) in found.iter().enumerate() {
            panel = panel.push(
                row![
                    button(text(if *on { "Cut" } else { "Keep" }).size(11))
                        .padding([2, 8])
                        .style(style::chip(*on))
                        .on_press(Message::ToggleCut(index)),
                    button(text(style::time(suggestion.start_us)).size(12))
                        .padding([2, 6])
                        .style(style::ghost)
                        .on_press(Message::Seek(suggestion.start_us)),
                    text(&suggestion.description).size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        panel
            .push(
                row![
                    container(style::label(format!(
                        "Removes {} · {} → {}",
                        style::time(removed),
                        style::time(self.session.project().duration_us()),
                        style::time(self.session.project().duration_us() - removed)
                    )))
                    .width(Length::Fill),
                    button(text("Cut chosen").size(12))
                        .style(style::primary)
                        .on_press_maybe((removed > 0).then_some(Message::ApplyCuts)),
                ]
                .align_y(Alignment::Center),
            )
            .into()
    }

    /// Forks the open cut and reframes the copy for `aspect`, leaving the original as it was.
    /// Picture sizes are read before switching, which forgets them.
    fn shape_cut(
        &mut self,
        dir: &std::path::Path,
        aspect: cueframe_core::reframe::Aspect,
    ) -> Task<Message> {
        self.session.finish_gesture();
        let reframe = compose::with_sources(
            Command::Reframe {
                aspect,
                sources: std::collections::BTreeMap::new(),
            },
            &self.videos,
        );
        let title: String = self.session.project().title.chars().take(80).collect();
        let cut = match store::create_cut(
            dir,
            self.session.project(),
            &format!("{title} · {}", aspect.name()),
        ) {
            Ok(cut) => cut,
            Err(error) => {
                self.notice = Some(error);
                return Task::none();
            }
        };
        let task = self.switch(dir.to_path_buf(), cut);
        self.cuts = store::cuts(dir);
        if self.command(reframe).is_some() {
            let flagged = self.session.project().framing_to_check().len();
            self.notice = Some(match flagged {
                0 => format!("Made a {} cut.", aspect.name().to_lowercase()),
                n => format!(
                    "Made a {} cut. {n} clip{} lost part of a camera focus; check {} under Shape.",
                    aspect.name().to_lowercase(),
                    if n == 1 { "" } else { "s" },
                    if n == 1 { "it" } else { "them" }
                ),
            });
        }
        task
    }

    /// Stopping word timing, and installing on-device speech recognition.
    fn speech_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::StopWords => self
                .stop_words
                .store(true, std::sync::atomic::Ordering::Relaxed),
            Message::InstallSpeech => {
                self.speech = SpeechModel::Installing;
                return Task::perform(speech::install(), Message::SpeechInstalled);
            }
            Message::SpeechInstalled(result) => {
                self.speech = match result {
                    Ok(()) if speech::installed() => SpeechModel::Installed,
                    Ok(()) => SpeechModel::Failed("Some model files are still missing.".into()),
                    Err(error) => SpeechModel::Failed(error),
                };
            }
            _ => {}
        }
        Task::none()
    }

    /// Forks the open cut as the version in the typed language: lines keep their original words
    /// and takes until each is translated and spoken again.
    fn dub_cut(&mut self, dir: &std::path::Path) -> Task<Message> {
        self.session.finish_gesture();
        let language = self.dub_language.trim().to_owned();
        let title: String = self.session.project().title.chars().take(80).collect();
        let mut check = self.session.project().clone();
        if let Err(error) = check.apply(Command::Dub {
            language: language.clone(),
        }) {
            self.notice = Some(error.to_string());
            return Task::none();
        }
        let name = format!("{title} · {}", language.to_uppercase());
        let cut = match store::create_cut(dir, self.session.project(), &name) {
            Ok(cut) => cut,
            Err(error) => {
                self.notice = Some(error);
                return Task::none();
            }
        };
        let task = self.switch(dir.to_path_buf(), cut);
        self.cuts = store::cuts(dir);
        if self.command(Command::Dub { language }).is_some() {
            self.dub_language.clear();
            self.notice = Some(
                "Made a dub. Translate each line on the Narration page, then generate it; \
                 untranslated lines keep their original take."
                    .to_owned(),
            );
        }
        task
    }

    /// Alternate cuts: fork the open one under a new name, switch between them, remove one.
    fn cut_message(&mut self, message: Message) -> Task<Message> {
        let dir = self.session.dir().to_path_buf();
        match message {
            Message::CutName(name) => self.cut_name = name,
            Message::NewCut => {
                self.session.finish_gesture();
                match store::create_cut(&dir, self.session.project(), &self.cut_name) {
                    Ok(cut) => {
                        self.cut_name.clear();
                        let task = self.switch(dir.clone(), cut);
                        self.page = Page::Projects;
                        self.cuts = store::cuts(&dir);
                        return task;
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::ShapeCut(aspect) => return self.shape_cut(&dir, aspect),
            Message::DubLanguage(language) => self.dub_language = language,
            Message::DubCut => return self.dub_cut(&dir),
            Message::OpenCut(id) => match store::open_cut(&dir, id) {
                Ok(cut) => {
                    let task = self.switch(dir.clone(), cut);
                    self.page = Page::Projects;
                    self.cuts = store::cuts(&dir);
                    self.checkpoints = store::checkpoints(&dir);
                    return task;
                }
                Err(error) => self.notice = Some(error),
            },
            Message::RemoveCut(id) => {
                match store::remove_cut(&dir, id, self.session.project().id) {
                    Ok(removed) => {
                        self.notice = Some(if removed.is_empty() {
                            "Removed the cut. Its media is still used elsewhere.".into()
                        } else {
                            format!(
                                "Removed the cut and {} media file{} only it used.",
                                removed.len(),
                                if removed.len() == 1 { "" } else { "s" }
                            )
                        });
                    }
                    Err(error) => self.notice = Some(error),
                }
                self.cuts = store::cuts(&dir);
            }
            _ => {}
        }
        Task::none()
    }

    /// Accepting a whole draft, deciding one proposal, or reconciling a stale draft.
    fn draft_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AcceptDraft(id) => {
                let stale = self
                    .session
                    .draft(id)
                    .is_some_and(|d| d.base != self.session.revision());
                if stale {
                    self.notice = Some(
                        "You changed the project after the agent made this draft. Reconcile it to replay the agent's changes on your current work, then review again."
                            .into(),
                    );
                } else {
                    match store::accept_draft(&mut self.session, session::Actor::Person, id) {
                        Ok(_) => {
                            self.end_review();
                            self.after_history();
                            return self.load_audio();
                        }
                        Err(error) => self.notice = Some(error),
                    }
                }
            }
            Message::Decide(draft, proposal, decision) => {
                let decision = match decision {
                    Verdict::Accept => session::Decision::Accept,
                    Verdict::Reject => session::Decision::Reject,
                    Verdict::Revise => session::Decision::Revise(
                        Some(self.revise_note.trim())
                            .filter(|n| !n.is_empty())
                            .unwrap_or("Please revise this.")
                            .to_owned(),
                    ),
                };
                let accepted = decision == session::Decision::Accept;
                match self
                    .session
                    .decide(session::Actor::Person, draft, proposal, decision)
                {
                    Ok(()) => {
                        self.revise_note.clear();
                        if accepted {
                            self.after_history();
                            return self.load_audio();
                        }
                    }
                    Err(error) => self.notice = Some(error.to_string()),
                }
            }
            Message::Reconcile(draft) => {
                if let Err(error) = self.session.reconcile(session::Actor::Person, draft) {
                    self.notice = Some(error.to_string());
                }
            }
            Message::ReviseNote(note) => self.revise_note = note,
            _ => {}
        }
        Task::none()
    }

    /// While reviewing, editing is paused so what is shown is what would change.
    fn reviewing(&mut self) -> bool {
        if self.review.is_some() {
            self.notice = Some("Reviewing a draft is read-only. Choose Done to edit.".into());
        }
        self.review.is_some()
    }

    /// The project the editor shows and plays: live work, or the version under review.
    fn shown(&self) -> &Project {
        self.review
            .as_ref()
            .and_then(|r| {
                let draft = self.session.draft(r.draft)?;
                Some(if r.after { &draft.project } else { &draft.from })
            })
            .unwrap_or_else(|| self.session.project())
    }

    fn shown_key(&self) -> ShownKey {
        let review = self.review.as_ref().and_then(|r| {
            let draft = self.session.draft(r.draft)?;
            Some((r.draft, draft.revision, r.after))
        });
        (self.session.revision(), review)
    }

    fn review_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Review(Some(draft)) if self.session.draft(draft).is_some() => {
                self.end_review();
                self.review = Some(Review {
                    draft,
                    after: true,
                    selected: self.selected.take(),
                    group: std::mem::take(&mut self.group),
                    scene: self.scene.take(),
                    playhead: self.playhead,
                });
                self.story_pick = None;
                self.page = Page::Editor;
                let at = self.matching(false, true, self.playhead);
                self.seek(at);
            }
            Message::Review(_) => self.end_review(),
            Message::ReviewVersion(after) => self.show_version(after),
            Message::ReviewPlay(after, start, end) => {
                self.show_version(after);
                self.stop();
                self.preview_until = Some(end + 1_000_000);
                self.seek(start.saturating_sub(1_000_000));
                self.play();
            }
            _ => {}
        }
        self.refresh_frame()
    }

    /// The same content's time in the other version.
    fn matching(&self, from_after: bool, to_after: bool, at: Micros) -> Micros {
        let Some(draft) = self
            .review
            .as_ref()
            .and_then(|r| self.session.draft(r.draft))
        else {
            return at;
        };
        let version = |after| if after { &draft.project } else { &draft.from };
        if from_after == to_after {
            return at;
        }
        cueframe_core::changes::matching_time(version(from_after), version(to_after), at)
    }

    fn show_version(&mut self, after: bool) {
        let Some(review) = &self.review else { return };
        let at = self.matching(review.after, after, self.playhead);
        if let Some(review) = &mut self.review {
            review.after = after;
        }
        self.selected = None;
        self.seek(at);
    }

    /// Leave review, putting back the selection, scene and playhead from before it.
    fn end_review(&mut self) {
        if let Some(review) = self.review.take() {
            self.selected = review.selected;
            self.group = review.group;
            self.scene = review.scene;
            self.preview_until = None;
            self.seek(review.playhead.min(self.session.project().duration_us()));
        }
    }

    /// The review panel: both versions, and every change by scene with a button to hear it.
    fn review_panel(&self) -> Option<iced::widget::Column<'_, Message>> {
        let review = self.review.as_ref()?;
        let draft = self.session.draft(review.draft)?;
        let changes = draft.changes();
        let current = draft.base == self.session.revision();
        let version = |label: &'static str, after: bool| {
            button(text(label).size(12))
                .style(style::chip(review.after == after))
                .on_press(Message::ReviewVersion(after))
        };
        let mut panel = column![
            text("Review agent draft").size(16).font(style::BOLD),
            style::label(changes.headline()),
            row![version("Before", false), version("After", true)].spacing(4),
        ]
        .spacing(12);
        for scene in changes.scenes {
            let mut group = column![text(scene.name).size(13).font(style::BOLD)].spacing(6);
            for change in scene.changes {
                let after = change.kind != cueframe_core::changes::Kind::Removed;
                group = group.push(
                    row![
                        button(text("▶").size(11))
                            .padding([2, 6])
                            .style(style::ghost)
                            .on_press(Message::ReviewPlay(after, change.start_us, change.end_us)),
                        column![
                            text(change.description).size(12),
                            style::label(style::time(change.start_us)),
                        ]
                        .spacing(1),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            panel = panel.push(group);
        }
        panel = panel.push(self.proposals_view(review.draft, draft, current));
        let accept = button(text("Accept all").size(12))
            .style(style::primary)
            .on_press_maybe(current.then_some(Message::AcceptDraft(review.draft)));
        Some(
            panel
                .push(
                    row![
                        accept,
                        button(text("Discard").size(12))
                            .style(style::ghost)
                            .on_press(Message::DiscardDraft(review.draft)),
                        button(text("Done").size(12))
                            .style(style::ghost)
                            .on_press(Message::Review(None)),
                    ]
                    .spacing(6),
                )
                .push(style::label(
                    "Reviewing never changes live work. Done returns to it as you left it.",
                )),
        )
    }

    /// Each proposal the agent made, to accept, reject or send back on its own.
    fn proposals_view<'a>(
        &'a self,
        id: Uuid,
        draft: &'a session::Draft,
        current: bool,
    ) -> Element<'a, Message> {
        let mut list = column![text("Proposals").size(13).font(style::BOLD)].spacing(8);
        if !current {
            list = list.push(
                row![
                    style::label("Live work changed since this draft."),
                    button(text("Reconcile").size(12))
                        .style(style::ghost)
                        .on_press(Message::Reconcile(id)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        for (index, proposal) in draft.proposals.iter().enumerate() {
            let open = matches!(
                proposal.status,
                session::Status::Pending | session::Status::Revise(_)
            );
            let small = |label: &'static str| button(text(label).size(11)).padding([2, 8]);
            let mut card = column![
                text(format!(
                    "{}. {} · {}",
                    index + 1,
                    proposal.changes.headline(),
                    proposal.status.name()
                ))
                .size(12),
            ]
            .spacing(4);
            for change in proposal
                .changes
                .scenes
                .iter()
                .flat_map(|s| &s.changes)
                .take(4)
            {
                card = card.push(style::label(change.description.clone()));
            }
            if let session::Status::Revise(note) = &proposal.status {
                card = card.push(style::label(format!("Revise: {note}")));
            }
            if !proposal.depends_on.is_empty() {
                card = card.push(style::label(
                    "Builds on earlier proposals; accepting takes them too.",
                ));
            }
            if open {
                card = card.push(
                    row![
                        small("Accept").style(style::primary).on_press_maybe(
                            current.then_some(Message::Decide(id, proposal.id, Verdict::Accept))
                        ),
                        small("Reject")
                            .style(style::ghost)
                            .on_press(Message::Decide(id, proposal.id, Verdict::Reject)),
                        small("Ask to revise")
                            .style(style::ghost)
                            .on_press(Message::Decide(id, proposal.id, Verdict::Revise)),
                    ]
                    .spacing(4),
                );
            }
            list = list.push(container(card).padding(8).style(style::card));
        }
        if !draft.proposals.is_empty() {
            list = list.push(
                text_input("Note for “Ask to revise”", &self.revise_note)
                    .on_input(Message::ReviseNote)
                    .padding(6),
            );
        }
        list.into()
    }

    /// Name or colour the selected clip through the shared command.
    fn label_clip(&mut self, message: Message) {
        let Some(at) = self.selected else { return };
        let Some((_, clip)) = self.clip(at) else {
            return;
        };
        let (label, color) = (clip.label.clone(), clip.color);
        let command = |label, color| Command::ClipLabel {
            track: at.track,
            clip: at.clip,
            label,
            color,
        };
        match message {
            Message::ClipLabelTyped(typed) => self.label_draft = Some((at, typed)),
            Message::ClipLabelSave => {
                if let Some((_, typed)) = self.label_draft.take().filter(|d| d.0 == at) {
                    self.command(command(Some(typed), color));
                }
            }
            Message::ClipColor(color) => {
                self.menu = None;
                self.command(command(label, color));
            }
            _ => {}
        }
    }

    fn selection(&mut self, message: Message) {
        match message {
            Message::TrackEditor(editor) => {
                if let Some(id) = editor
                    && self.selected.is_some_and(|target| target.track != id)
                {
                    self.selected = None;
                    self.scene = None;
                }
                if editor.is_none() && self.track_editor.is_some() {
                    self.clip_visible = Some(false);
                }
                self.drawing = None;

                self.story_pick = None;
                self.adding_track = false;
                self.track_editor = editor;
            }
            Message::Automate(parameter) => {
                if let Some(at) = self.selected
                    && self
                        .clip(at)
                        .is_some_and(|(track, _)| track.parameters().contains(&parameter))
                {
                    self.last_parameter.insert(at.clip, parameter);
                    self.selection(Message::DrawGain(Some(at.clip)));
                }
            }
            Message::DrawGain(clip) => {
                self.parameter = clip
                    .and_then(|clip| self.last_parameter.get(&clip).copied())
                    .unwrap_or_default();
                self.picked = None;
                self.point_typed = None;
                self.drawing = clip;
                self.track_editor = None;
                self.story_pick = None;
            }
            Message::ShowClip(show) => {
                self.clip_visible = Some(show);
                self.track_editor = None;
                self.drawing = None;
                self.story_pick = None;
            }
            Message::ClipDetails => self.clip_details = !self.clip_details,
            Message::ToggleTiming => self.timing_open = !self.timing_open,
            Message::ListenClip => {
                if let Some((_, clip)) = self.selected.and_then(|at| self.clip(at)) {
                    let (start, end) = (clip.start_us, clip.end_us());
                    self.stop();
                    self.seek(start);
                    self.preview_until = Some(end);
                    self.play();
                }
            }
            Message::SceneName(name) => {
                if let Some((_, typed)) = &mut self.scene {
                    *typed = name;
                }
            }
            Message::Deselect => {
                self.group.clear();
                self.selected = None;
                self.scene = None;
                self.story_pick = None;
                self.track_editor = None;
                self.adding_track = false;
            }
            _ => {}
        }
    }

    fn story_action(&mut self, action: story::Action) -> Task<Message> {
        match action {
            story::Action::Jump(clip, at) => {
                self.track_editor = None;
                self.adding_track = false;
                self.selected = Some(clip);
                self.scene = None;
                self.story_pick = None;
                self.seek(at);
            }
            story::Action::Pick(clip, word, at) => {
                self.track_editor = None;
                self.adding_track = false;
                self.clip_visible = Some(true);
                self.drawing = None;
                self.selected = Some(clip);
                self.scene = None;
                self.story_pick = Some((clip, word));
                self.phrase_end = None;
                self.pause_ms.clear();
                self.seek(at);
            }
            story::Action::Scene(id, at) => {
                self.track_editor = None;
                self.adding_track = false;
                let name = self
                    .session
                    .project()
                    .scene(id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                self.selected = None;
                self.story_pick = None;
                self.scene = Some((id, name));
                self.seek(at);
            }
            story::Action::Retake(at, word) => return self.open_sentence(at, word, None),
            story::Action::Phrase(at, first, last) => {
                return self.open_sentence(at, first, Some(last));
            }
            story::Action::Last(last) => self.phrase_end = Some(last),
            story::Action::Pause(value) => self.pause_ms = value,
            story::Action::ApplyPause(at, word, ms) => {
                if self
                    .edit(|project| project.change_pause(at, word, u64::from(ms) * 1000))
                    .is_some()
                {
                    self.story_pick = None;
                }
            }
            story::Action::Align(asset) => return self.handle(Message::TimeWords(asset)),
            story::Action::Preview(start, end) => {
                self.preview_until = Some(end + 1_000_000);
                self.seek(start.saturating_sub(1_000_000));
                if self.playing.is_none() {
                    self.play();
                }
            }
            story::Action::Edit(command) => {
                // One shared command: text, sound and picture change and undo together.
                if self.command(command).is_some() {
                    self.story_pick = None;
                    self.selected = None;
                }
            }
            story::Action::Close => self.story_open = false,
        }
        Task::none()
    }

    fn seek(&mut self, at: Micros) {
        if self.playhead != at && self.playing.is_none() {
            self.decoding = None;
        }
        self.playhead = at;
        self.restart();
    }

    /// The first free spot on a track at or after `at` for something `len` long.
    fn free_start(&self, track: Uuid, at: Micros, len: Micros) -> Micros {
        let Ok(track) = self.session.project().track(track) else {
            return at;
        };
        let clashes = track
            .clips
            .iter()
            .any(|c| c.start_us < at + len && at < c.end_us());
        if clashes { track.end_us() } else { at }
    }

    fn add_to_timeline(&mut self, asset: Uuid, kind: TrackKind) {
        self.stop_asset();
        let Some(found) = self.session.project().asset(asset).cloned() else {
            return;
        };
        let Some(track) = self
            .session
            .project()
            .tracks
            .iter()
            .find(|t| t.kind == kind)
            .map(|t| t.id)
        else {
            self.notice = Some("This project has no track for that.".into());
            return;
        };
        let len = found.duration_us.unwrap_or(IMAGE_US);
        let start = self.free_start(track, self.playhead, len);
        if found.kind == AssetKind::Video {
            if let Some(placed) = self.edit(|p| p.place_footage(asset, start)) {
                self.selected = placed.first().map(|at| ClipRef {
                    track: at.track,
                    clip: at.clip,
                });
                self.page = Page::Editor;
            }
            return;
        }
        let media = found.kind.media();
        if let Some(clip) =
            self.edit(|p| p.insert_clip(track, media, Clip::new(asset, start, 0, len)))
        {
            self.selected = Some(ClipRef { track, clip });
            self.page = Page::Editor;
        }
    }

    fn refresh_voice_link(&mut self) -> Task<Message> {
        let Some(target) = self.narration.target else {
            return Task::none();
        };
        let Some((_, clip)) = self.clip(target) else {
            return Task::none();
        };
        let id = clip.voice_id.clone();
        self.narration
            .relink(id, &self.voices.profiles)
            .map(Message::Narration)
    }

    fn take_message(&mut self, message: take::Message) {
        match message {
            take::Message::Start => {
                let selected = self.selected.map(|s| s.track);
                let Some(track) = take::target(self.session.project(), selected) else {
                    self.notice = Some("Add a My Voice track to record a take.".into());
                    return;
                };
                self.stop();
                match take::Take::start(track, self.playhead) {
                    Ok(started) => self.take = Some(started),
                    Err(error) => self.notice = Some(error),
                }
            }
            take::Message::Tick => {
                if let Some(take::Take::Recording { recorder, .. }) = &self.take
                    && recorder.stopped()
                {
                    self.take_message(take::Message::Stop);
                }
            }
            take::Message::Stop => {
                if let Some(recording) = self.take.take() {
                    match recording.stop() {
                        Ok(review) => self.take = Some(review),
                        Err(error) => self.notice = Some(error),
                    }
                }
            }
            take::Message::Cleanup(on) => {
                if let Some(take::Take::Review { cleanup, .. }) = &mut self.take {
                    *cleanup = on;
                }
            }
            take::Message::Play => {
                match self
                    .take
                    .as_ref()
                    .and_then(take::Take::chosen)
                    .map(record::Recording::wav_bytes)
                {
                    Some(Ok(bytes)) => self.preview(bytes),
                    Some(Err(error)) => self.notice = Some(error),
                    None => {}
                }
            }
            take::Message::Place => self.place_recording(),
            take::Message::Discard => {
                if let Some(speaker) = &mut self.speaker {
                    speaker.preview = None;
                }
                self.take = None;
            }
        }
    }

    /// Stores the reviewed take and puts it on its lane. A collision or a missing lane changes
    /// nothing and keeps the take for another try.
    fn place_recording(&mut self) {
        let Some(take::Take::Review {
            track, start_us, ..
        }) = &self.take
        else {
            return;
        };
        let (track, start_us) = (*track, *start_us);
        let Some(chosen) = self.take.as_ref().and_then(take::Take::chosen) else {
            return;
        };
        let bytes = match chosen.wav_bytes() {
            Ok(bytes) => bytes,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let name = self
            .session
            .project()
            .tracks
            .iter()
            .find(|t| t.id == track)
            .map_or_else(|| "Take".to_owned(), |t| format!("{} take", t.name));
        let (asset, pcm) = match store::add_wav(self.session.dir(), &name, &bytes) {
            Ok(stored) => stored,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let id = asset.id;
        let path = store::media_path(self.session.dir(), &asset);
        let mut clip = Clip::new(id, start_us, 0, asset.duration_us.unwrap_or_default());
        let placed = self.edit(|project| {
            clip.speaker_id = project.track(track)?.speaker_id;
            project.add_asset(asset)?;
            project.insert_clip(track, Media::Audio, clip)
        });
        if let Some(clip) = placed {
            self.audio.insert(id, Arc::new(pcm));
            self.take = None;
            self.selected = Some(ClipRef { track, clip });
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    fn narration_result(&mut self, id: Uuid, message: narration::Message) -> Task<Message> {
        if id == self.narration.request {
            return self.handle(Message::Narration(message));
        }
        if let narration::Message::Queued(Ok(job)) = message {
            return Task::perform(engine::cancel_generation(job), move |result| {
                Message::NarrationResult(id, narration::Message::CancelResult(result))
            });
        }
        Task::none()
    }

    fn narration_update(&mut self, message: narration::Message) -> Task<Message> {
        if matches!(message, narration::Message::CancelEdit) {
            self.stop();
            self.bank = candidates::Bank::default();
            self.selected = self
                .narration
                .target
                .filter(|target| self.clip(*target).is_some());
            self.narration = narration::Narration::new();
            self.narration.ready = matches!(self.engine, EngineState::Ready);
            self.page = Page::Editor;
            return self
                .narration
                .voices_changed(&self.voices.profiles)
                .map(Message::Narration);
        }
        if matches!(message, narration::Message::BrowseVoices) {
            self.navigate(Page::Voices);
            self.voices.picking = true;
            return Task::none();
        }
        if matches!(
            message,
            narration::Message::Stop | narration::Message::Generate
        ) && self.narration.playing
        {
            if let Some(speaker) = &mut self.speaker {
                speaker.preview = None;
            }
            self.narration.playing = false;
        }
        let generated = matches!(message, narration::Message::Audio(Ok(_)))
            && self.narration.sentence.is_none();
        let (task, event) = self.narration.update(message);
        match event {
            Some(narration::Event::SaveTurn) => {
                let narration = &mut self.narration;
                match self
                    .session
                    .edit(None, |project| narration.save_turn(project))
                {
                    Ok(()) => self.restart(),
                    Err(error) => self.notice = Some(error.to_string()),
                }
            }
            Some(narration::Event::OpenTurn(id)) => {
                return self
                    .narration
                    .open_turn(id, self.session.project(), &self.voices.profiles)
                    .map(Message::Narration);
            }
            Some(narration::Event::Reorder(turn, index)) => {
                self.command(Command::ReorderTurn { turn, index });
            }
            Some(narration::Event::SentenceTake {
                audio,
                script,
                voice,
                timing,
                preview,
            }) => {
                if let Err(error) = self.sentence_take(&audio, script, voice, timing, preview) {
                    self.notice = Some(error);
                }
            }
            Some(narration::Event::Preview(audio)) => {
                if self.bank.playing.is_some() {
                    self.stop();
                }
                if generated && let Err(error) = self.save_candidate(&audio) {
                    self.notice = Some(error);
                }
                if self.page == Page::Narration {
                    self.preview(audio.to_vec());
                    self.narration.playing = self
                        .speaker
                        .as_ref()
                        .is_some_and(|speaker| speaker.preview.is_some());
                }
            }
            Some(narration::Event::Place {
                audio,
                performance,
                voice,
            }) => self.place_take(&audio, performance, &voice),
            None => {}
        }
        let request = self.narration.request;
        task.map(move |result| Message::NarrationResult(request, result))
    }

    fn dialogue_update(&mut self, message: dialogue::Message) -> Task<Message> {
        if let dialogue::Message::Cancelled(Err(error)) = &message {
            self.notice = Some(format!(
                "Result ignored. The engine could not confirm cancellation: {error}"
            ));
        }
        let task = self.dialogue.update(
            message,
            self.session.project(),
            &self.voices.profiles,
            self.playhead,
        );
        while let Some((turn, start, bytes)) = self.dialogue.next(self.session.project()) {
            let result = self.store_turn(turn, start, &bytes);
            if let Some(result) = result.transpose() {
                self.dialogue.placed(turn, result);
            } else {
                break;
            }
        }
        task.map(|message| Message::Narration(narration::Message::Dialogue(message)))
    }

    fn store_turn(
        &mut self,
        turn: Uuid,
        start: Micros,
        bytes: &[u8],
    ) -> Result<Option<Micros>, String> {
        if self.reviewing() {
            return Err("Leave draft review and retry this line.".into());
        }
        let (asset, pcm) = store::add_wav(self.session.dir(), "Dialogue", bytes)?;
        let path = store::media_path(self.session.dir(), &asset);
        let id = asset.id;
        let timing = self.dialogue.timing(turn);
        if timing.is_none()
            && let Some((_, old)) = self.session.project().turn_clip(turn)
            && old.duration_us != pcm.duration_us()
        {
            let mut trial = self.session.project().clone();
            let warning = if trial
                .render_turn(turn, asset.clone(), start, cueframe_core::TurnTiming::Keep)
                .is_err()
            {
                "Keeping timing conflicts with another clip. "
            } else {
                ""
            };
            let note = format!(
                "{warning}Ripple moves later lines by {:+.2} s.",
                (pcm.duration_us() as f64 - old.duration_us as f64) / 1_000_000.
            );
            self.dialogue.choose(turn, note);
            let _ = std::fs::remove_file(path);
            return Ok(None);
        }
        let prior = (timing == Some(cueframe_core::TurnTiming::Ripple))
            .then(|| self.session.project().clone());
        match self.session.edit(None, |project| {
            project.render_turn(
                turn,
                asset,
                start,
                timing.unwrap_or(cueframe_core::TurnTiming::Keep),
            )
        }) {
            Ok(end) => {
                if let Some(before) = prior {
                    self.dialogue.follow_ripple(&before, self.session.project());
                }
                self.audio.insert(id, Arc::new(pcm));
                self.restart();
                Ok(Some(end))
            }
            Err(error) => {
                let _ = std::fs::remove_file(path);
                if timing.is_some() {
                    self.dialogue.choose(
                        turn,
                        format!("{error} Change timing or cancel to keep the old take."),
                    );
                    return Ok(None);
                }
                Err(error.to_string())
            }
        }
    }

    fn place_take(
        &mut self,
        audio: &[u8],
        performance: cueframe_core::Performance,
        voice: &engine::Profile,
    ) {
        if self.bank.active() && self.narration.target.is_some() {
            if let Err(error) = self.candidate_action(candidates::Action::Commit(
                self.narration.request,
                cueframe_core::TurnTiming::Keep,
            )) {
                self.notice = Some(error);
            }
            return;
        }
        let name = if voice.name.is_empty() {
            "Narration".to_owned()
        } else {
            format!("Narration · {voice}")
        };
        let target = self.narration.target.map(|at| (at.track, at.clip));
        let role = self.narration.speaker(self.session.project(), voice);
        let (asset, pcm) = match store::add_wav(self.session.dir(), &name, audio) {
            Ok(stored) => stored,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let id = asset.id;
        let path = store::media_path(self.session.dir(), &asset);
        let mut take = Clip::new(id, self.playhead, 0, asset.duration_us.unwrap_or_default());
        take.performance = Some(performance);
        take.voice_id = Some(voice.id.clone());
        let placed = self.edit(|project| {
            project.add_asset(asset)?;
            if target.is_none() {
                take.speaker_id = Some(role.id);
                if !project.cast.iter().any(|speaker| speaker.id == role.id) {
                    project.set_speaker(role)?;
                }
            }
            if let Some((track, clip)) = target {
                project.apply(Command::ReplaceClip {
                    track,
                    clip,
                    replacement: Box::new(take),
                })?;
                Ok((track, clip))
            } else {
                project.place_narration(take, None)
            }
        });
        if let Some((track, clip)) = placed {
            self.audio.insert(id, Arc::new(pcm));
            self.restart();
            let at = ClipRef { track, clip };
            self.selected = Some(at);
            self.narration.placed(at);
            self.page = Page::Editor;
        } else {
            let _ = std::fs::remove_file(path);
        }
    }

    fn speaker(&mut self) -> Option<&mut Speaker> {
        if self.speaker.is_none() {
            match rodio::DeviceSinkBuilder::open_default_sink() {
                Ok(mut sink) => {
                    sink.log_on_drop(false);
                    self.speaker = Some(Speaker {
                        sink,
                        timeline: None,
                        preview: None,
                    });
                }
                Err(error) => {
                    self.notice = Some(format!("No sound output: {error}"));
                    return None;
                }
            }
        }
        self.speaker.as_mut()
    }

    fn play(&mut self) {
        if self.playhead >= self.shown().duration_us() {
            self.playhead = 0;
        }
        let looped = self.playing_loop();
        if let Some((start, end)) = looped
            && !(start..end).contains(&self.playhead)
        {
            self.playhead = start;
        }
        let mut mix = mixer::Mix::monitor(
            &self.heard(),
            &self.audio,
            self.playhead,
            self.solo,
            self.rack.dry.filter(|id| Some(*id) == self.track_editor),
        );
        if let Some(range) = looped {
            mix.repeat(range);
        }
        let from = self.playhead;
        let Some(speaker) = self.speaker() else {
            return;
        };
        speaker.preview = None;
        let player = rodio::Player::connect_new(speaker.sink.mixer());
        let clock = mixer::Clock::default();
        let levels = mix.meters();
        let live = Some(mix.live());
        player.append(mixer::Playback::new(mix, clock.clone()));
        speaker.timeline = Some(player);
        self.playing = Some(Playing {
            levels,
            live,
            clock,
            from,
            looped,
        });
    }

    fn stop(&mut self) {
        if let Some(speaker) = &mut self.speaker {
            speaker.timeline = None;
        }
        self.playing = None;
        self.bank.playing = None;
        self.preview_until = None;
    }

    /// Picks up an edit or a seek while playing.
    fn restart(&mut self) {
        if self.playing.is_some() {
            self.play();
        }
    }

    fn preview(&mut self, bytes: Vec<u8>) {
        self.preview_sequence([bytes]);
    }

    fn preview_sequence(&mut self, lines: impl IntoIterator<Item = Vec<u8>>) {
        self.stop();
        let mut sources = Vec::new();
        for bytes in lines {
            let source = match rodio::Decoder::new(std::io::Cursor::new(bytes)) {
                Ok(source) => source,
                Err(error) => {
                    self.notice = Some(format!("Could not play that: {error}"));
                    return;
                }
            };
            sources.push(source);
        }
        if self.page == Page::Voices {
            self.voices.duration = sources
                .iter()
                .filter_map(rodio::Source::total_duration)
                .sum();
            self.voices.position = Duration::ZERO;
            self.voices.playing = true;
        }
        if let Some(speaker) = self.speaker() {
            let player = rodio::Player::connect_new(speaker.sink.mixer());
            for source in sources {
                player.append(source);
            }
            speaker.preview = Some(player);
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let page = match self.page {
            Page::Projects => self.projects(),
            Page::Settings(section) => self.settings(section),
            Page::Voices => container(
                container(
                    self.voices
                        .view(
                            matches!(self.engine, EngineState::Ready),
                            self.session.project(),
                        )
                        .map(Message::Voices),
                )
                .max_width(860),
            )
            .center_x(Length::Fill)
            .into(),
            _ => self.editor(),
        };
        // Always a stack, so opening the palette or a menu keeps scroll positions.
        let page = [self.palette_view()]
            .into_iter()
            .flatten()
            .fold(iced::widget::stack![page], iced::widget::Stack::push);
        let mut body = column![self.top_bar()];
        if let Some(scope) = self.delivery {
            body = body.push(self.delivery_view(scope));
        }
        body = body.extend(self.capture_view());
        body = body.push(container(page).height(Length::Fill));
        if let Some(notice) = &self.notice {
            body = body.push(
                container(
                    row![
                        text(notice).size(13).width(Length::Fill),
                        button(text("Dismiss").size(12))
                            .style(style::ghost)
                            .on_press(Message::Dismiss),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([8, 16])
                .style(style::panel),
            );
        }
        let body = container(body).style(|_| container::Style {
            background: Some(Background::Color(style::BACKGROUND)),
            ..container::Style::default()
        });
        self.clip_menu()
            .into_iter()
            .fold(iced::widget::stack![body], iced::widget::Stack::push)
            .into()
    }

    fn top_bar(&self) -> Element<'_, Message> {
        let editor = matches!(self.page, Page::Editor | Page::Narration | Page::Media);
        let bar = row![
            iced::widget::tooltip(
                container(
                    button(
                        text(style::fit(
                            &self.session.project().title,
                            (self.window_width - 655.).max(90.),
                            style::TITLE
                        ))
                        .size(style::TITLE)
                        .wrapping(iced::widget::text::Wrapping::None)
                    )
                    .style(style::nav(self.page == Page::Projects))
                    .on_press(Message::Page(Page::Projects))
                )
                .clip(true)
                .width(Length::Fill),
                text(&self.session.project().title).size(style::SMALL),
                iced::widget::tooltip::Position::Bottom
            )
            .style(style::card),
            button(text("Editor").size(13).font(style::BOLD))
                .style(style::nav(editor))
                .on_press(Message::Page(Page::Editor)),
            button(text("Voices").size(13).font(style::BOLD))
                .style(style::nav(self.page == Page::Voices))
                .on_press(Message::Page(Page::Voices)),
        ]
        .align_y(Alignment::Center)
        .spacing(8);
        let mut actions = row![].align_y(Alignment::Center).spacing(4);
        if editor {
            actions = actions.push(self.drawer_tabs()).push(
                button(
                    text(if self.exporting {
                        "Exporting…"
                    } else {
                        "Export"
                    })
                    .size(13),
                )
                .padding([7, 14])
                .style(style::primary)
                .on_press_maybe((!self.exporting).then_some(Message::Export)),
            );
        }
        if editor && self.window_width >= 900.0 {
            if self.session.can_undo() {
                actions = actions.push(
                    button("Undo")
                        .style(style::nav(false))
                        .on_press(Message::Undo),
                );
            }
            if self.session.can_redo() {
                actions = actions.push(
                    button("Redo")
                        .style(style::nav(false))
                        .on_press(Message::Redo),
                );
            }
        }
        actions = actions.push(
            button(text("Settings").size(13))
                .style(style::nav(matches!(self.page, Page::Settings(_))))
                .on_press(Message::Page(Page::Settings(Section::Project))),
        );
        let bar = bar.push(container(actions).align_right(Length::Fill));
        let mut header = column![bar];
        if editor && !self.session.drafts().is_empty() {
            header = header.push(self.draft_bar());
        }
        if let Err(error) = self.session.saved() {
            header = header.push(text(error).size(12).color(style::DANGER));
        }
        container(header)
            .padding([8, 16])
            .width(Length::Fill)
            .style(style::panel)
            .into()
    }

    /// Drafts agents proposed, waiting for the person to accept or discard them.
    fn draft_bar(&self) -> Element<'_, Message> {
        self.session
            .drafts()
            .into_iter()
            .fold(row![].spacing(6), |bar, (id, draft)| {
                let current = draft.base == self.session.revision();
                let changes = draft.changes();
                let label = text(format!(
                    "{} · {}",
                    if current {
                        "Agent draft"
                    } else {
                        "Agent draft (outdated)"
                    },
                    changes.headline()
                ))
                .size(12);
                let details = changes.scenes.iter().fold(
                    column![].spacing(6).max_width(420),
                    |list, scene| {
                        scene.changes.iter().fold(
                            list.push(text(scene.name.clone()).size(12).font(style::BOLD)),
                            |list, change| {
                                list.push(
                                    text(format!(
                                        "{}  {}",
                                        style::time(change.start_us),
                                        change.description
                                    ))
                                    .size(12),
                                )
                            },
                        )
                    },
                );
                let label = iced::widget::tooltip(
                    label,
                    container(details).padding(10).style(style::card),
                    iced::widget::tooltip::Position::Bottom,
                );
                bar.push(
                    container(
                        row![
                            label,
                            button(text("Review").size(12))
                                .padding([2, 8])
                                .style(style::ghost)
                                .on_press(Message::Review(Some(id))),
                            button(text("Accept").size(12))
                                .padding([2, 8])
                                .style(style::primary)
                                .on_press_maybe(current.then_some(Message::AcceptDraft(id))),
                            button(text("Discard").size(12))
                                .padding([2, 8])
                                .style(style::ghost)
                                .on_press(Message::DiscardDraft(id)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([2, 8])
                    .style(style::card),
                )
            })
            .into()
    }

    /// Media and Narration open beside the canvas; choosing an open one closes it.
    fn drawer_tabs(&self) -> Element<'_, Message> {
        [("Media", Page::Media), ("Narration", Page::Narration)]
            .into_iter()
            .fold(row![].spacing(4), |tabs, (label, page)| {
                let open = self.page == page;
                tabs.push(
                    button(text(label).size(13))
                        .padding([5, 10])
                        .style(style::nav(open))
                        .on_press(Message::Page(if open { Page::Editor } else { page })),
                )
            })
            .into()
    }

    /// Drawers share the upper workspace with the preview.
    fn drawer(&self) -> Option<(f32, Element<'_, Message>)> {
        let narration_width = self
            .widths
            .width(layout::Side::Narration, self.window_width);
        let (width, content) = match self.page {
            Page::Media => (
                self.widths.width(layout::Side::Media, self.window_width),
                self.media(),
            ),
            Page::Narration => (
                narration_width,
                self.narration
                    .view(
                        &self.voices.profiles,
                        self.session.project(),
                        &self.dialogue,
                        narration_width < layout::NARRATION,
                        self.playhead,
                    )
                    .map(Message::Narration),
            ),
            Page::Settings(_) | Page::Voices | Page::Editor | Page::Projects => return None,
        };
        let content: Element<'_, Message> = if self.page == Page::Narration
            && self.bank.available()
            && self.narration.sentence.is_none()
        {
            column![content, container(self.bank.view()).padding(8)].into()
        } else {
            content
        };
        let panel = container(content)
            .width(width)
            .height(Length::Fill)
            .style(style::panel);
        Some((width, panel.into()))
    }

    /// Agent access and the voice engine's state, shown with the project's settings.
    fn status_view(&self) -> Element<'_, Message> {
        column![
            text("Agent access for this project")
                .size(14)
                .font(style::BOLD),
            session::Access::ALL
                .into_iter()
                .fold(row![].spacing(4), |row, access| {
                    row.push(
                        button(text(access.to_string()).size(11))
                            .padding([3, 8])
                            .style(style::chip(self.session.access() == access))
                            .on_press(Message::AgentAccess(access)),
                    )
                }),
        ]
        .extend(self.agents.waiting().map(|request| {
            row![
                text(format!("Waiting for the agent: “{}”", request.text))
                    .size(11)
                    .color(style::MUTED)
                    .width(Length::Fill),
                button(text("Cancel").size(11))
                    .padding([2, 8])
                    .style(style::ghost)
                    .on_press(Message::CancelRequest),
            ]
            .align_y(Alignment::Center)
            .into()
        }))
        .spacing(6)
        .into()
    }

    fn lane_switches<'a>(&'a self, track: &cueframe_core::Track) -> Element<'a, Message> {
        let switch = |label: &'static str, tip: &'static str, active, accent, action| {
            iced::widget::tooltip(
                button(text(label).size(11).font(style::BOLD).center())
                    .padding(0)
                    .width(26)
                    .height(20)
                    .style(style::switch(active, accent))
                    .on_press(action),
                text(tip).size(12),
                iced::widget::tooltip::Position::Top,
            )
            .padding(5)
            .style(style::card)
        };
        Element::from(
            row![
                Space::new().width(3),
                switch(
                    "M",
                    "Mute track",
                    track.muted,
                    style::DANGER,
                    Message::Mute(track.id)
                ),
                switch(
                    "S",
                    "Solo track",
                    self.solo == Some(track.id),
                    style::WARNING,
                    Message::Solo(track.id)
                ),
                Space::new().width(Length::Fill),
                self.meter(Some(track.id))
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
    }
    fn track_title<'a>(
        &'a self,
        track: &'a cueframe_core::Track,
        color: iced::Color,
    ) -> Element<'a, Message> {
        let icon = match track.kind {
            TrackKind::Video => Icon::Video,
            TrackKind::Music => Icon::Music,
            TrackKind::Narration => Icon::Voice,
            TrackKind::Recording => Icon::Mic,
        };
        let name: Element<'a, Message> =
            if let Some((_, name)) = self.rename.as_ref().filter(|(id, _)| *id == track.id) {
                text_input("Track name", name)
                    .id("track-name")
                    .size(13)
                    .padding([2, 4])
                    .on_input(Message::TrackName)
                    .on_submit(Message::CommitName)
                    .into()
            } else {
                text(&track.name)
                    .width(Length::Fill)
                    .size(13)
                    .font(style::BOLD)
                    .color(style::TEXT)
                    .wrapping(iced::widget::text::Wrapping::None)
                    .into()
            };
        container(
            row![icon.view(color), name, Icon::Grip.view(style::MUTED)]
                .spacing(9)
                .align_y(Alignment::Center),
        )
        .padding([0, 4])
        .center_y(22)
        .width(Length::Fill)
        .clip(true)
        .into()
    }

    fn lane_header<'a>(
        &'a self,
        track: &'a cueframe_core::Track,
        height: f32,
        expanded: bool,
    ) -> Element<'a, Message> {
        let color = timeline::speaker_color(self.session.project(), track.speaker_id)
            .unwrap_or_else(|| timeline::lane_color(track.kind));
        let selected = self
            .track_editor
            .or_else(|| self.selected.map(|at| at.track))
            == Some(track.id);
        let dragging = self.header_drag.is_some_and(|(id, _)| id == track.id);
        let title = self.track_title(track, color);
        let mut body = column![title].spacing(6);
        if track.kind.media() == Media::Audio {
            body = body.push(self.lane_switches(track));
        }
        if expanded {
            let level = self.selected.and_then(|at| self.clip(at)).map_or(
                track.baseline(self.parameter),
                |(_, clip)| {
                    let curve = clip.visible_curve(self.parameter, track.baseline(self.parameter));
                    cueframe_core::gain_at(
                        &curve,
                        clip.source_at(self.playhead.clamp(clip.start_us, clip.end_us())),
                    )
                },
            );
            body = body
                .push(Space::new().height(5))
                .push(
                    row![
                        Icon::Curve.view(timeline::CURVE),
                        text(self.parameter.to_string())
                            .size(12)
                            .color(timeline::CURVE)
                    ]
                    .spacing(9),
                )
                .push(
                    row![
                        text(timeline::display_value(self.parameter, level))
                            .size(14)
                            .font(style::BOLD)
                            .width(Length::Fill),
                        style::label(if self.pencil { "Pencil" } else { "Points" }),
                    ]
                    .align_y(Alignment::Center),
                );
        }
        let stripe = container(Space::new())
            .width(3)
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(color.into()),
                ..Default::default()
            });
        let header = container(
            row![stripe, container(body).padding([8, 10]).width(Length::Fill)].height(height - 1.0),
        )
        .height(height)
        .width(Length::Fill)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(
                if selected || dragging {
                    style::RAISED
                } else {
                    style::PANEL
                }
                .into(),
            ),
            ..Default::default()
        });
        let area = iced::widget::mouse_area(header)
            .interaction(if self.header_drag.is_some() {
                iced::mouse::Interaction::Grabbing
            } else {
                iced::mouse::Interaction::Grab
            })
            .on_press(Message::HeaderPress(track.id))
            .on_release(Message::HeaderRelease)
            .on_double_click(Message::RenameTrack(track.id))
            .on_right_press(Message::RenameTrack(track.id));
        if self.header_drag.is_some() {
            area.on_enter(Message::HeaderOver(Some(track.id))).into()
        } else {
            let divider = column![Space::new().height(Length::Fill), lanes::divider(track.id)];
            iced::widget::stack![area, divider].into()
        }
    }

    fn transport(&self) -> Element<'_, Message> {
        let playing = self.playing.is_some();
        let mut bar = row![
            button(
                row![
                    Icon::Story.view(if self.story_open {
                        style::ACCENT
                    } else {
                        style::TEXT
                    }),
                    text("Story").size(12)
                ]
                .spacing(7)
                .align_y(Alignment::Center)
            )
            .padding([7, 10])
            .style(style::nav(self.story_open))
            .on_press(Message::ToggleStory),
            button(
                row![Icon::Record.view(style::DANGER), text("Record").size(12)]
                    .spacing(6)
                    .align_y(Alignment::Center)
            )
            .padding([7, 9])
            .style(style::ghost)
            .on_press_maybe(
                self.take
                    .is_none()
                    .then_some(Message::Take(take::Message::Start))
            ),
            Space::new().width(Length::Fill),
            Icon::Start.tool("Go to start", Message::ToStart),
            if playing {
                Icon::Pause.tool("Pause", Message::PlayPause)
            } else {
                Icon::Play.tool("Play", Message::PlayPause)
            },
            Icon::Loop.toggle("Loop · L", self.looping.is_some(), Message::ToggleLoop),
            container(
                row![
                    text(style::time(self.playhead))
                        .size(13)
                        .font(iced::Font::MONOSPACE),
                    text(format!(
                        "/ {}",
                        style::time(self.session.project().duration_us())
                    ))
                    .size(12)
                    .color(style::MUTED)
                ]
                .spacing(7)
                .align_y(Alignment::Center)
            )
            .padding([5, 10]),
            Space::new().width(Length::Fill),
            self.meter(None),
        ]
        .align_y(Alignment::Center)
        .spacing(style::GAP);
        if self.selected.is_some() && self.review.is_none() {
            bar = bar
                .push(Icon::Cut.optional_tool(
                    self.split_blocker().unwrap_or("Split at playhead · S"),
                    self.applies(palette::Act::Split).then_some(Message::Split),
                ))
                .push(Icon::Trash.tool("Delete clip", Message::Delete))
                .push(Space::new().width(8));
        } else {
            bar = bar.push(Space::new().width(2. * style::CONTROL + 2. * style::GAP + 8.));
        }
        let widest = self.scale.widest(self.shown().duration_us()).ln();
        let closest = timeline::scale::CLOSEST.ln();
        let zoom = slider(
            widest..=closest,
            self.scale.px_per_s.ln().clamp(widest, closest),
            |zoom| Message::Zoom(zoom.exp()),
        )
        .step(0.01_f32);
        bar.push(Icon::Magnet.toggle("Snapping · N", self.snapping, Message::ToggleSnap))
            .push(Icon::Minus.tool("Zoom out", Message::Zoom(self.scale.px_per_s / 1.25)))
            .push(zoom.width(80))
            .push(Icon::Plus.tool("Zoom in", Message::Zoom(self.scale.px_per_s * 1.25)))
            .push(Icon::Fit.tool("Fit project · 0", Message::Fit))
            .into()
    }

    fn scene_image(&self, at: Micros) -> Option<image::Handle> {
        match compose::shot_at(self.shown(), &self.videos, at)? {
            compose::Shot::Still(id, _) => Some(image::Handle::from_path(store::media_path(
                self.session.dir(),
                self.shown().asset(id)?,
            ))),
            compose::Shot::Video(id, pts, _) => self.thumbs.get((id, pts)).cloned(),
            compose::Shot::Empty => None,
        }
    }

    fn timeline(&self) -> Element<'_, Message> {
        let program = Timeline {
            dragging_asset: self.library.dragging,
            parameter: self.parameter,
            pencil: self.pencil,
            picked: self.picked,
            drawing: self.drawing.filter(|id| {
                self.review.is_none() && self.selected.is_some_and(|selected| selected.clip == *id)
            }),
            dialogue: &self.dialogue,
            project: self.shown(),
            audio: &self.audio,
            cached_peaks: &self.cached_peaks,
            scale: self.view_scale(),
            heights: &self.heights,
            snapping: self.snapping,
            playhead: self.playhead,
            selected: self.selected,
            group: &self.group,
            marks: self.marks,
            looped: self.loop_range(),
            thumbs: &self.thumbs,
            videos: &self.videos,
        };
        let height = program.height();
        let bar = timeline::Scrollbar {
            scale: program.scale,
            duration: program.project.duration_us(),
        };
        let add = button(
            row![Icon::Plus.view(style::TEXT), text("Add track").size(12)]
                .spacing(7)
                .align_y(Alignment::Center),
        )
        .padding([5, 12])
        .width(Length::Fill)
        .height(timeline::RULER_H)
        .style(style::nav(false))
        .on_press(Message::NewTrack);
        let tracks = &self.shown().tracks;
        let mut headers =
            column![iced::widget::mouse_area(add).on_enter(Message::HeaderOver(None))];
        let insertion = self.header_drag.and_then(|(source, target)| {
            let from = tracks.iter().position(|track| track.id == source)?;
            let to = tracks.iter().position(|track| Some(track.id) == target)?;
            (from != to).then_some(to + usize::from(from < to))
        });
        for (index, track) in tracks.iter().enumerate() {
            let header = self.lane_header(
                track,
                program.lane_height(index),
                program.expanded() == Some(index),
            );
            headers = if insertion == Some(index)
                || insertion == Some(index + 1) && index + 1 == tracks.len()
            {
                let line = container(Space::new())
                    .width(Length::Fill)
                    .height(2)
                    .style(|_| container::Style {
                        background: Some(style::ACCENT.into()),
                        ..Default::default()
                    });
                let overlay = if insertion == Some(index) {
                    column![line, Space::new().height(Length::Fill)]
                } else {
                    column![Space::new().height(Length::Fill), line]
                };
                headers.push(iced::widget::stack![header, overlay])
            } else {
                headers.push(header)
            };
        }
        let headers = iced::widget::mouse_area(headers).on_exit(Message::HeaderOver(None));
        let lanes = Element::from(canvas(program).width(Length::Fill).height(height))
            .map(Message::Timeline);
        let timeline = row![
            beside_lanes(headers.into()),
            container(lanes).id("timeline")
        ]
        .height(height);
        let bar = canvas(bar)
            .width(Length::Fill)
            .height(timeline::SCROLLBAR_H);
        let bar = row![
            beside_lanes(Space::new().height(timeline::SCROLLBAR_H).into()),
            container(Element::from(bar).map(Message::Timeline)).id("timeline-scroll"),
        ];
        let room = if self.drawing.is_some() { 380.0 } else { 328.0 };
        column![scrollable(timeline).height(height.min(room)), bar].into()
    }

    fn editor(&self) -> Element<'_, Message> {
        let selected = self.selected.and_then(|at| self.clip(at));
        let audio = selected.filter(|(track, _)| {
            track.kind.media() == Media::Audio
                && self.review.is_none()
                && self.take.is_none()
                && !self.adding_track
                && self.track_editor.is_none_or(|id| id == track.id)
        });
        let inspecting_clip = selected.is_some_and(|(track, clip)| {
            layout::show_clip(
                track.kind,
                self.window_width,
                self.clip_visible,
                self.drawing == Some(clip.id),
            )
        });
        let drawer = self.drawer();
        let inspecting = self.review.is_some()
            || self.take.is_some()
            || self.adding_track
            || (inspecting_clip && self.track_editor.is_none())
            || (self.scene.is_some() && self.track_editor.is_none());
        let shown = layout::panels(
            inspecting,
            self.window_width,
            self.story_open,
            drawer.as_ref().map(|d| d.0),
            self.widths,
        );
        let mut top = row![].height(Length::Fill);
        if let Some((_, panel)) = drawer {
            let side = if self.page == Page::Narration {
                layout::Side::Narration
            } else {
                layout::Side::Media
            };
            top = top.push(panel).push(side.divider());
        } else if shown.story {
            let pick = self.story_pick.filter(|p| self.selected == Some(p.0));
            top = top
                .push(
                    container(
                        story::view(self.shown(), self.playhead, self.selected, pick, |at| {
                            self.scene_image(at)
                        })
                        .map(Message::Story),
                    )
                    .width(self.widths.width(layout::Side::Story, self.window_width)),
                )
                .push(layout::Side::Story.divider());
        }
        top = top.push(self.preview_view());
        if shown.inspector {
            top = top
                .push(layout::Side::Inspector.divider())
                .push(self.inspector());
        }
        // Always a child here, so the timeline keeps its scroll and clicks as the strip comes and goes.
        let strip = audio.map_or_else(
            || self.group_strip().unwrap_or_else(|| Space::new().into()),
            |(track, clip)| {
                audio_strip(
                    track,
                    clip,
                    self.drawing
                        .filter(|id| *id == clip.id)
                        .map(|_| self.parameter),
                    self.drawing
                        .filter(|id| *id == clip.id)
                        .map(|_| (self.pencil_button(), self.point_tools(track, clip))),
                    shown.inspector && inspecting_clip && self.track_editor.is_none(),
                    self.track_editor == Some(track.id),
                )
            },
        );
        let main = column![top, strip].width(Length::Fill);
        let main = main
            .push(container(self.transport()).padding([8, 16]))
            .push(self.timeline());
        main.extend(self.rack_view()).into()
    }

    fn preview_view(&self) -> Element<'_, Message> {
        if self.page == Page::Media
            && let Some(asset) = self
                .library
                .preview
                .and_then(|id| self.session.project().asset(id))
        {
            return container(self.poster(asset))
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(20)
                .into();
        }
        let shot = compose::shot_at(
            self.shown(),
            &self.videos,
            preview_time(self.playhead, self.shown().duration_us()),
        );
        let content: Element<'_, Message> = match (shot, &self.frame) {
            (Some(compose::Shot::Empty), None) if self.shown().duration_us() != 0 => center(
                style::label(if self.playhead >= self.shown().duration_us() {
                    "End of project"
                } else {
                    "Audio only"
                }),
            )
            .into(),
            (Some(compose::Shot::Empty), None) => center(
                column![
                    text("Nothing on the Video track here").size(15),
                    style::label(
                        "Import screenshots or pictures under Media and add them to Video."
                    ),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .into(),
            // The latest composed picture, until the one for this shot is ready.
            (_, Some((_, handle))) => {
                let picture = image(handle.clone())
                    .content_fit(iced::ContentFit::Contain)
                    .width(Length::Fill)
                    .height(Length::Fill);
                match self.preview_overlay() {
                    Some(overlay) => iced::widget::stack![picture, overlay].into(),
                    None => picture.into(),
                }
            }
            (_, None) => center(style::label("Loading frame…")).into(),
        };
        container(content)
            .padding(16)
            .height(Length::FillPortion(1))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(iced::color!(0x0b_0d_0e))),
                border: Border::default().color(style::LINE).width(1),
                ..container::Style::default()
            })
            .into()
    }

    /// A camera move to `focus` starting at the playhead on the selected picture clip: three
    /// seconds, or what is left of the clip, easing in, holding and returning to full frame.
    fn add_focus(&mut self, focus: cueframe_core::camera::Focus) {
        use cueframe_core::camera::{self, Move};
        let Some(tool) = self.focus_tool.take() else {
            return;
        };
        let Some((track, clip)) = self.selected.and_then(|s| self.clip(s)) else {
            return;
        };
        if let FocusTool::Redact | FocusTool::Track(_) = tool {
            let (track, clip) = (track.id, clip.clone());
            self.hide(track, &clip, tool, focus);
            return;
        }
        let from = clip.source_at(self.playhead);
        let to = (from + clip.scaled(3_000_000)).min(clip.source_in_us + clip.source_len());
        if to < from + 500_000 {
            self.notice =
                Some("Leave at least half a second of the clip after the playhead.".into());
            return;
        }
        let (zoom, dim) = match tool {
            FocusTool::Highlight => (1.0, 0.55),
            _ => (2.0, 0.3),
        };
        let command = Command::SetCamera {
            track: track.id,
            clip: clip.id,
            moves: camera::with(&clip.camera, Move::around(focus, zoom, dim, from, to)),
        };
        self.command(command);
    }

    /// Hides what a box drawn on the preview covers, as fractions of the source picture so it
    /// stays on that content: a new area for the whole clip, or a new position for one from
    /// the playhead on.
    fn hide(
        &mut self,
        track: Uuid,
        clip: &Clip,
        tool: FocusTool,
        drawn: cueframe_core::camera::Focus,
    ) {
        use cueframe_core::redact::{Key, Mask};
        let source = clip.source_at(self.playhead);
        let look = compose::Look {
            framing: clip.framing(source),
            placement: clip.picture.placement(),
            hidden: compose::Hidden::default(),
            blend: None,
        };
        let canvas = self.session.project().aspect.canvas();
        let size = self
            .videos
            .get(&clip.asset_id)
            .map_or(canvas, |info| (info.width, info.height));
        let a = compose::picture_point(&look, canvas, size, (drawn.x, drawn.y));
        let b = compose::picture_point(
            &look,
            canvas,
            size,
            (drawn.x + drawn.width, drawn.y + drawn.height),
        );
        let area = cueframe_core::camera::Focus {
            x: a.0,
            y: a.1,
            width: b.0 - a.0,
            height: b.1 - a.1,
        };
        if area.width <= 0.0 || area.height <= 0.0 {
            self.notice = Some("Draw the box over the picture.".into());
            return;
        }
        let mut masks = clip.masks.clone();
        match tool {
            FocusTool::Track(index) if index < masks.len() => {
                masks[index] = masks[index].with_key(source, area);
            }
            _ => masks.push(Mask {
                start_us: clip.source_in_us,
                end_us: clip.source_in_us + clip.source_len(),
                keys: vec![Key {
                    at_us: source,
                    area,
                }],
            }),
        }
        self.command(Command::SetMasks {
            track,
            clip: clip.id,
            masks,
        });
    }

    /// The canvas over the preview while a picture clip is selected and on screen: a focus to
    /// draw, or move and scale handles.
    fn preview_overlay(&self) -> Option<Element<'_, Message>> {
        if self.focus_tool.is_some() {
            self.picture_handles()?;
            return Some(
                canvas(handles::FocusDraw {
                    canvas: self.session.project().aspect.canvas(),
                    drawn: Box::new(Message::FocusDrawn),
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            );
        }
        let handles = self.picture_handles()?;
        Some(
            canvas(handles)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    /// Move and scale handles for the selected picture clip while it is on screen.
    fn picture_handles(&self) -> Option<handles::Handles<Message>> {
        if self.review.is_some() {
            return None;
        }
        let (track, clip) = self.selected.and_then(|s| self.clip(s))?;
        let on_screen = clip.start_us <= self.playhead && self.playhead < clip.end_us();
        if track.kind != TrackKind::Video || !on_screen {
            return None;
        }
        let canvas = self.session.project().aspect.canvas();
        let source = self
            .videos
            .get(&clip.asset_id)
            .map_or(canvas, |info| (info.width, info.height));
        Some(handles::Handles {
            picture: clip.picture,
            source,
            canvas,
            moved: Box::new(|picture| Message::Adjust(Adjust::Picture(picture))),
            released: Message::AdjustDone,
        })
    }

    fn inspector(&self) -> Element<'_, Message> {
        let parts = if let Some(panel) = self.review_panel() {
            panel
        } else if let Some(take) = &self.take {
            column![take.view(self.session.project(), Message::Take)]
        } else if self.adding_track {
            [
                TrackKind::Video,
                TrackKind::Narration,
                TrackKind::Music,
                TrackKind::Recording,
            ]
            .into_iter()
            .fold(
                column![style::heading("Add track")].spacing(10),
                |panel, kind| {
                    let name = format!("{kind:?}");
                    panel.push(button(text(name.clone())).style(style::ghost).on_press(
                        Message::TrackCommand(Command::AddTrack {
                            kind,
                            name,
                            id: None,
                        }),
                    ))
                },
            )
        } else if let Some((track, clip)) = self.selected.and_then(|s| self.clip(s)) {
            let mut parts = column![].spacing(14);
            if let Some((at, word)) = self.story_pick.filter(|p| self.selected == Some(p.0))
                && let Some(words) = story::picked(self.session.project(), at, word)
            {
                if let Some(phrase) = story::phrase_controls(
                    self.session.project(),
                    at,
                    word,
                    self.phrase_end,
                    &self.pause_ms,
                ) {
                    parts = parts.push(phrase.map(Message::Story));
                }
                parts = parts.push(words.map(Message::Story));
            }
            parts.push(self.clip_panel(track, clip))
        } else if let Some(panel) = self.scene_panel() {
            panel
        } else {
            return Space::new().into();
        };
        let close_action = if self.track_editor.is_some() || self.adding_track {
            Message::TrackEditor(None)
        } else if self
            .selected
            .and_then(|at| self.clip(at))
            .is_some_and(|(track, _)| track.kind.media() == Media::Audio)
        {
            Message::ShowClip(false)
        } else {
            Message::Deselect
        };
        let close = Icon::Close.tool("Close inspector", close_action);
        let parts = if self.take.is_none() && self.review.is_none() && self.track_editor.is_none() {
            column![container(close).align_right(Length::Fill), parts].spacing(8)
        } else {
            parts
        };
        container(
            scrollable(parts)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(4)
                        .scroller_width(4)
                        .spacing(6),
                ))
                .height(Length::Fill),
        )
        .width(
            self.widths
                .width(layout::Side::Inspector, self.window_width),
        )
        .height(Length::Fill)
        .padding(18)
        .style(style::panel)
        .into()
    }

    fn settings(&self, section: Section) -> Element<'_, Message> {
        let tabs = [
            (Section::Project, "Project"),
            (Section::Captions, "Captions"),
            (Section::Tools, "Tools"),
            (Section::Engine, "Voice engine"),
        ]
        .into_iter()
        .fold(row![].spacing(10), |tabs, (target, label)| {
            tabs.push(
                button(label)
                    .style(style::nav(target == section))
                    .on_press(Message::Page(Page::Settings(target))),
            )
        });
        let content = match section {
            Section::Project => column![
                text_input("Title", &self.session.project().title)
                    .on_input(|title| Message::Adjust(Adjust::Title(title)))
                    .on_submit(Message::AdjustDone)
                    .padding(10),
                self.shape_view(),
                self.brand_view(),
                self.status_view()
            ],
            Section::Captions => column![self.captions_view()],
            Section::Tools => column![
                self.dub_view(),
                self.sound_check_view(),
                self.edit_check_view(),
                self.suggestions_view()
            ],
            Section::Engine => {
                let status = match &self.engine {
                    EngineState::Starting => "Starting…",
                    EngineState::Ready => "Ready",
                    EngineState::Failed(error) => error.as_str(),
                };
                let mut engine = column![
                    style::heading("Local voice engine"),
                    text(status),
                    style::heading("Speech recognition")
                ];
                engine = match &self.speech {
                    SpeechModel::Installed => engine.push(text("Whisper base installed")),
                    SpeechModel::Installing => engine.push(text("Downloading Whisper base…")),
                    SpeechModel::Missing | SpeechModel::Failed(_) => {
                        if let SpeechModel::Failed(error) = &self.speech {
                            engine = engine.push(text(error).color(style::WARNING));
                        }
                        engine.push(
                            button(text(format!(
                                "Download Whisper base ({})",
                                speech::DOWNLOAD_SIZE
                            )))
                            .style(style::ghost)
                            .on_press(Message::InstallSpeech),
                        )
                    }
                };
                engine
            }
        };
        let body = column![
            text("Settings").size(24).font(style::BOLD),
            tabs.wrap(),
            content.spacing(20)
        ]
        .spacing(24);
        scrollable(
            container(container(body).max_width(740))
                .center_x(Length::Fill)
                .padding(24),
        )
        .height(Length::Fill)
        .into()
    }

    /// The selected scene: its name, span and the scene commands.
    fn scene_panel(&self) -> Option<iced::widget::Column<'_, Message>> {
        let (id, typed) = self.scene.as_ref()?;
        let project = self.session.project();
        let scene = project.scene(*id).ok()?;
        let index = project.scenes.iter().position(|s| s.id == *id)?;
        let id = *id;
        let edit = |command| Message::Story(story::Action::Edit(command));
        let rename = edit(Command::RenameScene {
            scene: id,
            name: typed.trim().to_owned(),
        });
        let small = |label: &'static str| button(text(label).size(12)).style(style::ghost);
        Some(
            column![
                text("Scene").size(16).font(style::BOLD),
                text_input("Name", typed)
                    .padding(8)
                    .on_input(Message::SceneName)
                    .on_submit(rename),
                style::label(format!(
                    "{} – {} · {}",
                    style::time(scene.start_us),
                    style::time(scene.end_us),
                    style::time(scene.end_us - scene.start_us)
                )),
                row![
                    small("Play").on_press(Message::Story(story::Action::Preview(
                        scene.start_us + 1_000_000,
                        scene.end_us.saturating_sub(1_000_000).max(scene.start_us)
                    ))),
                    small("Duplicate").on_press(edit(Command::DuplicateScene {
                        scene: id,
                        id: None
                    })),
                    small("Remove marker").on_press(edit(Command::RemoveScene { scene: id })),
                ]
                .spacing(4),
                row![
                    small("Move earlier").on_press_maybe(
                        index
                            .checked_sub(1)
                            .map(|index| { edit(Command::MoveScene { scene: id, index }) })
                    ),
                    small("Move later").on_press_maybe((index + 1 < project.scenes.len()).then(
                        || edit(Command::MoveScene {
                            scene: id,
                            index: index + 1
                        })
                    )),
                ]
                .spacing(4),
                transition_view(scene, edit),
                fit_view(project, scene.id),
                style::label("Esc clears the selection."),
            ]
            .spacing(12),
        )
    }

    /// The cut's output shape, the other shapes to make a cut for, and clips whose focus no
    /// longer fits since it was reframed.
    fn shape_view(&self) -> Element<'_, Message> {
        use cueframe_core::reframe::Aspect;
        let project = self.session.project();
        let current = project.aspect;
        let (w, h) = current.canvas();
        let mut choices = row![].spacing(4);
        for aspect in Aspect::ALL {
            choices = choices.push(
                button(text(aspect.name()).size(12))
                    .style(style::chip(aspect == current))
                    .on_press_maybe((aspect != current).then_some(Message::ShapeCut(aspect))),
            );
        }
        let mut panel = column![
            text("Shape").size(14).font(style::BOLD),
            choices,
            style::label(format!(
                "{w} × {h}. Another shape makes a new cut framed for it; this one stays as it is."
            )),
        ]
        .spacing(8);
        for (_, _, start, _) in project.framing_to_check() {
            panel = panel.push(
                row![
                    style::label(format!("Focus cut off at {}", style::time(start))),
                    Space::new().width(Length::Fill),
                    button(text("Go").size(12))
                        .style(style::ghost)
                        .on_press(Message::Seek(start)),
                ]
                .align_y(Alignment::Center),
            );
        }
        panel.into()
    }

    /// The cut's language: make a dub of it, or how far the dub's translation has come.
    fn dub_view(&self) -> Element<'_, Message> {
        let project = self.session.project();
        let heading = text("Language").size(14).font(style::BOLD);
        if let Some(language) = &project.dub {
            let left = project.turns.iter().filter(|t| t.is_untranslated()).count();
            let library: Vec<(&str, &str)> = self
                .voices
                .profiles
                .iter()
                .map(|p| (p.id.as_str(), p.language.as_str()))
                .collect();
            let voices = project
                .dub_gaps(&library)
                .iter()
                .filter(|gap| !matches!(gap, cueframe_core::dub::Gap::Untranslated { .. }))
                .count();
            let lines = match left {
                0 => "Every line is translated.".to_owned(),
                1 => "1 line still has its original words and take.".to_owned(),
                n => format!("{n} lines still have their original words and takes."),
            };
            let speakers = match voices {
                0 => String::new(),
                1 => format!(" 1 speaker needs a voice for {language}."),
                n => format!(" {n} speakers need a voice for {language}."),
            };
            let status = format!("A {language} dub. {lines}{speakers}");
            return column![heading, style::label(status)].spacing(8).into();
        }
        let language = self.dub_language.trim();
        let ready = !project.turns.is_empty() && cueframe_core::dub::valid_language(language);
        column![
            heading,
            row![
                text_input("Language code: es, fr, pt-BR", &self.dub_language)
                    .on_input(Message::DubLanguage)
                    .on_submit_maybe(ready.then_some(Message::DubCut))
                    .padding(6)
                    .size(12),
                button(text("Make dub").size(12))
                    .style(style::ghost)
                    .on_press_maybe(ready.then_some(Message::DubCut)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            style::label(if project.turns.is_empty() {
                "Write a script on the Narration page to dub it."
            } else {
                "Makes a new cut to translate; this one stays as it is."
            }),
        ]
        .spacing(8)
        .into()
    }

    /// The editorial check: each finding with its time, scene and measurement. Report only.
    fn edit_check_view(&self) -> Element<'_, Message> {
        use cueframe_core::issues::Severity;
        let mut panel = column![
            row![
                text("Edit check").size(14).font(style::BOLD),
                Space::new().width(Length::Fill),
                button(text("Check").size(12))
                    .style(style::ghost)
                    .on_press(Message::CheckEdit),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        let Some(findings) = &self.edit_check else {
            return panel.into();
        };
        let errors = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        panel = panel.push(style::label(match (errors, findings.len() - errors) {
            (0, 0) => "No problems found.".to_owned(),
            (0, warnings) => format!("{warnings} to look at; export will work."),
            (errors, warnings) => {
                format!("{errors} would stop export · {warnings} to look at")
            }
        }));
        for finding in findings.iter().take(30) {
            let color = if finding.severity == Severity::Error {
                style::DANGER
            } else {
                style::MUTED
            };
            let m = &finding.measurement;
            let scene = finding
                .scene_name
                .as_ref()
                .map(|n| format!("{n} · "))
                .unwrap_or_default();
            panel = panel.push(
                row![
                    button(text(style::time(finding.start_us)).size(12))
                        .padding([2, 6])
                        .style(style::ghost)
                        .on_press(Message::Seek(finding.start_us)),
                    column![
                        text(&finding.message).size(12).color(color),
                        style::label(format!(
                            "{scene}{}: {:.2} {} (limit {:.2})",
                            m.name, m.value, m.unit, m.limit
                        )),
                    ]
                    .spacing(1),
                ]
                .spacing(6),
            );
        }
        panel.into()
    }

    /// Burned-in captions: on or off, a preset and a position, each one shared command.
    fn captions_view(&self) -> Element<'_, Message> {
        use cueframe_core::captions::{Position, Preset};
        let style = self.session.project().caption_style;
        let set = move |style| Message::TrackCommand(Command::CaptionStyle { style });
        let chip = |label: &'static str, active: bool, message: Message| {
            button(text(label).size(12))
                .style(style::chip(active))
                .on_press(message)
        };
        let mut panel = column![
            row![
                text("Captions").size(14).font(style::BOLD),
                Space::new().width(Length::Fill),
                chip(
                    if style.burn_in {
                        "Shown in video"
                    } else {
                        "Off"
                    },
                    style.burn_in,
                    set(cueframe_core::captions::Style {
                        burn_in: !style.burn_in,
                        ..style
                    }),
                ),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        if style.burn_in {
            panel = panel
                .push(
                    [
                        ("Clean", Preset::Clean),
                        ("Boxed", Preset::Boxed),
                        ("Large", Preset::Large),
                    ]
                    .into_iter()
                    .fold(row![].spacing(4), |row, (label, preset)| {
                        row.push(chip(
                            label,
                            style.preset == preset,
                            set(cueframe_core::captions::Style { preset, ..style }),
                        ))
                    }),
                )
                .push(
                    [("Bottom", Position::Bottom), ("Top", Position::Top)]
                        .into_iter()
                        .fold(row![].spacing(4), |row, (label, position)| {
                            row.push(chip(
                                label,
                                style.position == position,
                                set(cueframe_core::captions::Style { position, ..style }),
                            ))
                        }),
                );
        }
        panel
            .push(style::label(
                "Made from timed words. Export as SRT or WebVTT from Export.",
            ))
            .into()
    }

    /// The whole mix's loudness, peak, clipping and pauses, each time a button that seeks there.
    fn sound_check_view(&self) -> Element<'_, Message> {
        let mut panel = column![
            row![
                text(format!(
                    "Check · {}",
                    self.delivery_request()
                        .scope
                        .track()
                        .and_then(|id| self.shown().track(id).ok())
                        .map_or("Full mix", |track| &track.name)
                ))
                .size(13)
                .font(style::BOLD),
                Space::new().width(Length::Fill),
                button(
                    text(if self.checking_sound {
                        "Checking…"
                    } else {
                        "Check"
                    })
                    .size(12)
                )
                .style(style::ghost)
                .on_press_maybe((!self.checking_sound).then_some(Message::CheckSound)),
            ]
            .align_y(Alignment::Center)
        ]
        .spacing(6);
        match &self.sound_check {
            None => {}
            Some(Err(error)) => panel = panel.push(style::label(error.as_str())),
            Some(Ok(report)) => {
                let level = |value: Option<f32>, unit| {
                    value.map_or_else(|| "silent".to_owned(), |v| format!("{v:.1} {unit}"))
                };
                panel = panel.push(style::label(format!(
                    "Loudness {} · peak {}",
                    level(report.integrated_lufs, "LUFS"),
                    level(report.peak_dbfs, "dBFS")
                )));
                for (title, spans) in [("Clipping", &report.clipping), ("Pauses", &report.pauses)] {
                    if spans.is_empty() {
                        panel = panel.push(style::label(format!("{title}: none")));
                        continue;
                    }
                    let times = spans.iter().take(6).fold(
                        row![style::label(format!("{title}:"))].spacing(4),
                        |times, span| {
                            times.push(
                                button(text(style::time(span.start_us)).size(12))
                                    .style(style::ghost)
                                    .on_press(Message::Finding(span.start_us)),
                            )
                        },
                    );
                    panel = panel.push(times.align_y(Alignment::Center));
                }
            }
        }
        panel.into()
    }

    /// The clip's word timings: how many, whether they still match the audio, and a way to time
    /// them (again).
    fn words_row(&self, asset: Uuid) -> Element<'_, Message> {
        let project = self.session.project();
        let stored = project.alignments.get(&asset);
        let fingerprint = self.fingerprints.get(&asset);
        let status = match (stored, fingerprint) {
            _ if self.timing_words == Some(asset) => "Listening for words…".to_owned(),
            (None, _) => "No word timings yet".to_owned(),
            (Some(alignment), Some(f)) if *f == alignment.fingerprint => words::summary(alignment),
            (Some(_), Some(_)) => "The audio changed; time the words again".to_owned(),
            (Some(alignment), None) => words::summary(alignment),
        };
        let mut status = column![style::label(status)];
        if let Some(problem) = &self.words_problem {
            status = status.push(style::label(problem.as_str()));
        }
        let on_device = self.speech == SpeechModel::Installed;
        match &self.speech {
            SpeechModel::Installed => {}
            SpeechModel::Installing => {
                status = status.push(style::label(format!(
                    "Downloading on-device recognition ({})…",
                    speech::DOWNLOAD_SIZE
                )));
            }
            SpeechModel::Missing | SpeechModel::Failed(_) => {
                if let SpeechModel::Failed(error) = &self.speech {
                    status = status.push(style::label(error.as_str()));
                }
                status = status.push(
                    button(
                        text(format!(
                            "Install local recognition · {}",
                            speech::DOWNLOAD_SIZE
                        ))
                        .size(11),
                    )
                    .padding([2, 6])
                    .style(style::ghost)
                    .on_press(Message::InstallSpeech),
                );
            }
        }
        let ready =
            self.timing_words.is_none() && (on_device || matches!(self.engine, EngineState::Ready));
        let action = if self.timing_words == Some(asset) {
            button(text("Stop").size(12))
                .style(style::ghost)
                .on_press(Message::StopWords)
        } else {
            button(
                text(if stored.is_some() {
                    "Time again"
                } else {
                    "Time words"
                })
                .size(12),
            )
            .style(style::ghost)
            .on_press_maybe(ready.then_some(Message::TimeWords(asset)))
        };
        column![status.spacing(6), action].spacing(8).into()
    }

    fn link_row<'a>(
        &'a self,
        track: &'a cueframe_core::Track,
        clip: &'a Clip,
    ) -> Option<Element<'a, Message>> {
        clip.link?;
        let others = self
            .session
            .project()
            .linked(track.id, clip.id)
            .map_or(0, |members| members.len() - 1);
        Some(
            row![
                style::label(format!(
                    "Linked with {others} clip{}; edits move them together",
                    if others == 1 { "" } else { "s" }
                )),
                Space::new().width(Length::Fill),
                button(text("Unlink").size(12))
                    .style(style::ghost)
                    .on_press(Message::TrackCommand(Command::Unlink {
                        track: track.id,
                        clip: clip.id,
                    })),
            ]
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// A clip's own label and colour; both optional.
    fn label_view<'a>(&'a self, clip: &'a Clip) -> Element<'a, Message> {
        let typed = self
            .label_draft
            .as_ref()
            .filter(|(at, _)| Some(*at) == self.selected)
            .map_or(clip.label.as_deref().unwrap_or_default(), |(_, t)| {
                t.as_str()
            });
        column![
            text_input("Label (Enter to save)", typed)
                .id("clip-label")
                .on_input(Message::ClipLabelTyped)
                .on_submit(Message::ClipLabelSave)
                .padding(8),
            clip_menu::swatches(clip.color),
        ]
        .spacing(8)
        .into()
    }

    fn voice_clip<'a>(&'a self, track: Uuid, clip: &'a Clip) -> Element<'a, Message> {
        let mut parts = column![].spacing(12);
        let target = ClipRef {
            track,
            clip: clip.id,
        };
        if let Some(spoken) = self.shown().spoken(clip).filter(|s| !s.words.is_empty()) {
            let picked = self
                .story_pick
                .filter(|(at, _)| *at == target)
                .map(|(_, index)| index);
            parts = parts.push(
                story::transcript(target, &spoken, self.playhead, picked).map(Message::Story),
            );
        } else if let Some(performance) = &clip.performance {
            parts = parts
                .push(style::label("Full take"))
                .push(text(performance.plain_text()).size(15));
        }
        let mut actions = row![
            button(text("Play clip").size(13))
                .style(style::primary)
                .on_press(Message::ListenClip)
        ]
        .spacing(8);
        if clip.performance.is_some() {
            actions = actions.push(
                button(text("Edit narration").size(13))
                    .style(style::ghost)
                    .on_press(Message::EditNarration),
            );
        }
        if clip.performance.is_none() {
            return parts
                .push(actions)
                .push(style::label(
                    "Imported audio has no editable narration script.",
                ))
                .into();
        }
        parts.push(actions).into()
    }

    fn clip_panel<'a>(
        &'a self,
        track: &'a cueframe_core::Track,
        clip: &'a Clip,
    ) -> iced::widget::Column<'a, Message> {
        let name = self
            .session
            .project()
            .asset(clip.asset_id)
            .map_or("Missing media", |a| a.name.as_str());
        let mut parts = column![
            column![
                text(clip.label.as_deref().unwrap_or(name))
                    .size(16)
                    .font(style::BOLD),
                style::label(format!(
                    "{} · {} – {}",
                    track.name,
                    style::time(clip.start_us),
                    style::time(clip.end_us())
                )),
            ]
            .spacing(2),
        ]
        .spacing(14);
        if track.kind == TrackKind::Music {
            parts = parts.push(
                button(text("Play clip").size(13))
                    .style(style::primary)
                    .on_press(Message::ListenClip),
            );
        }
        if matches!(track.kind, TrackKind::Narration | TrackKind::Recording) {
            parts = parts.push(self.voice_clip(track.id, clip));
        }
        if track.kind.media() == Media::Audio {
            parts = parts.push(self.edges_view(clip));
        }
        if let Some(turn) = clip.turn_id
            && let Some(gap) = self.shown().turn_gap(turn)
        {
            let change = |title, delta| {
                button(text(title).size(12))
                    .style(style::ghost)
                    .on_press(Message::TurnGap(turn, gap + delta))
            };
            let kind = if gap < 0 { "Overlap" } else { "Pause" };
            parts = parts.push(
                column![
                    style::label(format!("{kind} · {} ms before this line", gap.abs() / 1000)),
                    row![
                        change("−100 ms", -100_000),
                        change("+100 ms", 100_000),
                        button(text("Play transition").size(12))
                            .style(style::ghost)
                            .on_press(Message::ListenTurn(turn))
                    ],
                    style::label("Later lines move with this one.")
                ]
                .spacing(4),
            );
        }
        if track.kind == TrackKind::Video {
            parts = parts.push(speed_row(track.id, clip));
            parts = parts
                .push(camera_panel(track.id, clip, self.focus_tool))
                .push(picture_panel(clip));
        }
        if let Some(linked) = self.link_row(track, clip) {
            parts = parts.push(linked);
        }
        if matches!(track.kind, TrackKind::Narration | TrackKind::Recording) {
            parts = parts.push(
                button(
                    text(if self.timing_open {
                        "Hide word timing"
                    } else {
                        "Word timing"
                    })
                    .size(12),
                )
                .style(style::nav(self.timing_open))
                .on_press(Message::ToggleTiming),
            );
            if self.timing_open || self.timing_words == Some(clip.asset_id) {
                parts = parts.push(self.words_row(clip.asset_id));
            }
        }
        parts = parts.push(
            button(
                text(if self.clip_details {
                    "Hide label and color"
                } else {
                    "Label and color"
                })
                .size(12),
            )
            .style(style::nav(self.clip_details))
            .on_press(Message::ClipDetails),
        );
        if self.clip_details {
            parts = parts.push(self.label_view(clip));
        }
        parts
    }

    fn media(&self) -> Element<'_, Message> {
        let header = column![
            text("Media").size(22).font(style::BOLD),
            style::label("Drag to a track or press Enter to add the first match."),
            row![
                button(text("Import…").size(13))
                    .padding([8, 16])
                    .style(style::primary)
                    .on_press(Message::Import),
                button(text("Capture window…").size(13))
                    .padding([8, 16])
                    .style(style::ghost)
                    .on_press_maybe(
                        matches!(self.capture, Capture::Idle)
                            .then_some(Message::Capture(Capturing::List))
                    ),
            ]
            .spacing(8)
            .wrap()
        ]
        .spacing(8);
        container(column![header, self.library_rows()].spacing(10))
            .padding(18)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn cuts_view(&self) -> Element<'_, Message> {
        let open = self.session.project().id;
        let cut_list = self.cuts.iter().fold(column![].spacing(6), |c, cut| {
            let action: Element<'_, Message> = if cut.id == open {
                style::label("Open now")
            } else {
                row![
                    button(text("Open").size(12))
                        .style(style::ghost)
                        .on_press(Message::OpenCut(cut.id)),
                    button(text("Remove").size(12))
                        .style(style::ghost)
                        .on_press_maybe((!cut.main).then_some(Message::RemoveCut(cut.id))),
                ]
                .spacing(4)
                .into()
            };
            c.push(
                row![
                    text(if cut.main {
                        format!("{} (main)", cut.title)
                    } else {
                        cut.title.clone()
                    })
                    .size(13)
                    .width(Length::Fill),
                    action,
                ]
                .align_y(Alignment::Center),
            )
        });
        container(
            column![
                style::heading("Cuts"),
                style::label(
                    "Alternate versions with their own edits and history, sharing this project's media."
                ),
                row![
                    text_input("New cut name, e.g. 30-second teaser", &self.cut_name)
                        .on_input(Message::CutName)
                        .on_submit(Message::NewCut)
                        .padding(8)
                        .width(320),
                    button(text("Save as new cut").size(13))
                        .style(style::ghost)
                        .on_press(Message::NewCut),
                ]
                .spacing(8),
                cut_list,
            ]
            .spacing(10),
        )
        .padding([12, 14])
        .style(style::card)
        .into()
    }

    fn projects(&self) -> Element<'_, Message> {
        let list = self
            .projects
            .iter()
            .fold(column![].spacing(8), |c, listed| {
                let action: Element<'_, Message> = if listed.dir == self.session.dir() {
                    style::label("Open now")
                } else {
                    button(text("Open").size(12))
                        .style(style::ghost)
                        .on_press(Message::OpenProject(listed.dir.clone()))
                        .into()
                };
                c.push(
                    container(
                        row![
                            column![
                                text(&listed.title).size(14).font(style::BOLD),
                                style::label(listed.dir.display().to_string()),
                            ]
                            .spacing(2)
                            .width(Length::Fill),
                            action,
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding([10, 14])
                    .style(style::card),
                )
            });
        let saved = self
            .checkpoints
            .iter()
            .fold(column![].spacing(6), |c, checkpoint| {
                c.push(
                    row![
                        text(&checkpoint.name).size(13).width(Length::Fill),
                        button(text("Restore").size(12))
                            .style(style::ghost)
                            .on_press(Message::RestoreCheckpoint(checkpoint.id)),
                    ]
                    .align_y(Alignment::Center),
                )
            });
        let checkpoints = container(
            column![
                style::heading(format!("Checkpoints of {}", self.session.project().title)),
                row![
                    text_input("Checkpoint name", &self.checkpoint_name)
                        .on_input(Message::CheckpointName)
                        .on_submit(Message::SaveCheckpoint)
                        .padding(8)
                        .width(320),
                    button(text("Save checkpoint").size(13))
                        .style(style::ghost)
                        .on_press(Message::SaveCheckpoint),
                ]
                .spacing(8),
                saved,
            ]
            .spacing(10),
        )
        .padding([12, 14])
        .style(style::card);
        let cuts = self.cuts_view();
        let page = column![
            column![
                text("Projects").size(22).font(style::BOLD),
                style::label(format!("Saved in {}", store::root().display())),
            ]
            .spacing(2),
            row![
                text_input("New project title", &self.new_title)
                    .on_input(Message::NewTitle)
                    .on_submit(Message::CreateProject)
                    .padding(8)
                    .width(320),
                button(text("Create project").size(13))
                    .style(style::primary)
                    .on_press(Message::CreateProject),
            ]
            .spacing(8),
            cuts,
            checkpoints,
            list,
        ]
        .spacing(18)
        .max_width(760);
        scrollable(container(page).padding(28).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }
}

/// Which control's curve is shown, and turning that curve off or removing it.
fn curve_tools<'a>(
    mut tools: iced::widget::Row<'a, Message>,
    track: &cueframe_core::Track,
    clip: &Clip,
    parameter: Parameter,
) -> iced::widget::Row<'a, Message> {
    let target = ClipRef {
        track: track.id,
        clip: clip.id,
    };
    for &option in track.parameters() {
        let mark = match (clip.automates(option), clip.bypassed.contains(&option)) {
            (true, true) => " ○",
            (true, false) => " •",
            _ => "",
        };
        let label = format!("{option}{mark}");
        tools = tools.push(
            button(text(label).size(12))
                .padding([5, 9])
                .style(style::nav(option == parameter))
                .on_press(Message::Automate(option)),
        );
    }
    if clip.automates(parameter) {
        let off = clip.bypassed.contains(&parameter);
        tools = tools.push(
            button(text(if off { "Bypassed" } else { "Bypass curve" }).size(12))
                .style(style::chip(off))
                .on_press(Message::ClipCommand(Command::AutomationBypass {
                    track: track.id,
                    clip: clip.id,
                    parameter,
                    bypassed: !off,
                })),
        );
        tools = tools.push(
            button(text("Reset curve").size(12))
                .style(style::ghost)
                .on_press(Message::Timeline(Gesture::Gain(target, Vec::new(), None))),
        );
    }
    tools
}

fn audio_strip<'a>(
    track: &cueframe_core::Track,
    clip: &'a Clip,
    drawing: Option<Parameter>,
    point_tools: Option<(Element<'a, Message>, Element<'a, Message>)>,
    clip_open: bool,
    mixing: bool,
) -> Element<'a, Message> {
    let mut tools = row![].spacing(10).align_y(Alignment::Center);
    let active = drawing.is_some();
    tools = tools.push(
        button(
            row![
                Icon::Curve.view(if active {
                    style::BACKGROUND
                } else {
                    timeline::CURVE
                }),
                text(if active { "Done" } else { "Automation" })
                    .size(12)
                    .font(style::BOLD)
            ]
            .align_y(Alignment::Center)
            .spacing(7),
        )
        .padding([6, 10])
        .style(style::switch(active, timeline::CURVE))
        .on_press(Message::Act(palette::Act::Automation)),
    );
    let (pencil, fields) = point_tools.unzip();
    tools = tools.extend(pencil);
    if let Some(parameter) = drawing {
        tools = curve_tools(tools, track, clip, parameter);
        tools = tools.extend(fields);
    } else {
        tools = tools
            .push(
                row![
                    style::label("Gain"),
                    slider(-24.0..=12.0, clip.gain_db, |value| Message::Adjust(
                        Adjust::ClipGain(value)
                    ))
                    .width(96)
                    .default(0.0_f32)
                    .step(0.5_f32)
                    .on_release(Message::AdjustDone),
                    text(format!("{:+.1} dB", clip.gain_db)).size(12).width(55)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .push(
                row![
                    style::label("Speed"),
                    speed_slider(clip).width(92),
                    text(format!("{:.2}×", clip.speed)).size(12).width(42)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .push(
                button(text("Clip").size(12))
                    .style(style::nav(clip_open))
                    .on_press(Message::ShowClip(!clip_open)),
            )
            .push(
                button(
                    row![Icon::Mixer.view(style::MUTED), text("Track mix").size(12)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .style(style::nav(mixing))
                .on_press(Message::TrackEditor((!mixing).then_some(track.id))),
            );
    }
    container(tools.wrap().vertical_spacing(4))
        .padding([5, 12])
        .width(Length::Fill)
        .style(style::panel)
        .into()
}

fn speed_slider(clip: &Clip) -> iced::widget::Slider<'_, f64, Message> {
    slider(0.25..=4.0, clip.speed, |value| {
        Message::Adjust(Adjust::Speed((value * 20.0).round() / 20.0))
    })
    .default(1.0)
    .step(0.05)
    .on_release(Message::AdjustDone)
}

/// How fast the clip plays: common speeds in one click, or any speed from 0.25× to 4×. Linked
/// clips follow, so picture and sound stay together.
fn speed_row(track: Uuid, clip: &Clip) -> Element<'_, Message> {
    let mut quick = row![].spacing(4);
    for speed in [0.5, 1.0, 1.5, 2.0] {
        quick = quick.push(
            button(text(format!("{speed}×")).size(11))
                .padding([2, 8])
                .style(style::chip((clip.speed - speed).abs() < 1e-9))
                .on_press_maybe(((clip.speed - speed).abs() >= 1e-9).then_some(
                    Message::ClipCommand(Command::ClipSpeed {
                        track,
                        clip: clip.id,
                        speed,
                    }),
                )),
        );
    }
    column![
        setting(
            "Speed",
            format!("{:.2}×", clip.speed),
            speed_slider(clip).into(),
        ),
        quick,
    ]
    .spacing(6)
    .into()
}

/// Each hidden area of a picture clip, to move from the playhead on or remove.
fn hidden_rows(track: Uuid, clip: &Clip, tool: Option<FocusTool>) -> Element<'_, Message> {
    let mut panel = column![].spacing(8);
    for index in 0..clip.masks.len() {
        let mut rest = clip.masks.clone();
        rest.remove(index);
        let moving = tool == Some(FocusTool::Track(index));
        panel = panel.push(
            row![
                text(format!("Hidden area {}", index + 1))
                    .size(12)
                    .width(Length::Fill),
                button(text("Move here…").size(11))
                    .padding([2, 8])
                    .style(style::chip(moving))
                    .on_press(Message::FocusTool(
                        (!moving).then_some(FocusTool::Track(index))
                    )),
                button(text("Remove").size(11))
                    .padding([2, 8])
                    .style(style::ghost)
                    .on_press(Message::ClipCommand(Command::SetMasks {
                        track,
                        clip: clip.id,
                        masks: rest,
                    })),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    panel.into()
}

/// Whether a focus drawn on the preview zooms in or only dims around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusTool {
    Zoom,
    Highlight,
    /// Hide what the box covers for the whole clip.
    Redact,
    /// Move hidden area `n` to the box from the playhead on.
    Track(usize),
}

/// A picture clip's camera: draw a zoom or highlight on the preview, see each one, go to it,
/// remove it or reset to the full frame. Their timing is dragged on the clip in the timeline.
fn camera_panel(track: Uuid, clip: &Clip, tool: Option<FocusTool>) -> Element<'_, Message> {
    let pick = |name: &'static str, which: FocusTool| {
        let active = tool == Some(which);
        button(text(name).size(11))
            .padding([2, 8])
            .style(style::chip(active))
            .on_press(Message::FocusTool((!active).then_some(which)))
    };
    let set = move |moves: Vec<cueframe_core::camera::Move>| {
        Message::ClipCommand(Command::SetCamera {
            track,
            clip: clip.id,
            moves,
        })
    };
    let mut panel = column![
        row![
            text("Camera")
                .size(12)
                .color(style::MUTED)
                .width(Length::Fill),
            button(text("Reset").size(11))
                .padding([2, 8])
                .style(style::ghost)
                .on_press_maybe((!clip.camera.is_empty()).then(|| set(Vec::new()))),
        ]
        .align_y(Alignment::Center),
        row![
            pick("Zoom to…", FocusTool::Zoom),
            pick("Highlight…", FocusTool::Highlight),
            pick("Hide…", FocusTool::Redact),
        ]
        .spacing(4),
        button(text("Suggest from clicks").size(11))
            .padding([2, 8])
            .style(style::ghost)
            .on_press(Message::SuggestCamera(track, clip.id)),
    ]
    .spacing(8);
    match tool {
        Some(FocusTool::Zoom | FocusTool::Highlight) => {
            panel = panel.push(style::label(
                "Drag a box on the preview. It starts at the playhead and returns after 3 s.",
            ));
        }
        Some(FocusTool::Redact) => {
            panel = panel.push(style::label(
                "Drag a box over what to hide. It stays hidden for the whole clip, in preview, export and agents' frames.",
            ));
        }
        Some(FocusTool::Track(_)) => {
            panel = panel.push(style::label(
                "Drag the box where the hidden area is now. It glides there from its last position.",
            ));
        }
        None => {}
    }
    panel = panel.push(hidden_rows(track, clip, tool));
    for (index, item) in clip.camera.iter().enumerate() {
        let kind = if item.zoom > 1.0 { "Zoom" } else { "Highlight" };
        let (from, to) = (
            clip.timeline_at(item.start_us),
            clip.timeline_at(item.end_us),
        );
        let mut rest = clip.camera.clone();
        rest.remove(index);
        panel = panel.push(
            row![
                text(format!(
                    "{kind} {} – {}",
                    style::time(from),
                    style::time(to)
                ))
                .size(12)
                .width(Length::Fill),
                button(text("Go").size(11))
                    .padding([2, 8])
                    .style(style::ghost)
                    .on_press(Message::Seek(from.max(clip.start_us))),
                button(text("Remove").size(11))
                    .padding([2, 8])
                    .style(style::ghost)
                    .on_press(set(rest)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
    }
    if !clip.camera.is_empty() {
        panel = panel.push(style::label(
            "Drag a move's ends on the clip in the timeline to change when it zooms in and returns.",
        ));
    }
    panel.into()
}

/// A crop slider's name, value and how it changes the picture.
type CropEdge = (
    &'static str,
    f64,
    fn(cueframe_core::Picture, f64) -> cueframe_core::Picture,
);

/// Where a picture clip sits: drag it or its corner in the preview, or set it exactly here.
fn picture_panel(clip: &Clip) -> Element<'_, Message> {
    use cueframe_core::{Crop, Picture};
    let picture = clip.picture;
    let line = |name: &'static str,
                value: f64,
                range: std::ops::RangeInclusive<f64>,
                shown: String,
                set: fn(Picture, f64) -> Picture| {
        setting(
            name,
            shown,
            slider(range, value, move |v| {
                Message::Adjust(Adjust::Picture(set(picture, (v * 100.0).round() / 100.0)))
            })
            .step(0.01)
            .on_release(Message::AdjustDone)
            .into(),
        )
    };
    let percent = |v: f64| format!("{:.0}%", v * 100.0);
    let crop = picture.crop;
    let mut panel = column![
        row![
            text("Picture")
                .size(12)
                .color(style::MUTED)
                .width(Length::Fill),
            button(text("Reset").size(11))
                .padding([2, 8])
                .style(style::ghost)
                .on_press_maybe(
                    (!picture.is_default())
                        .then_some(Message::Adjust(Adjust::Picture(Picture::default())))
                ),
        ]
        .align_y(Alignment::Center),
        style::label("Drag the picture or its corner in the preview."),
        line(
            "Size",
            picture.scale,
            0.1..=4.0,
            percent(picture.scale),
            |p, v| { Picture { scale: v, ..p } }
        ),
        line(
            "Left – right",
            picture.x,
            -1.0..=1.0,
            percent(picture.x),
            |p, v| { Picture { x: v, ..p } }
        ),
        line(
            "Up – down",
            picture.y,
            -1.0..=1.0,
            percent(picture.y),
            |p, v| { Picture { y: v, ..p } }
        ),
    ]
    .spacing(10);
    let edges: [CropEdge; 4] = [
        ("Crop left", crop.left, |p, v| Picture {
            crop: Crop {
                left: v.min(0.9 - p.crop.right),
                ..p.crop
            },
            ..p
        }),
        ("Crop right", crop.right, |p, v| Picture {
            crop: Crop {
                right: v.min(0.9 - p.crop.left),
                ..p.crop
            },
            ..p
        }),
        ("Crop top", crop.top, |p, v| Picture {
            crop: Crop {
                top: v.min(0.9 - p.crop.bottom),
                ..p.crop
            },
            ..p
        }),
        ("Crop bottom", crop.bottom, |p, v| Picture {
            crop: Crop {
                bottom: v.min(0.9 - p.crop.top),
                ..p.crop
            },
            ..p
        }),
    ];
    for (name, value, set) in edges {
        panel = panel.push(line(name, value, 0.0..=0.9, percent(value), set));
    }
    panel.into()
}

/// Fitting the scene's footage to its narration: what it would do, or why it cannot.
fn fit_view(project: &Project, scene: Uuid) -> Element<'static, Message> {
    let (line, fits) = match project.plan_fit(scene) {
        Ok(plan) => (plan.describe(), true),
        Err(why) => (why.to_string(), false),
    };
    column![
        text("Fit footage to narration")
            .size(12)
            .color(style::MUTED),
        style::label(line),
        button(text("Preview fit").size(12))
            .style(style::ghost)
            .on_press_maybe(fits.then_some(Message::FitScene(scene))),
    ]
    .spacing(4)
    .into()
}

/// How a scene is entered: a cut, a dissolve or a fade through black, how long, and whether
/// sound meeting the boundary fades too.
fn transition_view(
    scene: &cueframe_core::Scene,
    edit: impl Fn(Command) -> Message,
) -> Element<'static, Message> {
    use cueframe_core::transition::{Kind, Transition};
    let current = scene.transition;
    let set = |transition| {
        edit(Command::SceneTransition {
            scene: scene.id,
            transition,
        })
    };
    let chip = |name: &'static str, on: bool, message| {
        button(text(name).size(11))
            .padding([2, 8])
            .style(style::chip(on))
            .on_press(message)
    };
    let mut kinds = row![chip("Cut", current.is_none(), set(None))].spacing(4);
    for kind in Kind::ALL {
        let next = Transition {
            kind,
            ..current.unwrap_or(Transition {
                kind,
                duration_us: 500_000,
                audio: true,
            })
        };
        kinds = kinds.push(chip(
            kind.name(),
            current.is_some_and(|t| t.kind == kind),
            set(Some(next)),
        ));
    }
    let mut part = column![
        text("Enter with").size(12).color(style::MUTED),
        row![kinds].wrap()
    ]
    .spacing(6);
    if let Some(transition) = current {
        let mut lengths = row![].spacing(4);
        for (name, us) in [("0.25 s", 250_000), ("0.5 s", 500_000), ("1 s", 1_000_000)] {
            lengths = lengths.push(chip(
                name,
                transition.duration_us == us,
                set(Some(Transition {
                    duration_us: us,
                    ..transition
                })),
            ));
        }
        lengths = lengths.push(chip(
            "Fade sound",
            transition.audio,
            set(Some(Transition {
                audio: !transition.audio,
                ..transition
            })),
        ));
        part = part.push(lengths);
        part = part.push(style::label(
            "Centred on the scene's start; short scenes shorten it.",
        ));
    }
    part.into()
}

/// Where window capture stands.
#[derive(Default)]
enum Capture {
    #[default]
    Idle,
    Listing,
    Choosing(Vec<capture::Window>),
    Counting {
        window: capture::Window,
        left: u8,
    },
    Recording {
        label: String,
        stopper: Option<std::process::ChildStdin>,
    },
    Stopping,
}

/// Steps of a window capture.
#[derive(Clone, Debug)]
enum Capturing {
    List,
    Listed(Result<Vec<capture::Window>, String>),
    Choose(capture::Window),
    Tick,
    Stop,
    Cancel,
    Done(Result<capture::Recorded, String>),
}

/// Changes to the project's look and the saved styles.
#[derive(Clone, Debug)]
enum BrandEdit {
    FontTyped(String),
    Font,
    Background([u8; 3]),
    Motion(cueframe_core::camera::Motion),
    StyleName(String),
    Save,
    /// Opens a draft with a saved style applied, for review.
    Preview(usize),
}

/// A music track's dip under audible dialogue.
fn ducking(track: &cueframe_core::Track) -> Element<'_, Message> {
    let depths = [
        ("Off", None),
        ("−6 dB", Some(-6.0)),
        ("−12 dB", Some(-12.0)),
        ("−18 dB", Some(-18.0)),
    ];
    let chips = depths
        .into_iter()
        .fold(row![].spacing(4), |r, (name, depth)| {
            r.push(
                button(text(name).size(11))
                    .padding([2, 8])
                    .style(style::chip(track.duck_db == depth))
                    .on_press(Message::TrackDucking(track.id, depth)),
            )
        });
    column![
        text("Duck under dialogue").size(12).color(style::MUTED),
        chips
    ]
    .spacing(6)
    .into()
}

fn sound_presets(track: &cueframe_core::Track) -> Element<'_, Message> {
    use cueframe_core::{Effects, Preset};
    let id = track.id;
    let plain = if matches!(track.kind, TrackKind::Music) {
        "No effects"
    } else {
        "Custom"
    };
    let current = track.effects.as_ref().map(|e| e.preset);
    let mut choices = row![
        button(text(plain).size(12))
            .padding([5, 9])
            .style(style::nav(current.is_none()))
            .on_press(Message::TrackEffects(id, None))
    ]
    .spacing(4);
    for preset in Preset::ALL {
        if current != Some(preset)
            && (preset == Preset::MusicBed) != (track.kind == TrackKind::Music)
        {
            continue;
        }
        let mut effects = track
            .effects
            .clone()
            .unwrap_or_else(|| Effects::new(preset));
        if effects.preset != preset {
            effects.devices = cueframe_core::devices::Devices::default();
        }
        effects.preset = preset;
        choices = choices.push(
            button(text(preset.name()).size(12))
                .padding([5, 9])
                .style(style::nav(current == Some(preset)))
                .on_press(Message::TrackEffects(id, Some(effects))),
        );
    }
    container(choices.wrap().vertical_spacing(4))
        .padding(3)
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(style::PANEL.into()),
            border: Border::default().rounded(6),
            ..Default::default()
        })
        .into()
}

fn setting<'a>(
    name: &'a str,
    value: String,
    control: Element<'a, Message>,
) -> Element<'a, Message> {
    column![
        row![
            text(name).size(12).color(style::MUTED).width(Length::Fill),
            text(value).size(12)
        ],
        control
    ]
    .spacing(6)
    .into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_decodes_at_its_full_size() {
        let (rgba, size) = iced::window::icon::from_file_data(super::ICON, None)
            .unwrap()
            .into_raw();
        assert_eq!(size, iced::Size::new(256, 256));
        // Opaque in the middle of the tile, clear in the corner outside it.
        let at = |x: usize, y: usize| rgba[(y * 256 + x) * 4 + 3];
        assert_eq!((at(128, 128), at(0, 0)), (255, 0));
    }
}

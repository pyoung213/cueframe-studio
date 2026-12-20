//! One delivery, decided before it starts: a copy of the project and every choice about it, so
//! the summary a person reads, the picture, the sound and the captions all come from the same
//! values, and a retry needs nothing typed again.

use crate::{delivery::Scope, jobs::Progress, mixer, render, video::VideoInfo};
use cueframe_core::{AssetKind, Micros, Project, TrackKind, captions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// `WebM` with VP9 picture and Opus sound.
    #[default]
    Video,
    Mp4,
    /// 32-bit float WAV.
    Sound,
    Captions(Text),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Text {
    #[default]
    Srt,
    Vtt,
}

impl Text {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Srt => "srt",
            Self::Vtt => "vtt",
        }
    }

    fn write(self, cues: &[captions::Cue]) -> String {
        match self {
            Self::Srt => captions::srt(cues),
            Self::Vtt => captions::vtt(cues),
        }
    }
}

impl Format {
    pub fn video(self) -> bool {
        matches!(self, Self::Video | Self::Mp4)
    }
    pub const ALL: [Self; 5] = [
        Self::Mp4,
        Self::Video,
        Self::Sound,
        Self::Captions(Text::Srt),
        Self::Captions(Text::Vtt),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Video => "Video · WebM",
            Self::Mp4 => "Video · MP4",
            Self::Sound => "Sound · WAV",
            Self::Captions(Text::Srt) => "Captions · SRT",
            Self::Captions(Text::Vtt) => "Captions · WebVTT",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Video => "webm",
            Self::Mp4 => "mp4",
            Self::Sound => "wav",
            Self::Captions(text) => text.extension(),
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Self::Video => "WebM, VP9 and Opus",
            Self::Mp4 => "MP4, H.264 and AAC",
            Self::Sound => "WAV, 48 kHz stereo, 32-bit float",
            Self::Captions(Text::Srt) => "SubRip captions",
            Self::Captions(Text::Vtt) => "WebVTT captions",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Captions {
    #[default]
    Off,
    /// Drawn into the picture.
    Burned,
    /// In a file of their own beside the export.
    Beside(Text),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices {
    pub format: Format,
    /// Only the marked stretch.
    pub marked: bool,
    pub half: bool,
    pub fps: u32,
    pub scope: Scope,
    pub captions: Captions,
}

impl Choices {
    /// What a project most likely wants: its picture if it has one, with its caption setting.
    pub fn usual(project: &Project) -> Self {
        let mut lanes = project.tracks.iter();
        let picture = lanes.any(|t| t.kind == TrackKind::Video && !t.clips.is_empty());
        let format = if picture {
            Format::Video
        } else {
            Format::Sound
        };
        let captions = if picture && project.caption_style.burn_in {
            Captions::Burned
        } else {
            Captions::Off
        };
        Self {
            format,
            marked: false,
            half: false,
            fps: 30,
            scope: Scope::Mix,
            captions,
        }
    }

    pub fn size(&self, project: &Project) -> (u32, u32) {
        let (width, height) = project.aspect.canvas();
        if self.half {
            (width * 2 / 3, height * 2 / 3)
        } else {
            (width, height)
        }
    }
}

/// Cues that show in a stretch, timed from its start and cut to it.
fn cues_in(project: &Project, (from, to): (Micros, Micros)) -> Vec<captions::Cue> {
    let cues = project.captions().0.into_iter();
    cues.filter(|cue| cue.start_us < to && cue.end_us > from)
        .map(|cue| captions::Cue {
            start_us: cue.start_us.max(from) - from,
            end_us: cue.end_us.min(to) - from,
            ..cue
        })
        .collect()
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Plan({})", self.summary())
    }
}

pub struct Plan {
    project: Project,
    dir: PathBuf,
    videos: HashMap<Uuid, Arc<VideoInfo>>,
    audio: mixer::Audio,
    choices: Choices,
    range: (Micros, Micros),
    cues: Vec<captions::Cue>,
}

impl Plan {
    /// Copies what the delivery needs, so later edits can't reach it.
    pub fn new(
        project: &Project,
        dir: &Path,
        (videos, audio): (&HashMap<Uuid, Arc<VideoInfo>>, &mixer::Audio),
        mut choices: Choices,
        marks: Option<(Micros, Micros)>,
    ) -> Self {
        let mut project = project.clone();
        let end = project.duration_us();
        let range = marks
            .filter(|_| choices.marked)
            .map_or((0, end), |(a, b)| (a.min(end), b.min(end)));
        match (choices.format, choices.captions) {
            (Format::Captions(_), _) | (Format::Sound, Captions::Burned) => {
                choices.captions = Captions::Off;
            }
            _ => {}
        }
        project.caption_style.burn_in = choices.captions == Captions::Burned;
        Self {
            cues: cues_in(&project, range),
            project,
            dir: dir.to_path_buf(),
            videos: videos.clone(),
            audio: audio.clone(),
            choices,
            range,
        }
    }

    pub fn format(&self) -> Format {
        self.choices.format
    }

    pub fn range(&self) -> (Micros, Micros) {
        self.range
    }

    pub fn title(&self) -> &str {
        &self.project.title
    }

    /// The project folder and cut this came from.
    pub fn home(&self) -> (&Path, Uuid) {
        (&self.dir, self.project.id)
    }

    /// Whether this came from the project in `dir`, so its news is told as that project's own.
    pub fn is_from(&self, dir: &Path, project: Uuid) -> bool {
        self.dir == dir && self.project.id == project
    }

    /// The same delivery without its picture, for when no video encoder is at hand.
    pub fn sound_only(&self) -> Self {
        let choices = Choices {
            format: Format::Sound,
            ..self.choices
        };
        let media = (&self.videos, &self.audio);
        Self::new(&self.project, &self.dir, media, choices, Some(self.range))
    }

    /// What to call the file until someone says otherwise.
    pub fn file_name(&self) -> String {
        let title = self.project.title.replace(['/', '\\', ':'], "-");
        let part = if self.choices.marked { " excerpt" } else { "" };
        format!("{title}{part}.{}", self.choices.format.extension())
    }

    /// The first media this part needs that isn't in memory yet.
    pub fn unread(&self) -> Option<(Uuid, &str)> {
        if matches!(self.choices.format, Format::Captions(_)) {
            return None;
        }
        let solo = self.choices.scope.track();
        let lanes = self.project.tracks.iter().filter(|track| {
            if track.kind.media() == cueframe_core::Media::Audio {
                !track.muted && solo.is_none_or(|id| id == track.id)
            } else {
                self.choices.format.video()
            }
        });
        let (from, to) = self.range;
        lanes
            .flat_map(|track| &track.clips)
            .filter(|clip| clip.start_us < to && clip.end_us() > from)
            .filter_map(|clip| self.project.asset(clip.asset_id))
            .find(|asset| match asset.kind {
                AssetKind::Audio => !self.audio.contains_key(&asset.id),
                AssetKind::Video => !self.videos.contains_key(&asset.id),
                AssetKind::Image => false,
            })
            .map(|asset| (asset.id, asset.name.as_str()))
    }

    /// Why this can't be delivered, before anything is written.
    pub fn blocker(&self) -> Option<String> {
        if self.range.1 <= self.range.0 {
            return Some("There is nothing to export in that part.".into());
        }
        let text = matches!(self.choices.format, Format::Captions(_));
        if self.cues.is_empty() && (text || matches!(self.choices.captions, Captions::Beside(_))) {
            return Some(
                "No captions in this part. Time the words of its narration or recordings first."
                    .into(),
            );
        }
        if text {
            return None;
        }
        self.choices.scope.validate(&self.project).err()
    }

    /// The exact size of a WAV. `WebM` is encoded to a quality, so its size isn't known before.
    pub fn bytes(&self) -> Option<u64> {
        let frames = mixer::to_frames(self.range.1) - mixer::to_frames(self.range.0);
        (self.choices.format == Format::Sound).then_some(44 + frames * 8)
    }

    /// The whole delivery in a line.
    pub fn summary(&self) -> String {
        let Choices { format, scope, .. } = self.choices;
        let (from, to) = self.range;
        let mut parts = vec![format.about().to_owned()];
        if format.video() {
            let (width, height) = self.choices.size(&self.project);
            parts.push(format!("{width}×{height}, {} fps", self.choices.fps));
        }
        parts.push(crate::style::time(to - from));
        if !matches!(format, Format::Captions(_)) {
            let lane = scope.track().and_then(|id| self.project.track(id).ok());
            parts.push(lane.map_or("full mix".into(), |lane| format!("{} only", lane.name)));
        }
        parts.push(match self.choices.captions {
            _ if matches!(format, Format::Captions(_)) => format!("{} captions", self.cues.len()),
            Captions::Off => "no captions".into(),
            Captions::Burned => format!("{} captions in the picture", self.cues.len()),
            Captions::Beside(text) => format!(
                "{} captions beside it (.{})",
                self.cues.len(),
                text.extension()
            ),
        });
        if let Some(bytes) = self.bytes() {
            parts.push(size(bytes));
        }
        parts.join(" · ")
    }

    /// The captions file that goes with an export at `path`.
    pub fn beside(&self, path: &Path) -> Option<PathBuf> {
        match self.choices.captions {
            Captions::Beside(text) => Some(path.with_extension(text.extension())),
            _ => None,
        }
    }

    /// Makes the file. Each one is written under another name and put in place when complete,
    /// so a cancel or a failure leaves what was there.
    pub fn write(&self, path: &Path, progress: &Progress) -> Result<(), String> {
        if let Some(reason) = self.blocker() {
            return Err(reason);
        }
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("mp4"))
            && self.format() != Format::Mp4
        {
            return Err("Select MP4 before writing an MP4 file.".into());
        }
        let scope = self.choices.scope.track();
        match self.choices.format {
            Format::Video | Format::Mp4 => render::export_video(
                &self.project,
                &self.dir,
                &self.videos,
                &self.audio,
                path,
                &render::Settings {
                    profile: if self.choices.format == Format::Mp4 {
                        render::Profile::Mp4
                    } else {
                        render::Profile::WebM
                    },
                    size: self.choices.size(&self.project),
                    rate: (self.choices.fps, 1),
                    solo: scope,
                    range: Some(self.range),
                },
                progress,
            )?,
            Format::Sound => mixer::export(
                &self.project,
                &self.audio,
                path,
                scope,
                self.range,
                progress,
            )?,
            Format::Captions(text) => {
                render::write_whole(path, text.write(&self.cues).as_bytes())?;
            }
        }
        if let (Captions::Beside(text), Some(file)) = (self.choices.captions, self.beside(path)) {
            render::write_whole(&file, text.write(&self.cues).as_bytes()).map_err(|e| {
                format!(
                    "{} was saved, but not its captions. {e}",
                    self.choices.format.name()
                )
            })?;
        }
        Ok(())
    }
}

pub fn size(bytes: u64) -> String {
    let megabytes = bytes as f64 / 1e6;
    if megabytes < 1.0 {
        format!("{:.0} kB", bytes as f64 / 1e3)
    } else {
        format!("{megabytes:.1} MB")
    }
}

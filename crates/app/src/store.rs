//! Where projects live: one folder per project with `project.json` and a `media` folder of
//! copied-in files that never change. Saves write a temporary file and rename it over the old
//! one, so a crash leaves the previous save intact. Files from a newer build are refused on
//! open and so never rewritten.

use crate::media::{self, Pcm};
use cueframe_core::chains::SavedChain;
use cueframe_core::{Asset, AssetKind, Project};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;

const PROJECT_FILE: &str = "project.json";
const AUDIO: [&str; 8] = ["wav", "mp3", "flac", "ogg", "m4a", "aac", "mp4", "mov"];
const IMAGES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
/// Containers probed for a picture first. mp4 and mov holding only sound import as audio.
const VIDEO: [&str; 6] = ["mp4", "mov", "m4v", "webm", "mkv", "avi"];

pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("CUEFRAME_PROJECTS") {
        return PathBuf::from(dir);
    }
    if cfg!(test) {
        // Tests must never touch the person's own projects or preferences.
        return std::env::temp_dir().join(format!("cueframe-tests-{}", std::process::id()));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Movies").join("Cueframe Studio")
}

/// Where a window recording's cursor and click events live: beside its media file.
fn events_file(dir: &Path, asset: &Asset) -> PathBuf {
    media_dir(dir).join(format!("{}.events.json", asset.file))
}

/// Copies a recording's events file in beside `asset`'s media, after checking it reads.
pub fn attach_events(dir: &Path, asset: &Asset, events: &Path) -> Result<(), String> {
    let bytes =
        std::fs::read(events).map_err(|e| format!("Could not read the capture events: {e}"))?;
    cueframe_core::capture::CaptureEvents::from_json(&bytes).map_err(|e| e.to_string())?;
    std::fs::write(events_file(dir, asset), bytes)
        .map_err(|e| format!("Could not save the capture events: {e}"))
}

/// The cursor and click events recorded with `asset`, if it was captured with them.
pub fn capture_events(
    dir: &Path,
    asset: &Asset,
) -> Result<Option<cueframe_core::capture::CaptureEvents>, String> {
    match std::fs::read(events_file(dir, asset)) {
        Ok(bytes) => cueframe_core::capture::CaptureEvents::from_json(&bytes)
            .map(Some)
            .map_err(|e| e.to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read the capture events: {error}")),
    }
}

pub fn media_dir(dir: &Path) -> PathBuf {
    dir.join("media")
}

pub fn exports_dir(dir: &Path) -> PathBuf {
    dir.join("exports")
}

pub fn media_path(dir: &Path, asset: &Asset) -> PathBuf {
    media_dir(dir).join(&asset.file)
}

pub fn accepted_extensions() -> Vec<&'static str> {
    let mut all: Vec<_> = AUDIO.iter().chain(&IMAGES).chain(&VIDEO).copied().collect();
    all.sort_unstable();
    all.dedup();
    all
}

fn folder_name(title: &str, id: Uuid) -> String {
    let slug: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let short = &id.simple().to_string()[..8];
    if slug.is_empty() {
        format!("project-{short}")
    } else {
        format!("{slug}-{short}")
    }
}

pub fn create(title: &str) -> Result<(PathBuf, Project), String> {
    let project = Project::new(title);
    let dir = root().join(folder_name(title, project.id));
    std::fs::create_dir_all(media_dir(&dir))
        .map_err(|e| format!("Could not create the project: {e}"))?;
    save(&dir, &project)?;
    Ok((dir, project))
}

/// Saved brand styles, shared by every project: `<projects folder>/styles/<name>.json`.
fn styles_dir() -> PathBuf {
    root().join("styles")
}

/// Saves `style` under its name, replacing a style of the same name.
pub fn save_style(style: &cueframe_core::brand::BrandStyle) -> Result<(), String> {
    save_style_in(&styles_dir(), style)
}

fn save_style_in(dir: &Path, style: &cueframe_core::brand::BrandStyle) -> Result<(), String> {
    style.validate().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the style: {e}"))?;
    let slug = folder_name(&style.name, Uuid::nil());
    let file = dir.join(format!("{}.json", slug.trim_end_matches("-00000000")));
    let bytes = serde_json::to_vec_pretty(style).map_err(|e| e.to_string())?;
    std::fs::write(file, bytes).map_err(|e| format!("Could not save the style: {e}"))
}

/// Every saved style that reads, by name.
pub fn styles() -> Vec<cueframe_core::brand::BrandStyle> {
    styles_in(&styles_dir())
}

fn styles_in(dir: &Path) -> Vec<cueframe_core::brand::BrandStyle> {
    let mut found: Vec<cueframe_core::brand::BrandStyle> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok())
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Saved effect chains, shared by every project: `<projects folder>/chains/<id>.json`.
fn chains_dir() -> PathBuf {
    root().join("chains")
}

/// A file in the chains folder: the chain, or why it can't be used.
pub struct ChainFile {
    pub file: PathBuf,
    pub chain: Result<SavedChain, String>,
}

pub fn read_chain(file: &Path) -> Result<SavedChain, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("Could not read the chain: {e}."))?;
    SavedChain::from_json(&bytes)
}

/// Every saved chain by name, then the files that can't be used.
pub fn chains() -> Vec<ChainFile> {
    chains_in(&chains_dir())
}

fn chains_in(dir: &Path) -> Vec<ChainFile> {
    let mut found: Vec<ChainFile> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|e| e == "json"))
        .map(|file| ChainFile {
            chain: read_chain(&file),
            file,
        })
        .collect();
    found.sort_by_key(|saved| {
        let name = saved.chain.as_ref().ok().map(|c| c.name.to_lowercase());
        (name.is_none(), name, saved.file.clone())
    });
    found
}

pub fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Saves a chain under a name no other chain has. `over` is the chain's own file when it is
/// being renamed.
pub fn save_chain(chain: &SavedChain, over: Option<&Path>) -> Result<(), String> {
    save_chain_in(&chains_dir(), chain, over)
}

fn save_chain_in(dir: &Path, chain: &SavedChain, over: Option<&Path>) -> Result<(), String> {
    chain.validate().map_err(|e| e.to_string())?;
    let taken = chains_in(dir).into_iter().any(|saved| {
        Some(saved.file.as_path()) != over
            && saved.chain.is_ok_and(|c| same_name(&c.name, &chain.name))
    });
    if taken {
        return Err(format!(
            "There is already a chain named “{}”. Choose another name.",
            chain.name
        ));
    }
    let failed = |e: std::io::Error| format!("Could not save the chain: {e}");
    std::fs::create_dir_all(dir).map_err(failed)?;
    let file = over.map_or_else(
        || dir.join(format!("{}.json", Uuid::new_v4().simple())),
        Path::to_path_buf,
    );
    let json = serde_json::to_vec_pretty(chain).map_err(|e| e.to_string())?;
    let temp = file.with_extension("json.tmp");
    std::fs::write(&temp, json)
        .and_then(|()| std::fs::rename(&temp, &file))
        .map_err(failed)
}

/// Takes a chain off the list. Projects that used it keep their own copy of its settings.
pub fn remove_chain(file: &Path) -> Result<(), String> {
    std::fs::remove_file(file).map_err(|e| format!("Could not remove the chain: {e}"))
}

/// Alternate cuts live beside the main cut in `cuts/<id>.json` and share its `media` folder.
const CUTS: &str = "cuts";

fn cut_file(dir: &Path, id: Uuid) -> PathBuf {
    dir.join(CUTS).join(format!("{id}.json"))
}

/// The file a project is saved in: its alternate cut's file if it is one, else the main one.
fn project_file(dir: &Path, id: Uuid) -> PathBuf {
    let cut = cut_file(dir, id);
    if cut.is_file() {
        cut
    } else {
        dir.join(PROJECT_FILE)
    }
}

/// The schema a project file says it has, from its first bytes: it is always written first.
fn schema_of(file: &Path) -> Option<u32> {
    use std::io::Read;
    let mut start = Vec::new();
    let file = std::fs::File::open(file).ok()?;
    file.take(200).read_to_end(&mut start).ok()?;
    let start = String::from_utf8_lossy(&start);
    let after = start.split_once("\"schema_version\"")?.1;
    let digits = after.trim_start_matches([':', ' ']);
    digits
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Whether a project file was saved by a newer Studio than this one.
pub fn is_newer(file: &Path) -> bool {
    schema_of(file).is_some_and(|schema| schema > cueframe_core::SCHEMA_VERSION)
}

/// Puts a project in its file in one step. A file that is locked or from a newer Studio is
/// refused, since replacing it would not need its permission.
pub fn write_project(path: &Path, project: &Project) -> Result<Vec<u8>, String> {
    if is_newer(path) {
        return Err("Could not save: a newer Cueframe Studio saved this project".into());
    }
    if std::fs::metadata(path).is_ok_and(|file| file.permissions().readonly()) {
        return Err("Could not save: the project file is locked".into());
    }
    let bytes = project.to_json().map_err(|e| e.to_string())?;
    let temp = path.with_extension("json.tmp");
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    };
    write().map_err(|e| format!("Could not save: {e}"))?;
    Ok(bytes)
}

pub fn save(dir: &Path, project: &Project) -> Result<(), String> {
    let file = project_file(dir, project.id);
    let bytes = write_project(&file, project)?;
    crate::recovery::keep(dir, &file, &bytes);
    remember(dir, project.id);
    Ok(())
}

/// The project's main cut.
pub fn open(dir: &Path) -> Result<Project, String> {
    if let Some(Ok(cut)) = active_cut(dir).map(|id| open_cut(dir, id)) {
        return Ok(cut);
    }
    let file = main_file(dir);
    let project = read_project(&file)?;
    crate::recovery::set_aside_unfinished(dir, &file);
    remember(dir, project.id);
    Ok(project)
}

pub fn read_project(path: &Path) -> Result<Project, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Could not open: {e}"))?;
    Project::from_json(&bytes).map_err(|e| e.to_string())
}

/// One cut of a project: the main one or an alternate.
pub fn open_cut(dir: &Path, id: Uuid) -> Result<Project, String> {
    let file = project_file(dir, id);
    let project = read_project(&file)?;
    if project.id != id {
        return Err("That cut is gone.".into());
    }
    crate::recovery::set_aside_unfinished(dir, &file);
    remember(dir, id);
    Ok(project)
}

pub fn main_file(dir: &Path) -> PathBuf {
    dir.join(PROJECT_FILE)
}

/// The files of a project's alternate cuts.
pub fn cut_files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir.join(CUTS))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|file| file.extension().is_some_and(|e| e == "json"))
        .collect()
}

/// Saves one cut as a project of its own, with the media it uses, in a new folder in `place`.
pub fn save_copy(dir: &Path, project: &Project, place: &Path) -> Result<PathBuf, String> {
    let mut copy = project.clone();
    copy.id = Uuid::new_v4();
    let folder = place.join(folder_name(&copy.title, copy.id));
    let fill = || -> Result<(), String> {
        std::fs::create_dir_all(media_dir(&folder))
            .map_err(|e| format!("Could not save a copy: {e}"))?;
        for asset in &copy.assets {
            let from = media_path(dir, asset);
            // Media already missing here is missing there too.
            if from.exists() {
                std::fs::copy(&from, media_path(&folder, asset))
                    .map_err(|e| format!("Could not copy {}: {e}", asset.name))?;
                let _ = std::fs::copy(events_file(dir, asset), events_file(&folder, asset));
            }
        }
        write_project(&main_file(&folder), &copy).map(|_| ())
    };
    fill().inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&folder);
    })?;
    Ok(folder)
}

const ACTIVE: &str = ".active-cut";

/// The alternate cut a project was left on, if it was one.
fn active_cut(dir: &Path) -> Option<Uuid> {
    let id = std::fs::read_to_string(dir.join(ACTIVE)).ok()?;
    let id = id.trim().parse().ok()?;
    cut_file(dir, id).is_file().then_some(id)
}

pub fn remember(dir: &Path, cut: Uuid) {
    // The project comes back to this cut, whichever project was open last.
    let _ = std::fs::write(dir.join(ACTIVE), cut.to_string());
    let _ = std::fs::write(
        root().join(".last"),
        format!("{}\n{cut}", dir.to_string_lossy()),
    );
}

/// What was open last time.
pub enum Last {
    Nothing,
    Open(PathBuf, Box<Project>),
    /// It no longer opens, and why.
    Damaged(String),
}

pub fn last() -> Last {
    let Some((dir, cut)) = last_place() else {
        return Last::Nothing;
    };
    let project = match cut {
        Some(id) if cut_file(&dir, id).is_file() => open_cut(&dir, id),
        _ => open(&dir),
    };
    match project {
        Ok(project) => Last::Open(dir, Box::new(project)),
        // Moved or thrown away: nothing to recover.
        Err(_) if !dir.is_dir() => Last::Nothing,
        Err(problem) => Last::Damaged(problem),
    }
}

fn last_place() -> Option<(PathBuf, Option<Uuid>)> {
    let text = std::fs::read_to_string(root().join(".last")).ok()?;
    let mut lines = text.lines();
    let dir = PathBuf::from(lines.next()?);
    let cut = lines.next().and_then(|id| id.parse().ok());
    Some((dir, cut))
}

#[derive(Clone, Debug)]
pub struct Cut {
    pub id: Uuid,
    pub title: String,
    pub main: bool,
    pub aspect: cueframe_core::reframe::Aspect,
    pub duration_us: u64,
    pub modified: SystemTime,
}

fn cut_at(file: &Path, main: bool) -> Option<Cut> {
    let project = read_project(file).ok()?;
    Some(Cut {
        id: project.id,
        main,
        aspect: project.aspect,
        duration_us: project.duration_us(),
        modified: std::fs::metadata(file).and_then(|m| m.modified()).ok()?,
        title: project.title,
    })
}

/// The main cut first, then alternates by name.
pub fn cuts(dir: &Path) -> Vec<Cut> {
    let mut found: Vec<Cut> = cut_at(&main_file(dir), true).into_iter().collect();
    let mut others: Vec<Cut> = std::fs::read_dir(dir.join(CUTS))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| cut_at(&entry.path(), false))
        .collect();
    others.sort_by(|a, b| a.title.cmp(&b.title));
    found.extend(others);
    found
}

/// Copies a cut into a new, independent cut with its own name, sharing the project's media.
pub fn create_cut(dir: &Path, from: &Project, name: &str) -> Result<Project, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err("Name the cut in up to 100 characters.".into());
    }
    let mut cut = from.clone();
    cut.id = Uuid::new_v4();
    name.clone_into(&mut cut.title);
    std::fs::create_dir_all(dir.join(CUTS)).map_err(|e| format!("Could not save: {e}"))?;
    write_project(&cut_file(dir, cut.id), &cut)?;
    Ok(cut)
}

/// Media files any cut, or any checkpoint of one, still uses.
fn media_in_use(dir: &Path, except: Uuid) -> std::collections::BTreeSet<String> {
    let mut used = std::collections::BTreeSet::new();
    let projects = cuts(dir)
        .into_iter()
        .filter(|c| c.id != except)
        .filter_map(|c| read_project(&project_file(dir, c.id)).ok());
    let saved = std::fs::read_dir(checkpoints_dir(dir))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file: CheckpointFile =
                serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            serde_json::from_value::<Project>(file.project).ok()
        });
    let recoverable = crate::recovery::kept(dir);
    let recoverable = recoverable.into_iter().filter(|p| p.id != except);
    for project in projects.chain(saved).chain(recoverable) {
        used.extend(project.assets.into_iter().map(|a| a.file));
    }
    used
}

/// Removes an alternate cut. Media only it used is deleted; media another cut or a checkpoint
/// still uses stays. The main cut and the open cut cannot be removed. Returns the files deleted.
pub fn remove_cut(dir: &Path, id: Uuid, open: Uuid) -> Result<Vec<String>, String> {
    if id == open {
        return Err("Open another cut before removing this one.".into());
    }
    let file = cut_file(dir, id);
    let cut = read_project(&file).map_err(|_| "Only alternate cuts can be removed.".to_owned())?;
    let used = media_in_use(dir, id);
    std::fs::remove_file(&file).map_err(|e| format!("Could not remove the cut: {e}"))?;
    crate::recovery::forget(dir, &file);
    let mut removed = Vec::new();
    for asset in cut.assets {
        if !used.contains(&asset.file)
            && std::fs::remove_file(media_dir(dir).join(&asset.file)).is_ok()
        {
            let _ = std::fs::remove_file(events_file(dir, &asset));
            removed.push(asset.file);
        }
    }
    Ok(removed)
}

/// Every other cut of a project, and every checkpoint, by what people call it.
pub fn other_versions(dir: &Path, open: Uuid) -> Vec<(String, Project)> {
    let cuts = cuts(dir)
        .into_iter()
        .filter(|cut| cut.id != open)
        .filter_map(|cut| Some((cut.title, read_project(&project_file(dir, cut.id)).ok()?)));
    let saved = checkpoints(dir).into_iter().filter_map(|about| {
        let path = checkpoints_dir(dir).join(format!("{}.json", about.id.simple()));
        let file: CheckpointFile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let project = serde_json::to_vec(&file.project).ok()?;
        let project = Project::from_json(&project).ok()?;
        Some((format!("Checkpoint {}", about.name), project))
    });
    cuts.chain(saved).collect()
}

/// What a file could be, by its ending. Containers such as mp4 may hold only sound.
pub fn kinds_of(path: &Path) -> Vec<AssetKind> {
    let ext = extension(path);
    let ext = ext.as_str();
    [
        (AssetKind::Audio, &AUDIO[..]),
        (AssetKind::Image, &IMAGES[..]),
        (AssetKind::Video, &VIDEO[..]),
    ]
    .into_iter()
    .filter(|(_, endings)| endings.contains(&ext))
    .map(|(kind, _)| kind)
    .collect()
}

pub struct Listed {
    pub dir: PathBuf,
    pub title: String,
    pub modified: SystemTime,
    pub duration_us: u64,
    /// The alternate cut it opens on, if not the main one.
    pub cut: Option<String>,
    /// Why it can't be opened, if it can't.
    pub problem: Option<String>,
}

/// Every project in the projects folder, newest first.
pub fn list() -> Vec<Listed> {
    let Ok(entries) = std::fs::read_dir(root()) else {
        return Vec::new();
    };
    let mut projects: Vec<Listed> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let file = entry.path().join(PROJECT_FILE);
            // Listed even when its file is gone, if there is a copy to go back to.
            let modified = [file.clone(), crate::recovery::copy_of(&entry.path(), &file)]
                .iter()
                .find_map(|file| std::fs::metadata(file).and_then(|m| m.modified()).ok())?;
            let cut = active_cut(&entry.path());
            let cut = cut.and_then(|id| cut_at(&cut_file(&entry.path(), id), false));
            let (title, length, problem) = match read_project(&file) {
                Ok(project) => (project.title.clone(), project.duration_us(), None),
                Err(problem) => {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    (name, 0, Some(problem))
                }
            };
            // An edit to an alternate is an edit to the project.
            let edited = cut_files(&entry.path())
                .iter()
                .filter_map(|cut| std::fs::metadata(cut).and_then(|m| m.modified()).ok())
                .max();
            Some(Listed {
                dir: entry.path(),
                title,
                modified: edited.map_or(modified, |edited| edited.max(modified)),
                duration_us: cut.as_ref().map_or(length, |cut| cut.duration_us),
                cut: cut.map(|cut| cut.title),
                problem,
            })
        })
        .collect();
    projects.sort_by_key(|p| std::cmp::Reverse(p.modified));
    projects
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

/// Copies a file into the media folder and describes it. Audio is decoded and video probed
/// before anything is copied, which also proves the file can be used; a refused file leaves no
/// trace in the project. A video with sound comes back as two assets, its sound first, so the
/// library holds the sound before the video that names it.
pub fn import(dir: &Path, source: &Path) -> Result<Vec<(Asset, Option<Pcm>)>, String> {
    let ext = extension(source);
    let ext_str = ext.as_str();
    let mut sound = None;
    let (kind, pcm, duration_us) = if VIDEO.contains(&ext_str) {
        match crate::video::probe(source) {
            Ok(info) => {
                if info.has_audio {
                    sound = Some(extract_sound(dir, source)?);
                }
                (AssetKind::Video, None, Some(info.duration_us))
            }
            Err(error) if AUDIO.contains(&ext_str) => {
                let pcm = media::decode(source).map_err(|_| error)?;
                let length = pcm.duration_us();
                (AssetKind::Audio, Some(pcm), Some(length))
            }
            Err(error) => return Err(format!("{}: {error}", source.display())),
        }
    } else if AUDIO.contains(&ext_str) {
        let pcm = media::decode(source)?;
        let length = pcm.duration_us();
        (AssetKind::Audio, Some(pcm), Some(length))
    } else if IMAGES.contains(&ext_str) {
        (AssetKind::Image, None, None)
    } else {
        return Err(format!(
            "{} is not a sound, picture or video Cueframe can use yet.",
            source.display()
        ));
    };
    let id = Uuid::new_v4();
    let file = format!("{}.{ext}", id.simple());
    let copied = std::fs::create_dir_all(media_dir(dir))
        .and_then(|()| std::fs::copy(source, media_dir(dir).join(&file)))
        .map_err(|e| format!("Could not copy {}: {e}", source.display()));
    if let Err(error) = copied {
        if let Some((sound, _)) = &sound {
            let _ = std::fs::remove_file(media_dir(dir).join(&sound.file));
        }
        return Err(error);
    }
    let name: String = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Media")
        .chars()
        .take(200)
        .collect();
    let mut assets = Vec::new();
    let sound_id = sound.map(|(mut asset, pcm)| {
        asset.name = format!("{name} sound").chars().take(200).collect();
        let id = asset.id;
        assets.push((asset, Some(pcm)));
        id
    });
    assets.push((
        Asset {
            id,
            name,
            kind,
            file,
            duration_us,
            sound: sound_id,
        },
        pcm,
    ));
    Ok(assets)
}

/// Extracts a video's sound into the media folder as its own audio asset.
fn extract_sound(dir: &Path, source: &Path) -> Result<(Asset, Pcm), String> {
    let id = Uuid::new_v4();
    let file = format!("{}.wav", id.simple());
    let path = media_dir(dir).join(&file);
    std::fs::create_dir_all(media_dir(dir)).map_err(|e| e.to_string())?;
    let pcm = crate::video::extract_sound(source, &path)
        .and_then(|()| media::decode(&path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })?;
    let asset = Asset {
        id,
        name: String::new(),
        kind: AssetKind::Audio,
        file,
        duration_us: Some(pcm.duration_us()),
        sound: None,
    };
    Ok((asset, pcm))
}

/// Stores a generated or recorded WAV in the media folder.
pub fn add_wav(dir: &Path, name: &str, bytes: &[u8]) -> Result<(Asset, Pcm), String> {
    let id = Uuid::new_v4();
    let file = format!("{}.wav", id.simple());
    let path = media_dir(dir).join(&file);
    std::fs::create_dir_all(media_dir(dir)).map_err(|e| e.to_string())?;
    let pcm = std::fs::write(&path, bytes)
        .map_err(|error| format!("Could not store the take: {error}"))
        .and_then(|()| media::decode(&path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&path);
        })?;
    let asset = Asset {
        id,
        name: name.chars().take(200).collect(),
        kind: AssetKind::Audio,
        file,
        duration_us: Some(pcm.duration_us()),
        sound: None,
    };
    Ok((asset, pcm))
}

/// A named snapshot of a project, kept in its `checkpoints` folder. It points at media in the
/// project's library and never copies it.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Checkpoint {
    pub id: Uuid,
    pub name: String,
    pub created_unix_s: u64,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CheckpointFile {
    #[serde(flatten)]
    about: Checkpoint,
    project: serde_json::Value,
}

fn checkpoints_dir(dir: &Path) -> PathBuf {
    dir.join("checkpoints")
}

/// Assets whose files are no longer in the project's media folder.
pub fn missing_media(dir: &Path, project: &Project) -> Vec<uuid::Uuid> {
    project
        .assets
        .iter()
        .filter(|a| !dir.join("media").join(&a.file).is_file())
        .map(|a| a.id)
        .collect()
}

/// The editorial check, with media looked up on disk. Report only: nothing is changed.
pub fn check_edit(dir: &Path, project: &Project) -> Vec<cueframe_core::issues::Finding> {
    project.issues(&missing_media(dir, project))
}

/// Accepts a whole draft: saves a checkpoint of live work first, then promotes the draft as one
/// undo step. Nothing is saved when the draft cannot be promoted.
pub fn accept_draft(
    session: &mut crate::session::Session,
    actor: crate::session::Actor,
    draft: uuid::Uuid,
) -> Result<Checkpoint, String> {
    session
        .allow(actor, crate::session::Access::Edit)
        .map_err(|e| e.to_string())?;
    let found = session
        .draft(draft)
        .ok_or_else(|| crate::session::SessionError::NoDraft(draft).to_string())?;
    if found.base != session.revision() {
        return Err(crate::session::SessionError::Stale {
            expected: found.base,
            current: session.revision(),
        }
        .to_string());
    }
    let checkpoint = save_checkpoint(session.dir(), "Before agent draft", session.project())?;
    session
        .promote_draft(actor, draft)
        .map_err(|e| e.to_string())?;
    Ok(checkpoint)
}

pub fn save_checkpoint(dir: &Path, name: &str, project: &Project) -> Result<Checkpoint, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err("Name the checkpoint in up to 100 characters.".into());
    }
    let bytes = project.to_json().map_err(|e| e.to_string())?;
    let about = Checkpoint {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        created_unix_s: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    };
    let file = CheckpointFile {
        about: about.clone(),
        project: serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
    };
    let folder = checkpoints_dir(dir);
    std::fs::create_dir_all(&folder).map_err(|e| format!("Could not save the checkpoint: {e}"))?;
    let json = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    let path = folder.join(format!("{}.json", about.id.simple()));
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, json)
        .and_then(|()| std::fs::rename(&temp, &path))
        .map_err(|e| format!("Could not save the checkpoint: {e}"))?;
    Ok(about)
}

/// The project's checkpoints, newest first. Unreadable files are left out.
pub fn checkpoints(dir: &Path) -> Vec<Checkpoint> {
    let Ok(entries) = std::fs::read_dir(checkpoints_dir(dir)) else {
        return Vec::new();
    };
    let mut list: Vec<Checkpoint> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|entry| {
            let file: CheckpointFile =
                serde_json::from_slice(&std::fs::read(entry.path()).ok()?).ok()?;
            Some(file.about)
        })
        .collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.created_unix_s));
    list
}

/// Reads a checkpoint of the open project. A checkpoint from a newer build, of another
/// project, or naming media that is no longer in the folder is refused.
pub fn load_checkpoint(dir: &Path, id: Uuid, current: &Project) -> Result<Project, String> {
    let path = checkpoints_dir(dir).join(format!("{}.json", id.simple()));
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read the checkpoint: {e}"))?;
    let file: CheckpointFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("The checkpoint is not valid: {e}"))?;
    let project = serde_json::to_vec(&file.project).map_err(|e| e.to_string())?;
    let project = Project::from_json(&project).map_err(|e| e.to_string())?;
    if project.id != current.id {
        return Err("That checkpoint belongs to another project.".into());
    }
    if let Some(missing) = project
        .assets
        .iter()
        .find(|asset| !media_path(dir, asset).is_file())
    {
        return Err(format!(
            "The checkpoint needs {}, which is no longer in the media folder.",
            missing.name
        ));
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project() -> (PathBuf, Project) {
        let dir = std::env::temp_dir().join(format!("cueframe-checkpoint-{}", Uuid::new_v4()));
        std::fs::create_dir_all(media_dir(&dir)).unwrap();
        std::fs::write(media_dir(&dir).join("a.wav"), b"kept").unwrap();
        let mut project = Project::new("Checkpoints");
        project
            .add_asset(Asset {
                id: Uuid::new_v4(),
                name: "Intro".into(),
                kind: AssetKind::Audio,
                file: "a.wav".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        (dir, project)
    }

    #[test]
    fn a_checkpoint_reopens_and_restores_as_an_undoable_revision() {
        let (dir, project) = temp_project();
        let saved = save_checkpoint(&dir, "Before cuts", &project).unwrap();
        let mut session = crate::session::Session::new(dir.clone(), project.clone());
        session
            .edit(None, |p| {
                p.title = "Changed".into();
                Ok(())
            })
            .unwrap();
        let listed = checkpoints(&dir);
        assert_eq!(listed[0].name, "Before cuts");
        let restored = load_checkpoint(&dir, saved.id, session.project()).unwrap();
        let revision = session.revision();
        session
            .restore(crate::session::Actor::Person, restored)
            .unwrap();
        assert_eq!(session.project(), &project);
        assert_eq!(session.revision(), revision + 1);
        assert!(session.undo(crate::session::Actor::Person).unwrap());
        assert_eq!(session.project().title, "Changed");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_media_or_a_newer_format_cannot_restore() {
        let (dir, project) = temp_project();
        let saved = save_checkpoint(&dir, "Draft", &project).unwrap();
        std::fs::remove_file(media_dir(&dir).join("a.wav")).unwrap();
        let missing = load_checkpoint(&dir, saved.id, &project).unwrap_err();
        assert!(missing.contains("Intro"), "{missing}");

        std::fs::write(media_dir(&dir).join("a.wav"), b"kept").unwrap();
        let path = checkpoints_dir(&dir).join(format!("{}.json", saved.id.simple()));
        let newer = std::fs::read_to_string(&path).unwrap().replace(
            &format!("\"schema_version\": {}", cueframe_core::SCHEMA_VERSION),
            "\"schema_version\": 99",
        );
        std::fs::write(&path, newer).unwrap();
        assert!(load_checkpoint(&dir, saved.id, &project).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_take_leaves_existing_media_alone() {
        let dir = std::env::temp_dir().join(format!("cueframe-media-{}", Uuid::new_v4()));
        let media = media_dir(&dir);
        std::fs::create_dir_all(&media).unwrap();
        let original = media.join("previous.wav");
        std::fs::write(&original, b"previous take").unwrap();
        assert!(add_wav(&dir, "Broken", b"invalid wave").is_err());
        assert_eq!(std::fs::read_dir(&media).unwrap().count(), 1);
        assert_eq!(std::fs::read(original).unwrap(), b"previous take");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn video_imports_with_its_length_and_corrupt_video_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("cueframe-video-{}", Uuid::new_v4()));
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/vfr-red-green.mp4");
        let imported = import(&dir, &fixture).unwrap();
        let [(asset, pcm)] = imported.as_slice() else {
            panic!("a silent video is one asset");
        };
        assert_eq!(
            (asset.kind, asset.duration_us, asset.sound),
            (AssetKind::Video, Some(1_000_000), None)
        );
        assert!(pcm.is_none());
        let broken = dir.join("broken.mp4");
        std::fs::write(&broken, b"not a video").unwrap();
        assert!(import(&dir, &broken).is_err());
        assert_eq!(std::fs::read_dir(media_dir(&dir)).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn video_with_sound_imports_its_sound_as_a_linked_library_asset() {
        let dir = std::env::temp_dir().join(format!("cueframe-video-{}", Uuid::new_v4()));
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/video/blue-with-tone.mp4");
        let imported = import(&dir, &fixture).unwrap();
        let [(sound, pcm), (video, none)] = imported.as_slice() else {
            panic!("a video with sound is two assets");
        };
        assert_eq!(sound.kind, AssetKind::Audio);
        assert_eq!(video.sound, Some(sound.id));
        assert!(none.is_none());
        let pcm = pcm.as_ref().unwrap();
        assert!(pcm.duration_us().abs_diff(1_000_000) < 50_000);
        assert!(pcm.peaks.iter().any(|p| *p > 0.05), "the tone was heard");
        let video = video.id;
        let mut project = Project::new("Footage");
        for (asset, _) in imported {
            project.add_asset(asset).unwrap();
        }
        assert_eq!(project.place_footage(video, 0).unwrap().len(), 2);
        assert_eq!(std::fs::read_dir(media_dir(&dir)).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn folder_names_are_readable_and_unique() {
        let id = Uuid::nil();
        assert_eq!(folder_name("Launch: v2!", id), "Launch-v2-00000000");
        assert_eq!(folder_name("???", id), "project-00000000");
    }

    #[test]
    fn cuts_keep_their_own_edits_and_removing_one_keeps_shared_media() {
        let (dir, mut main) = temp_project();
        write_project(&dir.join(PROJECT_FILE), &main).unwrap();
        // The short cut gets media of its own besides the shared a.wav.
        let mut short = create_cut(&dir, &main, "Short").unwrap();
        std::fs::write(media_dir(&dir).join("b.wav"), b"only short").unwrap();
        short
            .add_asset(Asset {
                id: Uuid::new_v4(),
                name: "Outro".into(),
                kind: AssetKind::Audio,
                file: "b.wav".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        short.title = "Short".into();
        write_project(&project_file(&dir, short.id), &short).unwrap();
        main.title = "Main renamed".into();
        write_project(&project_file(&dir, main.id), &main).unwrap();

        // Each reopens as it was saved, without the other's edits.
        let listed: Vec<(String, bool)> =
            cuts(&dir).into_iter().map(|c| (c.title, c.main)).collect();
        assert_eq!(
            listed,
            vec![("Main renamed".into(), true), ("Short".into(), false)]
        );
        let reopened = read_project(&project_file(&dir, short.id)).unwrap();
        assert_eq!(reopened.assets.len(), 2);
        assert_eq!(
            read_project(&project_file(&dir, main.id))
                .unwrap()
                .assets
                .len(),
            1
        );
        assert!(create_cut(&dir, &main, "  ").is_err());

        // The main cut and the open cut stay; removing Short deletes only what Short alone used.
        assert!(remove_cut(&dir, main.id, short.id).is_err());
        assert!(remove_cut(&dir, short.id, short.id).is_err());
        assert_eq!(
            remove_cut(&dir, short.id, main.id).unwrap(),
            vec!["b.wav".to_owned()]
        );
        assert!(
            media_dir(&dir).join("a.wav").is_file(),
            "shared media stays"
        );
        assert!(!media_dir(&dir).join("b.wav").exists());
        assert_eq!(cuts(&dir).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chains_keep_one_name_each_and_unreadable_files_say_why() {
        let dir = std::env::temp_dir().join(format!("cueframe-chains-{}", Uuid::new_v4()));
        let project = Project::new("Sounds");
        let ryan = SavedChain::of(&project.tracks[1], "Ryan").unwrap();
        save_chain_in(&dir, &ryan, None).unwrap();
        let again = SavedChain {
            name: " ryan ".into(),
            ..ryan.clone()
        };
        let error = save_chain_in(&dir, &again, None).unwrap_err();
        assert!(error.contains("already"), "{error}");
        std::fs::write(dir.join("new.json"), r#"{"version":99,"name":"Later"}"#).unwrap();
        std::fs::write(dir.join("bad.json"), "{").unwrap();

        let saved = chains_in(&dir);
        assert_eq!(saved.len(), 3);
        assert_eq!(saved[0].chain, Ok(ryan.clone()));
        assert!(saved[1].chain.as_ref().is_err());
        let newer = saved[2].chain.as_ref().unwrap_err();
        assert!(newer.contains("newer version"), "{newer}");

        // A rename may keep its own name's spelling, but not take another's.
        let own = saved[0].file.clone();
        save_chain_in(&dir, &again, Some(&own)).unwrap();
        assert_eq!(read_chain(&own), Ok(again.clone()));
        let other = SavedChain {
            name: "Sol".into(),
            ..ryan
        };
        save_chain_in(&dir, &other, None).unwrap();
        assert!(save_chain_in(&dir, &other, Some(&own)).is_err());
        assert_eq!(read_chain(&own), Ok(again));
        remove_chain(&own).unwrap();
        assert_eq!(chains_in(&dir).len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn styles_save_by_name_and_read_back_for_any_project() {
        use cueframe_core::brand::{Brand, BrandStyle};
        let folder = std::env::temp_dir().join(format!("cueframe-styles-{}", Uuid::new_v4()));
        let mut style = BrandStyle {
            name: "Acme launch".into(),
            captions: cueframe_core::captions::Style::default(),
            brand: Brand {
                font: Some("Avenir Next".into()),
                ..Brand::default()
            },
        };
        save_style_in(&folder, &style).unwrap();
        style.brand.background = [16, 24, 48];
        save_style_in(&folder, &style).unwrap();
        assert_eq!(
            styles_in(&folder),
            vec![style.clone()],
            "same name replaces"
        );
        let unnamed = BrandStyle {
            name: String::new(),
            ..style
        };
        assert!(save_style_in(&folder, &unnamed).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}

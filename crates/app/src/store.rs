//! Where projects live: one folder per project with `project.json` and a `media` folder of
//! copied-in files that never change. Saves write a temporary file and rename it over the old
//! one, so a crash leaves the previous save intact. Files from a newer build are refused on
//! open and so never rewritten.

use crate::media::{self, Pcm};
use cueframe_core::{Asset, AssetKind, Project};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;

const PROJECT_FILE: &str = "project.json";
const AUDIO: [&str; 8] = ["wav", "mp3", "flac", "ogg", "m4a", "aac", "mp4", "mov"];
const IMAGES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

pub fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("CUEFRAME_PROJECTS") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join("Movies").join("Cueframe Studio")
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
    AUDIO.iter().chain(IMAGES.iter()).copied().collect()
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

pub fn save(dir: &Path, project: &Project) -> Result<(), String> {
    let bytes = project.to_json().map_err(|e| e.to_string())?;
    let temp = dir.join(format!("{PROJECT_FILE}.tmp"));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, dir.join(PROJECT_FILE))
    };
    write().map_err(|e| format!("Could not save: {e}"))?;
    remember(dir);
    Ok(())
}

pub fn open(dir: &Path) -> Result<Project, String> {
    let bytes =
        std::fs::read(dir.join(PROJECT_FILE)).map_err(|e| format!("Could not open: {e}"))?;
    let project = Project::from_json(&bytes).map_err(|e| e.to_string())?;
    remember(dir);
    Ok(project)
}

fn remember(dir: &Path) {
    let _ = std::fs::write(root().join(".last"), dir.to_string_lossy().as_bytes());
}

/// The project opened last, if it still opens.
pub fn last() -> Option<(PathBuf, Project)> {
    let dir = PathBuf::from(std::fs::read_to_string(root().join(".last")).ok()?);
    open(&dir).ok().map(|project| (dir, project))
}

pub struct Listed {
    pub dir: PathBuf,
    pub title: String,
    pub modified: SystemTime,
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
            let modified = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
            let project = Project::from_json(&std::fs::read(&file).ok()?).ok()?;
            Some(Listed {
                dir: entry.path(),
                title: project.title,
                modified,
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

/// Copies a file into the media folder and describes it. Audio is decoded once to learn
/// its length, which also proves it can be played.
pub fn import(dir: &Path, source: &Path) -> Result<(Asset, Option<Pcm>), String> {
    let ext = extension(source);
    let kind = if AUDIO.contains(&ext.as_str()) {
        AssetKind::Audio
    } else if IMAGES.contains(&ext.as_str()) {
        AssetKind::Image
    } else {
        return Err(format!(
            "{} is not a sound or a picture Cueframe can use yet.",
            source.display()
        ));
    };
    let pcm = match kind {
        AssetKind::Audio => Some(media::decode(source)?),
        AssetKind::Image => None,
    };
    let duration_us = pcm.as_ref().map(Pcm::duration_us);
    let id = Uuid::new_v4();
    let file = format!("{}.{ext}", id.simple());
    std::fs::create_dir_all(media_dir(dir)).map_err(|e| e.to_string())?;
    std::fs::copy(source, media_dir(dir).join(&file))
        .map_err(|e| format!("Could not copy {}: {e}", source.display()))?;
    let name = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Media")
        .chars()
        .take(200)
        .collect();
    let asset = Asset {
        id,
        name,
        kind,
        file,
        duration_us,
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
    };
    Ok((asset, pcm))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn folder_names_are_readable_and_unique() {
        let id = Uuid::nil();
        assert_eq!(folder_name("Launch: v2!", id), "Launch-v2-00000000");
        assert_eq!(folder_name("???", id), "project-00000000");
    }
}

//! Finding media files that are gone and putting them back. The library names files by asset,
//! so a file put back under its old name mends every cut and checkpoint at once, with no edit.
//! Nothing is put back until it has been read whole and shown to be long enough for every use.

use crate::jobs::Progress;
use crate::{media, store, style, video, words};
use cueframe_core::{Asset, AssetKind, Micros, Project};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use uuid::Uuid;

/// A file shorter than it was by no more than this is the same length written by another tool.
const SLACK_US: Micros = 50_000;
/// How far a folder search goes before it stops.
const MAX_FILES: usize = 50_000;
const MAX_DEPTH: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Known {
    size: u64,
    modified: Option<SystemTime>,
    fingerprint: String,
}

/// What each library file held, so a moved one is known again whatever it is called now.
type Index = BTreeMap<String, Known>;

fn index_file(dir: &Path) -> PathBuf {
    dir.join("media.json")
}

fn read_index(dir: &Path) -> Index {
    std::fs::read(index_file(dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Fingerprints library files not known yet, or changed since. Run in the background.
pub fn learn(dir: &Path, files: &[String]) {
    let mut index = read_index(dir);
    let mut changed = false;
    for name in files {
        let path = store::media_dir(dir).join(name);
        let Ok(about) = std::fs::metadata(&path) else {
            continue;
        };
        let (size, modified) = (about.len(), about.modified().ok());
        let same = |known: &Known| known.size == size && known.modified == modified;
        if index.get(name).is_some_and(same) {
            continue;
        }
        if let Ok(fingerprint) = words::fingerprint(&path) {
            let known = Known {
                size,
                modified,
                fingerprint,
            };
            index.insert(name.clone(), known);
            changed = true;
        }
    }
    if changed && let Ok(json) = serde_json::to_vec_pretty(&index) {
        let _ = crate::render::write_whole(&index_file(dir), &json);
    }
}

/// The furthest any cut or checkpoint plays into a file, and which.
type Reach = Option<(Micros, String)>;

/// A missing file and what must be true of one that takes its place.
#[derive(Clone, Debug)]
pub struct Need {
    pub asset: Asset,
    /// A video's own sound, when that is missing too: it is made again from the video.
    sound: Option<(Asset, Reach)>,
    /// For a sound alone, the library's video it came from.
    pub from: Option<PathBuf>,
    fingerprint: Option<String>,
    used: Reach,
    /// Other cuts and checkpoints that use it.
    pub shared: Vec<String>,
}

/// What every missing file in the open project needs. Reads the other cuts and checkpoints.
pub fn needs(dir: &Path, live: &Project) -> Vec<Need> {
    let missing: HashSet<Uuid> = store::missing_media(dir, live).into_iter().collect();
    if missing.is_empty() {
        return Vec::new();
    }
    let index = read_index(dir);
    let others = store::other_versions(dir, live.id);
    let cuts: Vec<_> = std::iter::once(("This cut".to_owned(), live))
        .chain(others.iter().map(|(name, project)| (name.clone(), project)))
        .collect();
    // Where each cut that uses an asset stops playing it, the open one first.
    let ends = |id: Uuid| -> Vec<(Micros, String)> {
        let end = |project: &Project| {
            let clips = project.tracks.iter().flat_map(|t| &t.clips);
            let clips = clips.filter(|c| c.asset_id == id);
            clips.map(|c| c.source_in_us + c.source_len()).max()
        };
        let used = cuts
            .iter()
            .filter_map(|(name, p)| Some((end(p)?, name.clone())));
        used.collect()
    };
    let gone = |id: Uuid| live.asset(id).filter(|_| missing.contains(&id));
    let parent = |id: Uuid| live.assets.iter().find(|a| a.sound == Some(id));
    live.assets
        .iter()
        .filter(|asset| missing.contains(&asset.id))
        .filter(|asset| parent(asset.id).is_none_or(|video| !missing.contains(&video.id)))
        .map(|asset| {
            let reach = |id| ends(id).into_iter().max_by_key(|(end, _)| *end);
            let here = live.tracks.iter().flat_map(|t| &t.clips);
            let here = here.into_iter().any(|c| c.asset_id == asset.id);
            let names = ends(asset.id).into_iter().map(|(_, name)| name);
            let timed = live.alignments.get(&asset.id);
            let known = index.get(&asset.file).map(|k| k.fingerprint.clone());
            Need {
                asset: asset.clone(),
                sound: asset
                    .sound
                    .and_then(gone)
                    .map(|sound| (sound.clone(), reach(sound.id))),
                from: parent(asset.id).map(|video| store::media_dir(dir).join(&video.file)),
                fingerprint: known.or_else(|| timed.map(|t| t.fingerprint.clone())),
                used: reach(asset.id),
                shared: names.skip(usize::from(here)).collect(),
            }
        })
        .collect()
}

/// A file that may be the missing one.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub path: PathBuf,
    /// Byte for byte what was lost.
    pub same: bool,
}

impl Need {
    /// Whether what the file held is known, so another can be told from it.
    pub fn known(&self) -> bool {
        self.fingerprint.is_some()
    }

    /// Whether a file is the missing one, judged by its bytes when those are known.
    fn is(&self, path: &Path) -> bool {
        let Some(known) = &self.fingerprint else {
            return false;
        };
        let size = std::fs::metadata(path).map_or(0, |about| about.len());
        // The fingerprint starts with the size, so most files are told apart without reading.
        known.starts_with(&format!("{size}-"))
            && words::fingerprint(path).is_ok_and(|found| found == *known)
    }

    /// Named like the missing file, or like the one it was imported from.
    fn named_like(&self, path: &Path) -> bool {
        let same = |a: Option<&std::ffi::OsStr>, b: &str| {
            a.is_some_and(|a| a.to_string_lossy().eq_ignore_ascii_case(b))
        };
        let kind = store::kinds_of(path).contains(&self.asset.kind);
        kind && (same(path.file_name(), &self.asset.file)
            || same(path.file_stem(), &self.asset.name))
    }

    pub fn candidate(&self, path: &Path) -> Candidate {
        Candidate {
            path: path.to_path_buf(),
            same: self.is(path),
        }
    }

    /// Reads a file the way the editor will and refuses one that any use would outrun.
    fn check(asset: &Asset, used: &Reach, path: &Path) -> Result<(), String> {
        let name = &asset.name;
        let found = match asset.kind {
            AssetKind::Audio => media::decode(path).map(|pcm| Some(pcm.duration_us())),
            AssetKind::Video => video::probe(path).map(|info| Some(info.duration_us)),
            AssetKind::Image => video::picture_size(path).map(|_| None),
        }
        .map_err(|e| format!("That file can't stand in for {name}: {e}"))?;
        let (Some(found), Some(was)) = (found, asset.duration_us) else {
            return Ok(());
        };
        let (most, cut) = used
            .as_ref()
            .map_or((0, ""), |(end, name)| (*end, name.as_str()));
        if found + SLACK_US < was || found < most.min(was) {
            let part = if most > found {
                format!(" “{cut}” plays up to {}.", style::time(most))
            } else {
                String::new()
            };
            return Err(format!(
                "That file is {} long and {name} was {}.{part} Nothing was changed. Import it as new media instead.",
                style::time(found),
                style::time(was),
            ));
        }
        Ok(())
    }

    /// Copies a file into the library in the missing one's place. Returns the assets put back.
    /// The file chosen is only read, and a refusal leaves the library as it was.
    pub fn put_back(&self, dir: &Path, source: &Path) -> Result<Vec<Uuid>, String> {
        let remake = self.from.as_deref() == Some(source);
        if !remake && !store::kinds_of(source).contains(&self.asset.kind) {
            return Err(format!(
                "{} was {}. Choose a file of that kind.",
                self.asset.name,
                match self.asset.kind {
                    AssetKind::Audio => "a sound",
                    AssetKind::Image => "a picture",
                    AssetKind::Video => "a video",
                }
            ));
        }
        if !remake {
            Self::check(&self.asset, &self.used, source)?;
        }
        let place = store::media_dir(dir);
        std::fs::create_dir_all(&place).map_err(|e| format!("Could not copy the file: {e}"))?;
        // Read again under the name it will have: how a file is read can depend on its ending.
        let held = |asset: &Asset| place.join(format!("held-{}-{}", Uuid::new_v4(), asset.file));
        let mut ready = Vec::new();
        let made = (|| {
            let copy = held(&self.asset);
            ready.push((self.asset.clone(), copy.clone()));
            if remake {
                video::extract_sound(source, &copy)?;
            } else {
                std::fs::copy(source, &copy)
                    .map_err(|e| format!("Could not copy the file: {e}"))?;
            }
            Self::check(&self.asset, &self.used, &copy)?;
            if let Some((sound, used)) = &self.sound {
                let wav = held(sound);
                ready.push((sound.clone(), wav.clone()));
                video::extract_sound(&copy, &wav).map_err(|e| {
                    format!("Its sound is missing too and can't be made again: {e}")
                })?;
                Self::check(sound, used, &wav)?;
            }
            Ok(())
        })();
        let placed = made.and_then(|()| {
            ready.iter().try_for_each(|(asset, copy)| {
                std::fs::rename(copy, place.join(&asset.file))
                    .map_err(|e| format!("Could not copy the file: {e}"))
            })
        });
        for (_, copy) in &ready {
            let _ = std::fs::remove_file(copy);
        }
        placed.map(|()| ready.into_iter().map(|(asset, _)| asset.id).collect())
    }
}

/// What a search found for each missing file: the same bytes alone, or every file named like it.
pub fn search(
    folder: &Path,
    needs: &[Need],
    progress: &Progress,
) -> Result<Vec<(Uuid, Vec<Candidate>)>, String> {
    let mut found: BTreeMap<Uuid, Vec<Candidate>> = BTreeMap::new();
    let mut folders = vec![(folder.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((at, depth)) = folders.pop() {
        let entries = match std::fs::read_dir(&at) {
            Ok(entries) => entries,
            Err(e) if depth == 0 => return Err(format!("Could not search that folder: {e}")),
            Err(_) => continue,
        };
        for entry in entries.filter_map(Result::ok) {
            if progress.canceled() {
                return Err("Search stopped.".into());
            }
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            // Links are not followed, so a search can't go round in circles.
            let Some(kind) = entry.file_type().ok().filter(|_| !hidden) else {
                continue;
            };
            if kind.is_dir() && depth < MAX_DEPTH {
                folders.push((path, depth + 1));
            } else if kind.is_file() {
                seen += 1;
                if seen > MAX_FILES {
                    return Ok(found.into_iter().collect());
                }
                for need in needs {
                    let known = found.entry(need.asset.id).or_default();
                    if known.first().is_some_and(|c| c.same) {
                        continue;
                    }
                    if need.is(&path) {
                        *known = vec![Candidate {
                            path: path.clone(),
                            same: true,
                        }];
                    } else if need.named_like(&path) {
                        known.push(Candidate {
                            path: path.clone(),
                            same: false,
                        });
                    }
                }
            }
        }
    }
    Ok(found.into_iter().collect())
}

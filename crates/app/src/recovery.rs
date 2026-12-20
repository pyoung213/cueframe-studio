//! What is left to go back to when a project file is damaged or a save was cut short. Each cut
//! has one recovery copy, the same as its last complete save, in the project's `recovery`
//! folder. A save that was written but never put in place is kept there too. Nothing here
//! replaces an original: a damaged file is set aside and an interrupted save comes back as a
//! cut of its own. Undo and checkpoints are separate; this is only about files.

use crate::store;
use cueframe_core::Project;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Found {
    pub dir: PathBuf,
    /// The cut's own file.
    file: PathBuf,
    /// What would be restored, and where it was read from.
    pub project: Project,
    source: PathBuf,
    pub saved: SystemTime,
    /// Why the cut's file can't be read, or `None` when it can and a later save was cut short.
    pub damage: Option<String>,
}

fn folder(dir: &Path) -> PathBuf {
    dir.join("recovery")
}

fn name(file: &Path) -> String {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    stem.into_owned()
}

/// The recovery copy of the cut saved in `file`.
pub fn copy_of(dir: &Path, file: &Path) -> PathBuf {
    folder(dir).join(format!("{}.json", name(file)))
}

/// A save of the cut in `file` that never finished.
fn interrupted(dir: &Path, file: &Path) -> PathBuf {
    folder(dir).join(format!("{}.interrupted", name(file)))
}

/// Keeps the bytes just saved to `file`. The save itself is done, so this failing costs only
/// the copy.
pub fn keep(dir: &Path, file: &Path, bytes: &[u8]) {
    let copy = copy_of(dir, file);
    let temp = copy.with_extension("json.tmp");
    let _ = std::fs::create_dir_all(folder(dir))
        .and_then(|()| std::fs::write(&temp, bytes))
        .and_then(|()| std::fs::rename(&temp, &copy));
}

/// Before the cut in `file` is worked on, moves an unfinished save out of the next one's way.
pub fn set_aside_unfinished(dir: &Path, file: &Path) {
    let temp = file.with_extension("json.tmp");
    let Ok(unfinished) = store::read_project(&temp) else {
        return;
    };
    if store::read_project(file).is_ok_and(|saved| saved == unfinished) {
        let _ = std::fs::remove_file(temp);
        return;
    }
    let _ = std::fs::create_dir_all(folder(dir))
        .and_then(|()| std::fs::rename(&temp, interrupted(dir, file)));
}

/// Every project readable in the recovery folder, whose media must stay.
pub fn kept(dir: &Path) -> Vec<Project> {
    let files = std::fs::read_dir(folder(dir)).into_iter().flatten();
    files
        .filter_map(Result::ok)
        .filter_map(|entry| store::read_project(&entry.path()).ok())
        .collect()
}

/// Drops what is kept for a cut that was removed.
pub fn forget(dir: &Path, file: &Path) {
    let _ = std::fs::remove_file(copy_of(dir, file));
    let _ = std::fs::remove_file(interrupted(dir, file));
}

/// What can be restored for the cut in `file`, if it needs it. A file from a newer Studio is
/// whole, so nothing older is offered in its place.
pub fn look(dir: &Path, file: &Path) -> Option<Found> {
    let now = store::read_project(file);
    if store::is_newer(file) {
        return None;
    }
    let mut sources = vec![interrupted(dir, file), file.with_extension("json.tmp")];
    if now.is_err() {
        sources.push(copy_of(dir, file));
    }
    sources.into_iter().find_map(|source| {
        let project = store::read_project(&source).ok()?;
        if now.as_ref().is_ok_and(|now| *now == project) {
            return None;
        }
        let saved = std::fs::metadata(&source).and_then(|m| m.modified());
        Some(Found {
            dir: dir.to_path_buf(),
            file: file.to_path_buf(),
            project,
            source,
            saved: saved.unwrap_or(SystemTime::UNIX_EPOCH),
            damage: now.as_ref().err().cloned(),
        })
    })
}

impl Found {
    /// Brings it back and returns it, open in the same folder with the same media. A damaged
    /// file is moved beside the recovery copy first; an interrupted save becomes another cut.
    pub fn restore(&self) -> Result<Project, String> {
        if self.damage.is_none() {
            let title: String = self.project.title.chars().take(80).collect();
            let cut = store::create_cut(&self.dir, &self.project, &format!("{title} (recovered)"))?;
            let _ = std::fs::remove_file(&self.source);
            return Ok(cut);
        }
        let failed = |e: std::io::Error| format!("Could not restore: {e}");
        let seconds = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let damaged = folder(&self.dir).join(format!("{}-{seconds}.damaged", name(&self.file)));
        std::fs::create_dir_all(folder(&self.dir)).map_err(failed)?;
        let moved = self.file.exists();
        if moved {
            std::fs::rename(&self.file, &damaged).map_err(failed)?;
        }
        if let Err(error) = store::write_project(&self.file, &self.project) {
            if moved {
                let _ = std::fs::rename(&damaged, &self.file);
            }
            return Err(error);
        }
        Ok(self.project.clone())
    }

    /// Lets go of an interrupted save nobody wants. A recovery copy stays.
    pub fn discard(&self) {
        if self.damage.is_none() {
            let _ = std::fs::remove_file(&self.source);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cueframe_core::{Asset, AssetKind};
    use uuid::Uuid;

    fn saved(title: &str) -> (PathBuf, Project) {
        let dir = std::env::temp_dir().join(format!("cueframe-recovery-{}", Uuid::new_v4()));
        std::fs::create_dir_all(store::media_dir(&dir)).unwrap();
        let mut project = Project::new(title);
        project
            .add_asset(Asset {
                id: Uuid::new_v4(),
                name: "Wind".into(),
                kind: AssetKind::Audio,
                file: "wind.wav".into(),
                duration_us: Some(1_000_000),
                sound: None,
            })
            .unwrap();
        store::save(&dir, &project).unwrap();
        (dir, project)
    }

    #[test]
    fn a_save_cut_short_before_the_rename_comes_back_as_its_own_cut() {
        let (dir, project) = saved("North");
        let other = store::create_cut(&dir, &project, "Short").unwrap();
        let checkpoint = store::save_checkpoint(&dir, "Before", &project).unwrap();
        let mut later = project.clone();
        later.title = "North, later".into();
        let file = dir.join("project.json");
        std::fs::write(file.with_extension("json.tmp"), later.to_json().unwrap()).unwrap();
        assert_eq!(store::open(&dir).unwrap(), project, "the last whole save");
        // Saving again doesn't cost the unfinished one.
        store::save(&dir, &project).unwrap();
        let found = look(&dir, &file).unwrap();
        assert_eq!((&found.project, &found.damage), (&later, &None));
        let cut = found.restore().unwrap();
        assert_eq!(cut.title, "North, later (recovered)");
        assert_eq!(cut.assets, project.assets);
        assert_eq!(store::open(&dir).unwrap(), project);
        assert!(look(&dir, &file).is_none());
        let cuts: Vec<_> = store::cuts(&dir).into_iter().map(|c| c.id).collect();
        assert!(cuts.contains(&other.id) && cuts.contains(&cut.id));
        assert_eq!(store::checkpoints(&dir)[0].id, checkpoint.id);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_the_last_save_put_back() {
        let (dir, project) = saved("North");
        let cut = store::create_cut(&dir, &project, "Short").unwrap();
        store::save(&dir, &cut).unwrap();
        let checkpoint = store::save_checkpoint(&dir, "Before", &project).unwrap();
        let main = dir.join("project.json");
        let alternate = dir.join("cuts").join(format!("{}.json", cut.id));
        for (file, whole) in [(main, &project), (alternate, &cut)] {
            std::fs::write(&file, b"{ \"schema_version\": 3, garbage").unwrap();
            let found = look(&dir, &file).unwrap();
            assert!(found.damage.is_some());
            assert_eq!(&found.restore().unwrap(), whole, "the right cut");
            assert_eq!(&store::read_project(&file).unwrap(), whole);
        }
        let kept = std::fs::read_dir(folder(&dir)).unwrap().filter(|entry| {
            let path = entry.as_ref().unwrap().path();
            path.extension().is_some_and(|e| e == "damaged")
                && std::fs::read(path).unwrap().ends_with(b"garbage")
        });
        assert_eq!(kept.count(), 2, "the damaged files are kept");
        let back = store::load_checkpoint(&dir, checkpoint.id, &project).map_err(|e| e.len());
        assert!(back.is_err(), "its media was never written here");
        assert_eq!(store::checkpoints(&dir).len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn newer_and_locked_files_are_never_written_over() {
        let (dir, project) = saved("North");
        let file = dir.join("project.json");
        let newer = String::from_utf8(project.to_json().unwrap())
            .unwrap()
            .replacen(&cueframe_core::SCHEMA_VERSION.to_string(), "9999", 1);
        std::fs::write(&file, &newer).unwrap();
        assert!(look(&dir, &file).is_none());
        assert!(store::save(&dir, &project).unwrap_err().contains("newer"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), newer);

        std::fs::write(&file, project.to_json().unwrap()).unwrap();
        let mut locked = std::fs::metadata(&file).unwrap().permissions();
        let open = locked.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(&file, locked).unwrap();
        let mut later = project.clone();
        later.title = "Later".into();
        assert!(store::save(&dir, &later).unwrap_err().contains("locked"));
        assert_eq!(store::read_project(&file).unwrap(), project);
        std::fs::set_permissions(&file, open).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_copy_carries_its_media_and_leaves_nothing_when_it_fails() {
        let (dir, project) = saved("North");
        let place = std::env::temp_dir().join(format!("cueframe-copy-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&place).unwrap();
        std::fs::create_dir(store::media_dir(&dir).join("wind.wav")).unwrap();
        assert!(store::save_copy(&dir, &project, &place).is_err());
        assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);
        std::fs::remove_dir(store::media_dir(&dir).join("wind.wav")).unwrap();
        std::fs::write(store::media_dir(&dir).join("wind.wav"), b"whoosh").unwrap();
        let copy = store::save_copy(&dir, &project, &place).unwrap();
        let opened = store::read_project(&copy.join("project.json")).unwrap();
        assert_eq!(
            (&opened.tracks, &opened.assets),
            (&project.tracks, &project.assets)
        );
        assert_eq!(
            std::fs::read(store::media_dir(&copy).join("wind.wav")).unwrap(),
            b"whoosh"
        );
        std::fs::remove_dir_all(dir).unwrap();
        std::fs::remove_dir_all(place).unwrap();
    }
}

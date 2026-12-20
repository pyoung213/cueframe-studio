//! What changed between two versions of a project, found by stable IDs and grouped by scene, so
//! a person or an agent can read a draft without replaying it. A clip that keeps its ID was
//! moved or trimmed; a clip with a new ID was added, so moving a scene never reads as deleting
//! and recreating its media. Identical versions report nothing.

use std::collections::BTreeMap;

use serde::Serialize;
use uuid::Uuid;

use crate::{Clip, Micros, Project, Track};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Clip,
    Scene,
    Track,
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Removed,
    Moved,
    Trimmed,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    pub what: What,
    pub kind: Kind,
    /// The clip, scene or track changed; several for a group of clips shifted together.
    pub ids: Vec<Uuid>,
    /// Where on the timeline: the new position, or the old one for something removed.
    pub start_us: Micros,
    pub end_us: Micros,
    /// How much longer (positive) or shorter the item became.
    pub duration_delta_us: i64,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SceneChanges {
    /// `None` for changes outside every scene or to the whole project.
    pub scene: Option<Uuid>,
    pub name: String,
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub duration_before_us: Micros,
    pub duration_after_us: Micros,
    pub duration_delta_us: i64,
    pub count: usize,
    pub scenes: Vec<SceneChanges>,
}

impl Summary {
    /// One line for a status bar: "3 changes in 2 scenes · 4.0 s shorter".
    pub fn headline(&self) -> String {
        if self.count == 0 {
            return "No changes".into();
        }
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let scenes = self.scenes.iter().filter(|s| s.scene.is_some()).count();
        let mut parts = vec![format!("{} change{}", self.count, plural(self.count))];
        if scenes > 0 {
            parts.push(format!("in {scenes} scene{}", plural(scenes)));
        }
        let mut line = parts.join(" ");
        if self.duration_delta_us != 0 {
            let word = if self.duration_delta_us < 0 {
                "shorter"
            } else {
                "longer"
            };
            line = format!("{line} · {} {word}", seconds(self.duration_delta_us));
        }
        line
    }
}

fn seconds(us: i64) -> String {
    format!("{:.1} s", us.unsigned_abs() as f64 / 1e6)
}

fn delta(after: Micros, before: Micros) -> i64 {
    i64::try_from(after).unwrap_or(i64::MAX) - i64::try_from(before).unwrap_or(i64::MAX)
}

fn clips(project: &Project) -> BTreeMap<Uuid, (&Track, &Clip)> {
    project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(move |c| (c.id, (t, c))))
        .collect()
}

fn clip_name(project: &Project, clip: &Clip) -> String {
    if let Some(label) = &clip.label {
        return label.clone();
    }
    if let Some(performance) = &clip.performance {
        let text = performance.plain_text();
        let first: String = text
            .split_whitespace()
            .take(6)
            .collect::<Vec<_>>()
            .join(" ");
        return format!("“{first}”");
    }
    project
        .asset(clip.asset_id)
        .map_or_else(|| "a clip".into(), |a| a.name.clone())
}

fn change(what: What, kind: Kind, id: Uuid, range: (Micros, Micros), text: String) -> Change {
    Change {
        what,
        kind,
        ids: vec![id],
        start_us: range.0,
        end_us: range.1,
        duration_delta_us: 0,
        description: text,
    }
}

/// Every change from `before` to `after`, grouped by the scene it lands in.
pub fn summarize(before: &Project, after: &Project) -> Summary {
    let mut found = clip_changes(before, after);
    found.extend(scene_changes(before, after));
    found.extend(track_changes(before, after));
    found.extend(project_changes(before, after));

    let mut scenes: Vec<SceneChanges> = Vec::new();
    for (change, removed) in found {
        let side = if removed { before } else { after };
        let scene = match change.what {
            What::Scene => change.ids.first().copied(),
            What::Clip => side.scene_at(change.start_us).map(|s| s.id),
            What::Track | What::Project => None,
        };
        let name = scene
            .and_then(|id| side.scene(id).or_else(|_| before.scene(id)).ok())
            .map_or_else(|| "Outside scenes".into(), |s| s.name.clone());
        match scenes.iter_mut().find(|s| s.scene == scene) {
            Some(group) => group.changes.push(change),
            None => scenes.push(SceneChanges {
                scene,
                name,
                changes: vec![change],
            }),
        }
    }
    // Scenes in timeline order, the rest last.
    scenes.sort_by_key(|group| {
        group.scene.map_or((1, 0), |id| {
            let start = after.scene(id).or_else(|_| before.scene(id));
            (0, start.map_or(0, |s| s.start_us))
        })
    });
    for group in &mut scenes {
        // What went before what replaced it.
        group
            .changes
            .sort_by_key(|c| (c.start_us, c.kind != Kind::Removed));
    }
    Summary {
        duration_before_us: before.duration_us(),
        duration_after_us: after.duration_us(),
        duration_delta_us: delta(after.duration_us(), before.duration_us()),
        count: scenes.iter().map(|s| s.changes.len()).sum(),
        scenes,
    }
}

/// Clip changes, each with whether it describes the earlier project (a removal).
fn clip_changes(before: &Project, after: &Project) -> Vec<(Change, bool)> {
    let (old, new) = (clips(before), clips(after));
    let mut out = Vec::new();
    // Clips that only moved, by how far, to report a ripple as one change.
    let mut shifted: BTreeMap<i64, Vec<(Uuid, Micros, Micros)>> = BTreeMap::new();
    for (id, (track, clip)) in &new {
        let range = (clip.start_us, clip.end_us());
        let name = clip_name(after, clip);
        let Some((old_track, was)) = old.get(id) else {
            // Part of a clip that was split keeps the original's media and source.
            let split = old.values().any(|(t, c)| {
                t.id == track.id
                    && c.asset_id == clip.asset_id
                    && clip.source_in_us >= c.source_in_us
                    && clip.source_in_us + clip.source_len() <= c.source_in_us + c.source_len()
            });
            let text = if split {
                format!("Split off part of {name} on {}", track.name)
            } else {
                format!("Added {name} on {}", track.name)
            };
            out.push((
                Change {
                    duration_delta_us: delta(clip.duration_us, 0),
                    ..change(What::Clip, Kind::Added, *id, range, text)
                },
                false,
            ));
            continue;
        };
        let length = delta(clip.duration_us, was.duration_us);
        if length != 0 || clip.source_in_us != was.source_in_us {
            let text = format!(
                "Trimmed {name} from {} to {}",
                seconds(delta(was.duration_us, 0)),
                seconds(delta(clip.duration_us, 0))
            );
            out.push((
                Change {
                    duration_delta_us: length,
                    ..change(What::Clip, Kind::Trimmed, *id, range, text)
                },
                false,
            ));
        } else if old_track.id != track.id {
            let text = format!("Moved {name} to {}", track.name);
            out.push((change(What::Clip, Kind::Moved, *id, range, text), false));
        } else if clip.start_us != was.start_us {
            let by = delta(clip.start_us, was.start_us);
            // A clip that travelled with its scene is part of that scene's move.
            let with_scene = after.scene_at(clip.start_us).is_some_and(|scene| {
                before.scene(scene.id).is_ok_and(|old_scene| {
                    delta(scene.start_us, old_scene.start_us) == by
                        && was.start_us >= old_scene.start_us
                        && was.start_us < old_scene.end_us
                })
            });
            if !with_scene {
                shifted.entry(by).or_default().push((*id, range.0, range.1));
            }
        }
        if let Some(text) = settings_changed(&name, was, clip) {
            out.push((change(What::Clip, Kind::Changed, *id, range, text), false));
        }
    }
    for (by, group) in shifted {
        let direction = if by < 0 { "earlier" } else { "later" };
        let start = group.iter().map(|g| g.1).min().unwrap_or(0);
        let end = group.iter().map(|g| g.2).max().unwrap_or(0);
        let text = if let [(id, ..)] = group[..] {
            let name = new
                .get(&id)
                .map_or_else(String::new, |(_, c)| clip_name(after, c));
            format!("Moved {name} {} {direction}", seconds(by))
        } else {
            format!("Shifted {} clips {} {direction}", group.len(), seconds(by))
        };
        out.push((
            Change {
                ids: group.iter().map(|g| g.0).collect(),
                ..change(What::Clip, Kind::Moved, Uuid::nil(), (start, end), text)
            },
            false,
        ));
    }
    for (id, (track, clip)) in &old {
        if !new.contains_key(id) {
            let text = format!("Removed {} from {}", clip_name(before, clip), track.name);
            out.push((
                Change {
                    duration_delta_us: -delta(clip.duration_us, 0),
                    ..change(
                        What::Clip,
                        Kind::Removed,
                        *id,
                        (clip.start_us, clip.end_us()),
                        text,
                    )
                },
                true,
            ));
        }
    }
    out
}

/// A clip's sound, look or words changing in place.
fn settings_changed(name: &str, was: &Clip, now: &Clip) -> Option<String> {
    let mut what = Vec::new();
    if (was.gain_db - now.gain_db).abs() > f32::EPSILON {
        what.push(format!("volume {:+.1} dB", now.gain_db));
    }
    if was.curves != now.curves {
        what.push("parameter automation".to_owned());
    }
    if was.bypassed != now.bypassed {
        what.push("automation bypass".to_owned());
    }
    if was.automation != now.automation {
        what.push("volume automation".to_owned());
    }
    if (was.fade_in_us, was.fade_out_us) != (now.fade_in_us, now.fade_out_us) {
        what.push("fades".to_owned());
    }
    if was.join.map(|join| join.fade) != now.join.map(|join| join.fade) {
        what.push("crossfade".to_owned());
    }
    if was.performance != now.performance
        || was.direction != now.direction
        || was.voice_id != now.voice_id
    {
        what.push("narration".to_owned());
    }
    if was.label != now.label || was.color != now.color {
        what.push("label".to_owned());
    }
    if was.link != now.link {
        what.push("link".to_owned());
    }
    (!what.is_empty()).then(|| format!("Changed {name}: {}", what.join(", ")))
}

fn scene_changes(before: &Project, after: &Project) -> Vec<(Change, bool)> {
    let mut out = Vec::new();
    for (index, scene) in after.scenes.iter().enumerate() {
        let range = (scene.start_us, scene.end_us);
        let Some((old_index, was)) = before
            .scenes
            .iter()
            .enumerate()
            .find(|(_, s)| s.id == scene.id)
        else {
            let text = format!("Added scene “{}”", scene.name);
            out.push((
                change(What::Scene, Kind::Added, scene.id, range, text),
                false,
            ));
            continue;
        };
        let length = delta(scene.end_us - scene.start_us, was.end_us - was.start_us);
        if old_index != index {
            let text = format!(
                "Moved scene “{}” from position {} to {}",
                scene.name,
                old_index + 1,
                index + 1
            );
            out.push((
                change(What::Scene, Kind::Moved, scene.id, range, text),
                false,
            ));
        }
        if length != 0 {
            let text = format!(
                "Scene “{}” is {} {}",
                scene.name,
                seconds(length),
                if length < 0 { "shorter" } else { "longer" }
            );
            out.push((
                Change {
                    duration_delta_us: length,
                    ..change(What::Scene, Kind::Trimmed, scene.id, range, text)
                },
                false,
            ));
        }
        if was.name != scene.name {
            let text = format!("Renamed scene “{}” to “{}”", was.name, scene.name);
            out.push((
                change(What::Scene, Kind::Changed, scene.id, range, text),
                false,
            ));
        }
    }
    for scene in &before.scenes {
        if after.scene(scene.id).is_err() {
            let text = format!("Removed scene marker “{}”", scene.name);
            let range = (scene.start_us, scene.end_us);
            out.push((
                change(What::Scene, Kind::Removed, scene.id, range, text),
                true,
            ));
        }
    }
    out
}

fn track_changes(before: &Project, after: &Project) -> Vec<(Change, bool)> {
    let mut out = Vec::new();
    let whole = (0, after.duration_us());
    for track in &after.tracks {
        let Some(was) = before.tracks.iter().find(|t| t.id == track.id) else {
            let text = format!("Added track {}", track.name);
            out.push((
                change(What::Track, Kind::Added, track.id, whole, text),
                false,
            ));
            continue;
        };
        let mut what = Vec::new();
        if was.name != track.name {
            what.push(format!("renamed from {}", was.name));
        }
        if was.muted != track.muted {
            what.push(if track.muted { "muted" } else { "unmuted" }.to_owned());
        }
        if (was.gain_db - track.gain_db).abs() > f32::EPSILON {
            what.push(format!("volume {:+.1} dB", track.gain_db));
        }
        if (was.de_ess - track.de_ess).abs() > f32::EPSILON {
            what.push("de-esser".to_owned());
        }
        if was.voice_cleanup != track.voice_cleanup {
            what.push("noise and breaths".to_owned());
        }
        if was.tone != track.tone || was.preset_tone != track.preset_tone {
            what.push("tone".to_owned());
        }
        if was.effects != track.effects {
            what.push(track.effects.as_ref().map_or_else(
                || "tone knobs".to_owned(),
                |effects| format!("{} effects", effects.preset.name()),
            ));
        }
        if !what.is_empty() {
            let text = format!("Changed track {}: {}", track.name, what.join(", "));
            out.push((
                change(What::Track, Kind::Changed, track.id, whole, text),
                false,
            ));
        }
    }
    let order = |p: &Project| p.tracks.iter().map(|t| t.id).collect::<Vec<_>>();
    let kept: Vec<Uuid> = order(before)
        .into_iter()
        .filter(|id| after.tracks.iter().any(|t| t.id == *id))
        .collect();
    let now: Vec<Uuid> = order(after)
        .into_iter()
        .filter(|id| kept.contains(id))
        .collect();
    if kept != now {
        let text = "Reordered tracks".to_owned();
        out.push((
            change(What::Track, Kind::Moved, Uuid::nil(), whole, text),
            false,
        ));
    }
    for track in &before.tracks {
        if !after.tracks.iter().any(|t| t.id == track.id) {
            let text = format!("Removed track {}", track.name);
            let range = (0, before.duration_us());
            out.push((
                change(What::Track, Kind::Removed, track.id, range, text),
                true,
            ));
        }
    }
    out
}

fn project_changes(before: &Project, after: &Project) -> Vec<(Change, bool)> {
    let whole = (0, after.duration_us());
    let mut what = Vec::new();
    if before.title != after.title {
        what.push(format!("Renamed the project to “{}”", after.title));
    }
    if before.caption_style != after.caption_style {
        what.push("Changed the caption style".to_owned());
    }
    if before.aspect != after.aspect {
        what.push(format!(
            "Reframed the cut as {}",
            after.aspect.name().to_lowercase()
        ));
    }
    if before.dub != after.dub
        && let Some(language) = &after.dub
    {
        what.push(format!("Made the cut a {language} dub"));
    }
    if before.pronunciations != after.pronunciations {
        what.push("Changed the pronunciation list".to_owned());
    }
    if before.delivery != after.delivery {
        what.push(format!(
            "Changed the narration delivery to {}",
            after.delivery.name().to_lowercase()
        ));
    }
    if before.caption_corrections != after.caption_corrections {
        what.push("Corrected caption wording".to_owned());
    }
    let added = after
        .assets
        .iter()
        .filter(|a| !before.assets.iter().any(|b| b.id == a.id))
        .count();
    if added > 0 {
        what.push(format!(
            "Imported {added} media file{}",
            if added == 1 { "" } else { "s" }
        ));
    }
    what.into_iter()
        .map(|text| {
            (
                change(What::Project, Kind::Changed, Uuid::nil(), whole, text),
                false,
            )
        })
        .collect()
}

/// The time in `to` showing the same content as `at` in `from`, found through clips that keep
/// their IDs (or split parts of them) so it holds across ripple cuts and scene moves. Without
/// shared content there, it falls back to the end of the last shared clip before `at`.
pub fn matching_time(from: &Project, to: &Project, at: Micros) -> Micros {
    let source_time = |clip: &Clip, at: Micros| clip.source_at(at);
    let find = |track: Uuid, clip: &Clip, source: Micros| {
        let lane = to.tracks.iter().find(|t| t.id == track)?;
        let covers =
            |c: &&Clip| source >= c.source_in_us && source < c.source_in_us + c.source_len();
        let same = lane.clips.iter().find(|c| c.id == clip.id);
        // The same clip, or a part split from it, still holding this moment of the source.
        if let Some(found) = same.filter(covers).or_else(|| {
            lane.clips
                .iter()
                .find(|c| c.asset_id == clip.asset_id && covers(c))
        }) {
            return Some(found.timeline_at(source));
        }
        // The same clip, trimmed so this moment is gone: where what is left of it begins or ends.
        let kept = same?;
        Some(if source < kept.source_in_us {
            kept.start_us
        } else {
            kept.end_us()
        })
    };
    for track in &from.tracks {
        if let Some(clip) = track
            .clips
            .iter()
            .find(|c| c.start_us <= at && at < c.end_us())
            && let Some(time) = find(track.id, clip, source_time(clip, at))
        {
            return time;
        }
    }
    let shared = clips(from)
        .into_values()
        .filter(|(_, c)| c.end_us() <= at)
        .filter_map(|(t, c)| {
            let end = c.end_us().saturating_sub(1).max(c.start_us);
            find(t.id, c, source_time(c, end)).map(|time| (c.end_us(), time + 1))
        })
        .max_by_key(|(end, _)| *end);
    shared.map_or(at.min(to.duration_us()), |(_, time)| time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Media};

    const S: Micros = 1_000_000;

    /// Two scenes of one clip each on the narration lane, plus a music bed outside them.
    fn two_scenes() -> (Project, Uuid, [Uuid; 2]) {
        let mut project = Project::new("Diff");
        let lane = project.tracks[1].id;
        let mut ids = [Uuid::nil(); 2];
        for (i, name) in ["Intro", "Demo"].into_iter().enumerate() {
            let start = i as Micros * 4 * S;
            ids[i] = project
                .insert_clip(
                    lane,
                    Media::Audio,
                    Clip::new(Uuid::new_v4(), start, 0, 4 * S),
                )
                .unwrap();
            project
                .apply(Command::AddScene {
                    name: name.into(),
                    start_us: start,
                    end_us: start + 4 * S,
                    id: None,
                })
                .unwrap();
        }
        (project, lane, ids)
    }

    fn kinds(summary: &Summary) -> Vec<(What, Kind)> {
        summary
            .scenes
            .iter()
            .flat_map(|s| s.changes.iter().map(|c| (c.what, c.kind)))
            .collect()
    }

    #[test]
    fn moving_a_scene_is_not_deleting_and_recreating_its_media() {
        let (before, lane, ids) = two_scenes();
        assert_eq!(
            summarize(&before, &before).count,
            0,
            "no-op reports nothing"
        );

        let mut moved = before.clone();
        let demo = moved.scenes[1].id;
        moved
            .apply(Command::MoveScene {
                scene: demo,
                index: 0,
            })
            .unwrap();
        let summary = summarize(&before, &moved);
        assert_eq!(
            kinds(&summary),
            vec![(What::Scene, Kind::Moved), (What::Scene, Kind::Moved)],
            "both scenes swap places and their clips travel with them: {summary:#?}"
        );
        assert_eq!(summary.duration_delta_us, 0);

        // Deleting and recreating the same media is a removal and an addition.
        let mut recreated = before.clone();
        recreated
            .apply(Command::Delete {
                track: lane,
                clip: ids[0],
            })
            .unwrap();
        recreated
            .insert_clip(lane, Media::Audio, Clip::new(Uuid::new_v4(), 0, 0, 4 * S))
            .unwrap();
        let summary = summarize(&before, &recreated);
        assert_eq!(
            kinds(&summary),
            vec![(What::Clip, Kind::Removed), (What::Clip, Kind::Added)]
        );
        assert_eq!(summary.scenes.len(), 1);
        assert_eq!(summary.scenes[0].name, "Intro");
    }

    #[test]
    fn unrelated_changes_stay_separate_and_report_ranges_and_deltas() {
        let (before, lane, ids) = two_scenes();
        let mut after = before.clone();
        after
            .apply(Command::Trim {
                track: lane,
                clip: ids[1],
                start_us: 4 * S,
                end_us: 7 * S,
            })
            .unwrap();
        after
            .apply(Command::ClipGain {
                track: lane,
                clip: ids[0],
                gain_db: -3.0,
            })
            .unwrap();
        after
            .apply(Command::RenameScene {
                scene: after.scenes[0].id,
                name: "Hello".into(),
            })
            .unwrap();
        let summary = summarize(&before, &after);
        assert_eq!(summary.scenes.len(), 2, "{summary:#?}");
        let intro = &summary.scenes[0];
        assert_eq!(intro.name, "Hello");
        assert_eq!(intro.changes.len(), 2, "gain and rename stay separate");
        let demo = &summary.scenes[1];
        let trim = &demo.changes[0];
        assert_eq!(
            (trim.kind, trim.duration_delta_us),
            (Kind::Trimmed, -(S as i64))
        );
        assert_eq!((trim.start_us, trim.end_us), (4 * S, 7 * S));
        assert_eq!(summary.duration_delta_us, -(S as i64));
        assert_eq!(summary.headline(), "3 changes in 2 scenes · 1.0 s shorter");

        // A ripple that shifts several clips reads as one change, not one per clip.
        let mut base = Project::new("Ripple");
        let lane = base.tracks[1].id;
        for start in [0, 4, 8] {
            base.insert_clip(
                lane,
                Media::Audio,
                Clip::new(Uuid::new_v4(), start * S, 0, 4 * S),
            )
            .unwrap();
        }
        let mut rippled = base.clone();
        rippled
            .apply(Command::RippleDelete {
                start_us: 0,
                end_us: S,
                tracks: None,
            })
            .unwrap();
        let summary = summarize(&base, &rippled);
        assert_eq!(
            kinds(&summary),
            vec![(What::Clip, Kind::Trimmed), (What::Clip, Kind::Moved)],
            "{summary:#?}"
        );
        assert_eq!(summary.scenes[0].changes[1].ids.len(), 2);
        assert_eq!(
            summary.scenes[0].changes[1].description,
            "Shifted 2 clips 1.0 s earlier"
        );
    }

    #[test]
    fn toggling_versions_lands_on_the_same_content_after_ripples_and_moves() {
        let (before, lane, ids) = two_scenes();
        // Cut the first second of Intro: everything after it plays a second earlier.
        let mut after = before.clone();
        after
            .apply(Command::RippleDelete {
                start_us: 0,
                end_us: S,
                tracks: None,
            })
            .unwrap();
        assert_eq!(
            matching_time(&before, &after, 5 * S),
            4 * S,
            "Demo's content"
        );
        assert_eq!(matching_time(&after, &before, 4 * S), 5 * S, "and back");
        assert_eq!(
            matching_time(&before, &after, 2 * S),
            S,
            "Intro's surviving part"
        );
        // Content that was cut lands where the cut closed up.
        assert_eq!(matching_time(&before, &after, S / 2), 0);

        // After a scene move the same words are found in their new place.
        let mut moved = before.clone();
        let demo = moved.scenes[1].id;
        moved
            .apply(Command::MoveScene {
                scene: demo,
                index: 0,
            })
            .unwrap();
        assert_eq!(matching_time(&before, &moved, 5 * S), S);
        assert_eq!(matching_time(&before, &moved, S), 5 * S);
        let _ = (lane, ids);
    }
}

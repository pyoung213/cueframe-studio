//! An editorial check of the timeline: things a viewer would notice or an export would fail on.
//! It only reports; nothing here changes the project. Each finding names where it is, how bad
//! it is and the measurement behind it.

use serde::Serialize;
use uuid::Uuid;

use crate::{Media, Micros, Project, TrackKind};

/// Silence and black shorter than this read as a pause, not a hole.
pub const GAP_US: Micros = 500_000;
/// A shot shorter than this flashes past.
pub const FLASH_US: Micros = 400_000;
/// Comfortable caption reading speed, in characters per second.
pub const MAX_CPS: f64 = 20.0;
/// The shortest time a caption should stay up.
pub const MIN_CAPTION_US: Micros = 800_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Worth a look; export works.
    Warning,
    /// Export would fail or leave something out.
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Gap,
    MissingMedia,
    NarrationOverrun,
    AbruptCut,
    FlashFrame,
    CaptionSpeed,
    /// A camera focus target no longer fits the cut's shape.
    Framing,
    /// A dubbed cut's line still has its original words.
    Untranslated,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Measurement {
    pub name: &'static str,
    pub value: f64,
    pub limit: f64,
    pub unit: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finding {
    pub check: Check,
    pub severity: Severity,
    pub scene: Option<Uuid>,
    pub scene_name: Option<String>,
    pub start_us: Micros,
    pub end_us: Micros,
    pub message: String,
    pub measurement: Measurement,
}

fn seconds(us: Micros) -> f64 {
    us as f64 / 1e6
}

impl Project {
    /// Every finding, earliest first, errors before warnings at the same time. `missing` lists
    /// assets whose files the caller could not find on disk.
    pub fn issues(&self, missing: &[Uuid]) -> Vec<Finding> {
        let mut found = Vec::new();
        self.missing_media(missing, &mut found);
        self.gaps(&mut found);
        self.overruns(&mut found);
        self.cuts(&mut found);
        self.caption_speed(&mut found);
        self.framing(&mut found);
        self.untranslated(&mut found);
        for finding in &mut found {
            if let Some(scene) = self.scene_at(finding.start_us) {
                finding.scene = Some(scene.id);
                finding.scene_name = Some(scene.name.clone());
            }
        }
        found.sort_by_key(|f| (f.start_us, std::cmp::Reverse(f.severity)));
        found
    }

    fn finding(
        check: Check,
        severity: Severity,
        (start_us, end_us): (Micros, Micros),
        message: String,
        measurement: Measurement,
    ) -> Finding {
        Finding {
            check,
            severity,
            scene: None,
            scene_name: None,
            start_us,
            end_us,
            message,
            measurement,
        }
    }

    fn missing_media(&self, missing: &[Uuid], found: &mut Vec<Finding>) {
        for track in &self.tracks {
            for clip in &track.clips {
                let asset = self.asset(clip.asset_id);
                let name = asset.map_or("A clip's media", |a| a.name.as_str());
                if asset.is_none() || missing.contains(&clip.asset_id) {
                    found.push(Self::finding(
                        Check::MissingMedia,
                        Severity::Error,
                        (clip.start_us, clip.end_us()),
                        format!("{name} on {} is missing; export would fail.", track.name),
                        Measurement {
                            name: "files found",
                            value: 0.0,
                            limit: 1.0,
                            unit: "",
                        },
                    ));
                }
            }
        }
    }

    /// Stretches with no clip on any lane, and black under sound when the project has picture.
    fn gaps(&self, found: &mut Vec<Finding>) {
        let end = self.duration_us();
        let covered = |media: Option<Media>| {
            let mut spans: Vec<(Micros, Micros)> = self
                .tracks
                .iter()
                .filter(|t| media.is_none_or(|m| t.kind.media() == m))
                .flat_map(|t| t.clips.iter().map(|c| (c.start_us, c.end_us())))
                .collect();
            spans.sort_unstable();
            let mut holes = Vec::new();
            let mut at = 0;
            for (start, stop) in spans {
                if start > at {
                    holes.push((at, start));
                }
                at = at.max(stop);
            }
            if at < end {
                holes.push((at, end));
            }
            holes
        };
        let empty = covered(None);
        for &(start, stop) in &empty {
            if stop - start >= GAP_US {
                found.push(Self::finding(
                    Check::Gap,
                    Severity::Warning,
                    (start, stop),
                    format!("{:.1} s of silence and black.", seconds(stop - start)),
                    Measurement {
                        name: "gap",
                        value: seconds(stop - start),
                        limit: seconds(GAP_US),
                        unit: "s",
                    },
                ));
            }
        }
        let has_picture = self
            .tracks
            .iter()
            .any(|t| t.kind == TrackKind::Video && !t.clips.is_empty());
        if !has_picture {
            return;
        }
        for (start, stop) in covered(Some(Media::Video)) {
            // Only the parts where sound keeps going; silence and black is reported above.
            let mut pieces = vec![(start, stop)];
            for &(a, b) in &empty {
                pieces = pieces
                    .into_iter()
                    .flat_map(|(s, e)| {
                        if b <= s || a >= e {
                            vec![(s, e)]
                        } else {
                            vec![(s, a.max(s)), (b.min(e), e)]
                        }
                    })
                    .filter(|(s, e)| e > s)
                    .collect();
            }
            for (start, stop) in pieces {
                if stop - start >= GAP_US {
                    found.push(Self::finding(
                        Check::Gap,
                        Severity::Warning,
                        (start, stop),
                        format!(
                            "{:.1} s with no picture while sound plays.",
                            seconds(stop - start)
                        ),
                        Measurement {
                            name: "black",
                            value: seconds(stop - start),
                            limit: seconds(GAP_US),
                            unit: "s",
                        },
                    ));
                }
            }
        }
    }

    /// Narration that keeps talking after its scene ends.
    fn overruns(&self, found: &mut Vec<Finding>) {
        for track in self
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Narration)
        {
            for clip in &track.clips {
                let Some(scene) = self.scene_at(clip.start_us) else {
                    continue;
                };
                if clip.end_us() > scene.end_us {
                    let over = clip.end_us() - scene.end_us;
                    found.push(Self::finding(
                        Check::NarrationOverrun,
                        Severity::Warning,
                        (scene.end_us, clip.end_us()),
                        format!(
                            "Narration runs {:.1} s past the end of “{}”.",
                            seconds(over),
                            scene.name
                        ),
                        Measurement {
                            name: "overrun",
                            value: seconds(over),
                            limit: 0.0,
                            unit: "s",
                        },
                    ));
                }
            }
        }
    }

    /// Music (not footage sound linked to its picture) that starts or stops mid-project with no
    /// fade, and shots that flash past.
    fn cuts(&self, found: &mut Vec<Finding>) {
        let end = self.duration_us();
        for track in &self.tracks {
            let splices = self.splices(track);
            for clip in &track.clips {
                let range = (clip.start_us, clip.end_us());
                let flat = clip.bypassed.contains(&crate::Parameter::Volume);
                // Sound linked to picture cuts with it; only free-standing music needs fades.
                if track.kind == TrackKind::Music && clip.link.is_none() {
                    let edges = [
                        (
                            clip.start_us > 0
                                && splices.iter().all(|splice| splice.right != clip.id)
                                && (flat
                                    || clip.fade_in_us == 0
                                        && crate::gain_at(&clip.automation, clip.source_in_us)
                                            > 0.0),
                            "starts",
                            clip.start_us,
                        ),
                        (
                            clip.end_us() < end
                                && splices.iter().all(|splice| splice.left != clip.id)
                                && (flat
                                    || clip.fade_out_us == 0
                                        && crate::gain_at(
                                            &clip.automation,
                                            clip.source_at(clip.end_us()),
                                        ) > 0.0),
                            "stops",
                            clip.end_us(),
                        ),
                    ];
                    for (abrupt, word, at) in edges {
                        if abrupt {
                            found.push(Self::finding(
                                Check::AbruptCut,
                                Severity::Warning,
                                (at, at),
                                format!("Music {word} with no fade on {}.", track.name),
                                Measurement {
                                    name: "fade",
                                    value: 0.0,
                                    limit: 0.05,
                                    unit: "s",
                                },
                            ));
                        }
                    }
                }
                if track.kind == TrackKind::Video && clip.duration_us < FLASH_US {
                    found.push(Self::finding(
                        Check::FlashFrame,
                        Severity::Warning,
                        range,
                        format!("A {:.2} s shot flashes past.", seconds(clip.duration_us)),
                        Measurement {
                            name: "shot length",
                            value: seconds(clip.duration_us),
                            limit: seconds(FLASH_US),
                            unit: "s",
                        },
                    ));
                }
            }
        }
    }

    /// Clips whose focus targets were cut off when the cut was reframed.
    fn framing(&self, found: &mut Vec<Finding>) {
        for (_, _, start, end) in self.framing_to_check() {
            found.push(Self::finding(
                Check::Framing,
                Severity::Warning,
                (start, end),
                format!(
                    "A camera focus no longer fits the {} frame; adjust this clip's framing.",
                    self.aspect.name().to_lowercase()
                ),
                Measurement {
                    name: "focus targets cut off",
                    value: 1.,
                    limit: 0.,
                    unit: "clips",
                },
            ));
        }
    }

    /// Lines of a dubbed cut still in the original language, at their take if they have one.
    fn untranslated(&self, found: &mut Vec<Finding>) {
        let Some(language) = &self.dub else { return };
        for turn in self.turns.iter().filter(|t| t.is_untranslated()) {
            let at = self
                .turn_clip(turn.id)
                .map_or((0, 0), |(_, clip)| (clip.start_us, clip.end_us()));
            found.push(Self::finding(
                Check::Untranslated,
                Severity::Warning,
                at,
                format!(
                    "“{}” is not translated to {language} yet; its original take plays until it is.",
                    turn.performance.plain_text().chars().take(60).collect::<String>()
                ),
                Measurement {
                    name: "untranslated lines",
                    value: 1.,
                    limit: 0.,
                    unit: "lines",
                },
            ));
        }
    }

    /// Captions too fast to read, or up too briefly.
    fn caption_speed(&self, found: &mut Vec<Finding>) {
        let (cues, _) = self.captions();
        for cue in cues {
            let length = cue.end_us.saturating_sub(cue.start_us).max(1);
            let chars = cue.text.chars().filter(|c| !c.is_whitespace()).count();
            let cps = chars as f64 / seconds(length);
            let range = (cue.start_us, cue.end_us);
            if cps > MAX_CPS {
                found.push(Self::finding(
                    Check::CaptionSpeed,
                    Severity::Warning,
                    range,
                    format!("Caption needs {cps:.0} characters a second to read."),
                    Measurement {
                        name: "reading speed",
                        value: cps,
                        limit: MAX_CPS,
                        unit: "chars/s",
                    },
                ));
            } else if length < MIN_CAPTION_US {
                found.push(Self::finding(
                    Check::CaptionSpeed,
                    Severity::Warning,
                    range,
                    format!("Caption is up for only {:.2} s.", seconds(length)),
                    Measurement {
                        name: "caption time",
                        value: seconds(length),
                        limit: seconds(MIN_CAPTION_US),
                        unit: "s",
                    },
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Asset, AssetKind, Clip, Command};

    const S: Micros = 1_000_000;

    fn asset(project: &mut Project, kind: AssetKind, name: &str) -> Uuid {
        let id = Uuid::new_v4();
        project
            .add_asset(Asset {
                id,
                name: name.into(),
                file: format!("{id}.bin"),
                kind,
                duration_us: Some(60 * S),
                sound: None,
            })
            .unwrap();
        id
    }

    #[test]
    fn each_finding_has_a_place_severity_and_measurement_and_nothing_changes() {
        let mut project = Project::new("Check");
        let video = project.tracks[0].id;
        let narration = project.tracks[1].id;
        let music = project.add_track(TrackKind::Music, "Bed").unwrap();
        let picture = asset(&mut project, AssetKind::Video, "screen.mp4");
        let voice = asset(&mut project, AssetKind::Audio, "voice.wav");
        let song = asset(&mut project, AssetKind::Audio, "song.wav");
        project
            .insert_clip(video, Media::Video, Clip::new(picture, 0, 0, 4 * S))
            .unwrap();
        // A 0.2 s flash after the main shot, then black from 4.2 s while narration continues.
        project
            .insert_clip(video, Media::Video, Clip::new(picture, 4 * S, 0, S / 5))
            .unwrap();
        project
            .insert_clip(narration, Media::Audio, Clip::new(voice, S, 0, 5 * S))
            .unwrap();
        project
            .insert_clip(music, Media::Audio, Clip::new(song, 2 * S, 0, 2 * S))
            .unwrap();
        // Nothing at all from 6 s to 8 s, then the song again.
        project
            .insert_clip(music, Media::Audio, Clip::new(song, 8 * S, 0, S))
            .unwrap();
        project
            .apply(Command::AddScene {
                name: "Intro".into(),
                start_us: 0,
                end_us: 5 * S,
                id: None,
            })
            .unwrap();
        let before = project.clone();
        let issues = project.issues(&[song]);
        assert_eq!(project, before, "checking never changes the project");

        let of = |check| issues.iter().filter(move |f| f.check == check);
        let overrun = of(Check::NarrationOverrun).next().unwrap();
        assert_eq!((overrun.start_us, overrun.end_us), (5 * S, 6 * S));
        assert_eq!(overrun.scene_name, None, "it lands after the scene");
        assert!((overrun.measurement.value - 1.0).abs() < 1e-9);

        let flash = of(Check::FlashFrame).next().unwrap();
        assert_eq!(flash.scene_name.as_deref(), Some("Intro"));
        assert!((flash.measurement.value - 0.2).abs() < 1e-9);

        let gaps: Vec<_> = of(Check::Gap).map(|f| (f.start_us, f.end_us)).collect();
        assert_eq!(
            gaps,
            vec![(4 * S + S / 5, 6 * S), (6 * S, 8 * S), (8 * S, 9 * S)]
        );
        assert_eq!(of(Check::Gap).next().unwrap().measurement.name, "black");

        // Two missing song clips are errors; the cut-in music is a warning, not an error.
        let missing: Vec<_> = of(Check::MissingMedia).collect();
        assert_eq!(missing.len(), 2);
        assert!(missing.iter().all(|f| f.severity == Severity::Error));
        assert!(of(Check::AbruptCut).all(|f| f.severity == Severity::Warning));
        assert_eq!(
            of(Check::AbruptCut).count(),
            3,
            "starts at 2 s, stops at 4 s, starts at 8 s"
        );

        // Footage sound linked to its picture cuts with it and needs no fade.
        let mut linked = project.clone();
        let bed = linked.tracks.iter().position(|t| t.id == music).unwrap();
        for clip in &mut linked.tracks[bed].clips {
            clip.link = Some(Uuid::new_v4());
        }
        assert_eq!(
            linked
                .issues(&[])
                .iter()
                .filter(|f| f.check == Check::AbruptCut)
                .count(),
            0
        );

        // Earliest first.
        assert!(issues.windows(2).all(|w| w[0].start_us <= w[1].start_us));
    }
}

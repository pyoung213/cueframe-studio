use super::*;

const S: Micros = 1_000_000;

fn project_with_narration_clip() -> (Project, Uuid, Uuid) {
    let mut project = Project::new("Launch walkthrough");
    let narration = project.tracks[1].id;
    let clip = project
        .insert_clip(
            narration,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 2 * S, 0, 10 * S),
        )
        .unwrap();
    (project, narration, clip)
}

#[test]
fn overlapping_clips_are_refused_and_the_track_is_unchanged() {
    let (mut project, narration, _) = project_with_narration_clip();
    let before = project.clone();
    let err = project.insert_clip(
        narration,
        Media::Audio,
        Clip::new(Uuid::new_v4(), 11 * S, 0, 2 * S),
    );
    assert_eq!(err, Err(EditError::Overlap { track: narration }));
    assert_eq!(project, before);
    // Touching edges are fine.
    project
        .insert_clip(
            narration,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 12 * S, 0, S),
        )
        .unwrap();
}

#[test]
fn video_cannot_land_on_an_audio_track() {
    let (mut project, narration, clip) = project_with_narration_clip();
    let video = project.tracks[0].id;
    assert!(matches!(
        project.insert_clip(narration, Media::Video, Clip::new(Uuid::new_v4(), 0, 0, S)),
        Err(EditError::WrongTrackKind { .. })
    ));
    assert!(matches!(
        project.move_clip(narration, clip, video, 0),
        Err(EditError::WrongTrackKind { .. })
    ));
}

#[test]
fn split_keeps_audio_continuous() {
    let (mut project, narration, clip) = project_with_narration_clip();
    project.tracks[1].clips[0].fade_in_us = S;
    project.tracks[1].clips[0].fade_out_us = 2 * S;
    let right = project.split_clip(narration, clip, 5 * S).unwrap();
    let clips = &project.track(narration).unwrap().clips;
    assert_eq!(
        (
            clips[0].start_us,
            clips[0].duration_us,
            clips[0].fade_in_us,
            clips[0].fade_out_us
        ),
        (2 * S, 3 * S, S, 0)
    );
    assert_eq!(clips[1].id, right);
    assert_eq!(
        (
            clips[1].start_us,
            clips[1].source_in_us,
            clips[1].duration_us
        ),
        (5 * S, 3 * S, 7 * S)
    );
    assert_eq!((clips[1].fade_in_us, clips[1].fade_out_us), (0, 2 * S));
    assert!(
        project.split_clip(narration, clip, 2 * S).is_err(),
        "split at the edge"
    );
}

#[test]
fn trimming_the_start_skips_into_the_source_but_not_before_it() {
    let (mut project, narration, clip) = project_with_narration_clip();
    project.trim_clip(narration, clip, 4 * S, 9 * S).unwrap();
    let trimmed = &project.track(narration).unwrap().clips[0];
    assert_eq!(
        (trimmed.start_us, trimmed.source_in_us, trimmed.duration_us),
        (4 * S, 2 * S, 5 * S)
    );
    let before = project.clone();
    assert!(
        project.trim_clip(narration, clip, S, 9 * S).is_err(),
        "source starts at 2 s"
    );
    assert_eq!(project, before);
}

#[test]
fn a_failed_move_leaves_the_clip_where_it_was() {
    let mut project = Project::new("Mix");
    let music = project.tracks[2].id;
    let recording = project.add_track(TrackKind::Recording, "My voice").unwrap();
    let a = project
        .insert_clip(music, Media::Audio, Clip::new(Uuid::new_v4(), 0, 0, 5 * S))
        .unwrap();
    project
        .insert_clip(
            recording,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 0, 0, 5 * S),
        )
        .unwrap();
    let before = project.clone();
    assert!(project.move_clip(music, a, recording, 2 * S).is_err());
    assert_eq!(project, before);
    project.move_clip(music, a, recording, 5 * S).unwrap();
    assert_eq!(project.track(music).unwrap().clips, vec![]);
    assert_eq!(project.duration_us(), 10 * S);
}

#[test]
fn project_files_round_trip_and_newer_formats_are_refused() {
    let (project, _, _) = project_with_narration_clip();
    let bytes = project.to_json().unwrap();
    assert_eq!(Project::from_json(&bytes).unwrap(), project);

    let mut newer: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    newer["schema_version"] = (SCHEMA_VERSION + 1).into();
    newer["tracks"] = "a shape this build does not know".into();
    let newer = serde_json::to_vec(&newer).unwrap();
    assert_eq!(
        Project::from_json(&newer),
        Err(EditError::UnsupportedSchema(SCHEMA_VERSION + 1))
    );
}

#[test]
fn files_with_overlaps_or_duplicate_ids_are_rejected() {
    let (mut project, _, _) = project_with_narration_clip();
    let mut copy = project.tracks[1].clips[0].clone();
    copy.start_us = 20 * S;
    project.tracks[1].clips.push(copy);
    assert!(Project::from_json(&serde_json::to_vec(&project).unwrap()).is_err());

    project.tracks[1].clips.pop();
    let mut overlapping = project.tracks[1].clips[0].clone();
    overlapping.id = Uuid::new_v4();
    overlapping.start_us += S;
    project.tracks[1].clips.push(overlapping);
    assert!(matches!(
        Project::from_json(&serde_json::to_vec(&project).unwrap()),
        Err(EditError::Overlap { .. })
    ));
}

#[test]
fn files_from_before_the_media_library_still_open() {
    let mut value: serde_json::Value =
        serde_json::from_slice(&Project::new("Old").to_json().unwrap()).unwrap();
    value.as_object_mut().unwrap().remove("assets");
    let project = Project::from_json(value.to_string().as_bytes()).unwrap();
    assert_eq!(project.assets, vec![]);
}

#[test]
fn media_must_stay_inside_the_project() {
    let mut project = Project::new("Media");
    let asset = |file: &str| Asset {
        id: Uuid::new_v4(),
        name: "Song".into(),
        kind: AssetKind::Audio,
        file: file.into(),
        duration_us: Some(S),
        sound: None,
    };
    assert!(project.add_asset(asset("../escape.wav")).is_err());
    assert!(project.add_asset(asset("/etc/passwd")).is_err());
    let song = asset("song.wav");
    project.add_asset(song.clone()).unwrap();
    assert!(project.add_asset(song).is_err());
}

#[test]
fn old_projects_have_no_guessed_voice_and_relinking_keeps_audio() {
    let (project, _, _) = project_with_narration_clip();
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 1.into();
    let mut migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(migrated, project);
    migrated.tracks[1].clips[0].voice_id = Some("missing".into());
    let mut expected = migrated.clone();
    expected.tracks[1].clips[0].voice_id = Some("replacement".into());
    migrated.replace_voice("missing", "replacement").unwrap();
    assert_eq!(
        Project::from_json(&migrated.to_json().unwrap()).unwrap(),
        expected
    );
}

#[test]
fn extreme_cut_positions_are_refused_without_overflow_or_mutation() {
    let (mut project, track, clip) = project_with_narration_clip();
    project.tracks[1].clips[0].source_in_us = S;
    let before = project.clone();
    assert!(project.split_clip(track, clip, Micros::MAX).is_err());
    assert!(
        project
            .trim_clip(track, clip, Micros::MAX - 1, Micros::MAX)
            .is_err()
    );
    assert_eq!(project, before);
    project.tracks[1].clips[0].source_in_us = Micros::MAX;
    assert!(project.validate().is_err());
}

#[test]
fn serialized_timeline_edits_match_typed_edits_and_report_the_new_half() {
    let (mut project, track, clip) = project_with_narration_clip();
    let split = serde_json::json!({"command":"split","track":track,"clip":clip,"at_us":6*S});
    let result = project
        .apply(serde_json::from_value(split).unwrap())
        .unwrap();
    let right = project.tracks[1].clips[1].id;
    assert_eq!(result.created, vec![right]);
    let mut typed = project.clone();
    for command in [
        Command::Trim {
            track,
            clip: right,
            start_us: 7 * S,
            end_us: 10 * S,
        },
        Command::Move {
            track,
            clip: right,
            to: track,
            start_us: 11 * S,
        },
        Command::Delete { track, clip },
    ] {
        let bytes = serde_json::to_vec(&command).unwrap();
        let decoded = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            project.apply(decoded).unwrap(),
            typed.apply(command).unwrap()
        );
        assert_eq!(project, typed);
    }
    let refused = project
        .apply(Command::Move {
            track,
            clip: right,
            to: project.tracks[0].id,
            start_us: 0,
        })
        .unwrap_err();
    assert!(matches!(refused, EditError::WrongTrackKind { .. }));
    assert_eq!(project, typed);
}

#[test]
fn shared_voices_keep_distinct_roles_and_turns_after_reopening() {
    let mut project = Project::new("Dialogue");
    let mut host = Speaker::new("Host".into(), Some("shared".into()));
    let guest = Speaker::new("Guest".into(), host.voice_id.clone());
    host.delivery.pitch_semitones = 2.0;
    project.set_speaker(host.clone()).unwrap();
    project.set_speaker(guest.clone()).unwrap();
    for speaker_id in [host.id, guest.id, host.id] {
        project
            .add_turn(speaker_id, Performance::from_text("Hello"))
            .unwrap();
    }
    host.name = "Presenter".into();
    project.set_speaker(host).unwrap();
    assert_eq!(project.cast[1], guest);
    let before = project.clone();
    assert!(
        project
            .add_turn(Uuid::new_v4(), Performance::from_text("Missing"))
            .is_err()
    );
    assert_eq!(
        Project::from_json(&project.to_json().unwrap()).unwrap(),
        before
    );
}

#[test]
fn migration_uses_explicit_profile_links_only_and_preserves_narration() {
    for version in [1, 2] {
        let (mut project, _, _) = project_with_narration_clip();
        let clip = &mut project.tracks[1].clips[0];
        clip.performance = Some(Performance::from_text("Hello"));
        if version == 2 {
            clip.voice_id = Some("known".into());
        }
        let mut old = serde_json::to_value(&project).unwrap();
        old["schema_version"] = version.into();
        old.as_object_mut().unwrap().remove("cast");
        old.as_object_mut().unwrap().remove("turns");
        let migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        let role = &migrated.cast[0];
        assert_eq!(role.voice_id, project.tracks[1].clips[0].voice_id);
        assert_eq!(migrated.tracks[1].clips[0].speaker_id, Some(role.id));
        assert_eq!(
            Project::from_json(&migrated.to_json().unwrap()).unwrap(),
            migrated
        );
    }
}

#[test]
fn reordering_preserves_the_entire_lane_and_rejected_edits_change_nothing() {
    let (mut project, track, clip) = project_with_narration_clip();
    project.tracks[1].muted = true;
    project.tracks[1].gain_db = -3.0;
    let added = project
        .apply(Command::AddTrack {
            kind: TrackKind::Video,
            name: "Overlay".into(),
            id: None,
        })
        .unwrap()
        .created[0];
    project
        .apply(Command::RenameTrack {
            track,
            name: "Host".into(),
        })
        .unwrap();
    let before = project.clone();
    project
        .apply(Command::ReorderTrack { track, index: 4 })
        .unwrap();
    assert_eq!(project.tracks[4], before.tracks[1]);
    assert!(
        project
            .apply(Command::Move {
                track,
                clip,
                to: added,
                start_us: 0
            })
            .is_err()
    );
    assert!(
        project
            .apply(Command::RenameTrack {
                track,
                name: " ".into()
            })
            .is_err()
    );
    assert!(
        project
            .apply(Command::ReorderTrack { track, index: 5 })
            .is_err()
    );
    project
        .apply(Command::ReorderTrack { track, index: 1 })
        .unwrap();
    assert_eq!(project, before);
}

#[test]
fn alternating_speakers_reuse_lanes_and_replacement_keeps_the_original_slot() {
    let mut project = Project::new("Interview");
    let host = Speaker::new("Host".into(), Some("shared".into()));
    let guest = Speaker::new("Guest".into(), host.voice_id.clone());
    project.set_speaker(host.clone()).unwrap();
    project.set_speaker(guest.clone()).unwrap();
    let take = |speaker: Uuid, start, length| {
        let mut clip = Clip::new(Uuid::new_v4(), start, 0, length);
        clip.speaker_id = Some(speaker);
        clip.performance = Some(Performance::from_text("Hello"));
        clip
    };
    let first = project.place_narration(take(host.id, S, S), None).unwrap();
    let second = project
        .place_narration(take(guest.id, 2 * S, S), None)
        .unwrap();
    let third = project
        .place_narration(take(host.id, 3 * S, S), None)
        .unwrap();
    assert_eq!(first.0, third.0);
    assert_eq!(project.track(first.0).unwrap().name, "Host");
    assert_eq!(project.track(second.0).unwrap().name, "Guest");
    let mut reopened = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert!(
        reopened
            .place_narration(take(guest.id, 0, 3 * S), Some(first))
            .is_err()
    );
    assert_eq!(project, reopened);
    assert_eq!(
        reopened
            .place_narration(take(guest.id, 0, S), Some(first))
            .unwrap(),
        first
    );
    let replaced = &reopened.track(first.0).unwrap().clips[0];
    assert_eq!((replaced.speaker_id, replaced.start_us), (Some(host.id), S));
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 3.into();
    for lane in old["tracks"].as_array_mut().unwrap() {
        lane.as_object_mut().unwrap().remove("speaker_id");
    }
    let migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(migrated, project);
}

#[test]
fn mix_commands_and_incompatible_replacements_are_atomic() {
    let (mut project, track, clip) = project_with_narration_clip();
    let image = Uuid::new_v4();
    project
        .add_asset(Asset {
            id: image,
            name: "Still".into(),
            kind: AssetKind::Image,
            file: "still.png".into(),
            duration_us: None,
            sound: None,
        })
        .unwrap();
    project
        .apply(Command::ClipGain {
            track,
            clip,
            gain_db: -4.0,
        })
        .unwrap();
    project.apply(Command::Mute { track, muted: true }).unwrap();
    project
        .apply(Command::Fades {
            track,
            clip,
            fade_in_us: S,
            fade_out_us: 2 * S,
        })
        .unwrap();
    let before = project.clone();
    for edit in [
        Command::ClipGain {
            track,
            clip,
            gain_db: f32::NAN,
        },
        Command::TrackGain {
            track,
            gain_db: 25.0,
        },
        Command::Tone {
            track,
            tone: Tone {
                evenness: -0.1,
                ..Tone::VOICE
            },
        },
        Command::Fades {
            track,
            clip,
            fade_in_us: 9 * S,
            fade_out_us: 2 * S,
        },
        Command::ReplaceClip {
            track,
            clip,
            replacement: Box::new(Clip::new(image, 0, 0, S)),
        },
    ] {
        assert!(project.apply(edit).is_err());
        assert_eq!(project, before);
    }
    let audio = Uuid::new_v4();
    project
        .add_asset(Asset {
            id: audio,
            name: "Replacement".into(),
            kind: AssetKind::Audio,
            file: "new.wav".into(),
            duration_us: Some(S),
            sound: None,
        })
        .unwrap();
    project
        .apply(Command::ReplaceClip {
            track,
            clip,
            replacement: Box::new(Clip::new(audio, 0, 0, S)),
        })
        .unwrap();
    let updated = &project.track(track).unwrap().clips[0];
    assert_eq!(
        (updated.id, updated.start_us, updated.asset_id),
        (clip, 2 * S, audio)
    );
}

#[test]
fn a_batch_can_trim_the_half_it_just_split() {
    let (mut project, narration, clip) = project_with_narration_clip();
    let right = Uuid::new_v4();
    let results = project
        .apply_batch([
            Command::Split {
                track: narration,
                clip,
                at_us: 5 * S,
                right: Some(right),
            },
            Command::Trim {
                track: narration,
                clip: right,
                start_us: 6 * S,
                end_us: 9 * S,
            },
        ])
        .unwrap();
    assert_eq!(results[0].created, vec![right]);
    let clips = &project.track(narration).unwrap().clips;
    assert_eq!(clips.len(), 2);
    assert_eq!(
        (clips[1].id, clips[1].start_us, clips[1].source_in_us),
        (right, 6 * S, 4 * S)
    );
}

#[test]
fn a_failing_last_step_reports_its_index_and_changes_nothing() {
    let (mut project, narration, clip) = project_with_narration_clip();
    let before = project.clone();
    let taken = Uuid::new_v4();
    let error = project
        .apply_batch([
            Command::Split {
                track: narration,
                clip,
                at_us: 5 * S,
                right: Some(taken),
            },
            Command::Mute {
                track: narration,
                muted: true,
            },
            Command::Split {
                track: narration,
                clip,
                at_us: 3 * S,
                right: Some(taken),
            },
        ])
        .unwrap_err();
    assert_eq!(error.index, 2);
    assert_eq!(project, before);
}

#[test]
fn batch_steps_read_from_json_with_chosen_ids() {
    let right = Uuid::new_v4();
    let json = format!(
        r#"[{{"command":"split","track":"{n}","clip":"{n}","at_us":5,"right":"{right}"}},
            {{"command":"delete","track":"{n}","clip":"{right}"}}]"#,
        n = Uuid::nil()
    );
    let steps: Vec<Command> = serde_json::from_str(&json).unwrap();
    assert!(matches!(steps[0], Command::Split { right: Some(id), .. } if id == right));
}

#[test]
fn a_taken_chosen_id_is_refused_before_anything_changes() {
    let (mut project, narration, clip) = project_with_narration_clip();
    let before = project.clone();
    let split = Command::Split {
        track: narration,
        clip,
        at_us: 5 * S,
        right: Some(narration),
    };
    assert!(project.apply(split).is_err());
    assert_eq!(project, before);
}

fn scene(project: &mut Project, name: &str, start_us: Micros, end_us: Micros) -> Uuid {
    project
        .apply(Command::AddScene {
            name: name.into(),
            start_us,
            end_us,
            id: None,
        })
        .unwrap()
        .created[0]
}

#[test]
fn adjacent_scenes_have_one_owner_at_their_boundary() {
    let (mut project, _, _) = project_with_narration_clip();
    let intro = scene(&mut project, "Intro", 0, 4 * S);
    let demo = scene(&mut project, "Demo", 4 * S, 9 * S);
    assert_eq!(project.scene_at(4 * S - 1).unwrap().id, intro);
    assert_eq!(project.scene_at(4 * S).unwrap().id, demo);
    assert!(project.scene_at(9 * S).is_none());
    let before = project.clone();
    let overlap = project.apply(Command::ResizeScene {
        scene: intro,
        start_us: 0,
        end_us: 5 * S,
    });
    assert!(overlap.is_err());
    assert_eq!(project, before);
}

#[test]
fn splitting_and_removing_scenes_leaves_media_alone() {
    let (mut project, _, _) = project_with_narration_clip();
    let whole = scene(&mut project, "Walkthrough", 0, 12 * S);
    let tracks = project.tracks.clone();
    let later = project
        .apply(Command::SplitScene {
            scene: whole,
            at_us: 6 * S,
            right: None,
        })
        .unwrap()
        .created[0];
    assert_eq!(project.scene(whole).unwrap().end_us, 6 * S);
    assert_eq!(project.scene(later).unwrap().start_us, 6 * S);
    project
        .apply(Command::RemoveScene { scene: whole })
        .unwrap();
    assert_eq!(project.tracks, tracks);
    assert!(project.scene_at(S).is_none());
    assert_eq!(
        project.apply(Command::RemoveScene { scene: whole }),
        Err(EditError::SceneNotFound(whole))
    );
}

#[test]
fn projects_before_scenes_open_with_none() {
    let (project, _, _) = project_with_narration_clip();
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 4.into();
    old.as_object_mut().unwrap().remove("scenes");
    let migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(migrated.scenes, vec![]);
    assert_eq!(migrated.schema_version, SCHEMA_VERSION);
}

#[test]
fn older_projects_open_without_word_timings_or_caption_corrections() {
    let (project, _, _) = project_with_narration_clip();
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 8.into();
    assert!(
        old.get("alignments").is_none(),
        "empty timings are not written"
    );
    let migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert!(migrated.alignments.is_empty());
    assert_eq!(migrated.caption_corrections, vec![]);
    let saved: serde_json::Value = serde_json::from_slice(&migrated.to_json().unwrap()).unwrap();
    assert_eq!(saved["schema_version"], SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 32);
    assert!(
        migrated.brand.is_default(),
        "black canvas, bundled font, smooth moves"
    );
    assert!(migrated.transitions().is_empty(), "scenes cut");
    assert_eq!(
        migrated.aspect,
        reframe::Aspect::Landscape,
        "older cuts are landscape"
    );
    assert!(saved.get("aspect").is_none(), "landscape is not written");
    assert!(
        migrated.tracks.iter().all(|t| t.duck_db.is_none()),
        "music does not duck"
    );
    assert!(
        migrated
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .all(|c| picture::is_normal_speed(&c.speed) && c.picture.is_default())
    );
    assert!(migrated.tracks.iter().all(|t| t.effects.is_none()));
    assert_eq!(
        migrated.caption_style,
        captions::Style::default(),
        "burn-in stays off"
    );
    assert!(
        migrated
            .tracks
            .iter()
            .flat_map(|t| &t.clips)
            .all(|c| c.turn_id.is_none()
                && c.label.is_none()
                && c.color.is_none()
                && c.camera.is_empty())
    );
    for version in [9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21] {
        old["schema_version"] = version.into();
        assert!(Project::from_json(&serde_json::to_vec(&old).unwrap()).is_ok());
    }
}

#[test]
fn speed_keeps_linked_picture_and_sound_in_sync_and_refuses_impossible_lengths() {
    let (mut project, picture, sound) = linked_pair();
    let at = |project: &Project, at: ClipAt| {
        let lane = project.tracks.iter().find(|t| t.id == at.track).unwrap();
        lane.clips.iter().find(|c| c.id == at.clip).unwrap().clone()
    };
    project
        .apply(Command::ClipSpeed {
            track: picture.track,
            clip: picture.clip,
            speed: 2.,
        })
        .unwrap();
    let (p, s) = (at(&project, picture), at(&project, sound));
    assert_eq!((p.start_us, p.duration_us, p.speed), (2 * S, 5 * S, 2.));
    assert_eq!((s.start_us, s.duration_us, s.speed), (2 * S, 5 * S, 2.));
    // Every moment shows the same instant of picture and sound as before, 2x sooner.
    for t in [2 * S, 3 * S, 6 * S + 1] {
        assert_eq!(
            s.source_at(t) - s.source_in_us,
            p.source_at(t) - p.source_in_us
        );
    }
    assert_eq!(p.source_at(4 * S), 4 * S);
    assert_eq!(p.timeline_at(4 * S), 4 * S);
    // Splitting and trimming at speed keep the source moving at that speed.
    let right = project
        .apply(Command::Split {
            track: picture.track,
            clip: picture.clip,
            at_us: 3 * S,
            right: None,
        })
        .unwrap()
        .created[0];
    let lane = project.track(picture.track).unwrap();
    let half = lane.clips.iter().find(|c| c.id == right).unwrap();
    assert_eq!(half.source_in_us, 2 * S);
    assert_eq!(half.source_at(4 * S), 4 * S);

    // Slowing down into the next clip is refused whole.
    let before = project.clone();
    project
        .insert_clip(
            picture.track,
            Media::Video,
            Clip::new(Uuid::new_v4(), 8 * S, 0, S),
        )
        .unwrap();
    let blocked = project.clone();
    for speed in [0.5, 0.1, 5.] {
        assert!(
            project
                .apply(Command::ClipSpeed {
                    track: picture.track,
                    clip: right,
                    speed,
                })
                .is_err()
        );
        assert_eq!(project, blocked);
    }
    project = before;

    // A clip whose source has a known end cannot be trimmed or slowed past it.
    let asset = Asset {
        id: Uuid::new_v4(),
        name: "Take".into(),
        kind: AssetKind::Audio,
        file: "take.wav".into(),
        duration_us: Some(4 * S),
        sound: None,
    };
    project.add_asset(asset.clone()).unwrap();
    let music = project.tracks[2].id;
    let take = project
        .insert_clip(music, Media::Audio, Clip::new(asset.id, 20 * S, 0, 4 * S))
        .unwrap();
    let refused = project.apply(Command::Trim {
        track: music,
        clip: take,
        start_us: 20 * S,
        end_us: 25 * S,
    });
    assert!(refused.is_err(), "trim past the source end");
    project
        .apply(Command::ClipSpeed {
            track: music,
            clip: take,
            speed: 0.5,
        })
        .unwrap();
    let slow = project.track(music).unwrap().clips[0].clone();
    assert_eq!((slow.duration_us, slow.source_len()), (8 * S, 4 * S));
}

#[test]
fn pictures_are_placed_only_within_bounds_and_only_on_picture_clips() {
    let (mut project, picture, sound) = linked_pair();
    let placed = Picture {
        x: -0.25,
        y: 0.1,
        scale: 0.5,
        crop: Crop {
            left: 0.1,
            ..Crop::default()
        },
    };
    project
        .apply(Command::ClipPicture {
            track: picture.track,
            clip: picture.clip,
            picture: placed,
        })
        .unwrap();
    let json = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(json, project);
    let before = project.clone();
    for bad in [
        Picture {
            scale: 0.,
            ..placed
        },
        Picture { x: 1.5, ..placed },
        Picture {
            crop: Crop {
                left: 0.5,
                right: 0.5,
                ..Crop::default()
            },
            ..placed
        },
    ] {
        let refused = project.apply(Command::ClipPicture {
            track: picture.track,
            clip: picture.clip,
            picture: bad,
        });
        assert!(refused.is_err());
    }
    assert!(
        project
            .apply(Command::ClipPicture {
                track: sound.track,
                clip: sound.clip,
                picture: placed,
            })
            .is_err()
    );
    assert_eq!(project, before);
}

#[test]
fn hidden_areas_follow_their_keys_and_their_source_through_trims() {
    use camera::Focus;
    let mut project = Project::new("Hidden");
    let track = project.tracks[0].id;
    let clip = project
        .insert_clip(track, Media::Video, Clip::new(Uuid::new_v4(), 0, 0, 10 * S))
        .unwrap();
    let area = |x| Focus {
        x,
        y: 0.5,
        width: 0.2,
        height: 0.1,
    };
    project
        .apply(Command::Redact {
            track,
            clip,
            area: area(0.0),
            start_us: 0,
            end_us: 10 * S,
        })
        .unwrap();
    let mask = project.tracks[0].clips[0].masks[0].with_key(8 * S, area(0.8));
    project
        .apply(Command::SetMasks {
            track,
            clip,
            masks: vec![mask],
        })
        .unwrap();
    let hidden = |project: &Project, t| project.tracks[0].clips[0].hidden_at(t);
    assert_eq!(hidden(&project, 4 * S)[0].x, 0.4, "halfway between keys");
    assert_eq!(hidden(&project, 9 * S)[0].x, 0.8, "holds the last key");
    // Trimming the start keeps the box on the same moment of the source.
    project
        .apply(Command::Trim {
            track,
            clip,
            start_us: 2 * S,
            end_us: 10 * S,
        })
        .unwrap();
    let trimmed = &project.tracks[0].clips[0];
    assert_eq!(trimmed.hidden_at(trimmed.source_at(4 * S))[0].x, 0.4);
    let before = project.clone();
    for bad in [area(0.9), area(-0.1)] {
        let refused = project.apply(Command::Redact {
            track,
            clip,
            area: bad,
            start_us: 2 * S,
            end_us: 3 * S,
        });
        assert!(refused.is_err());
    }
    let music = project.tracks[2].id;
    assert!(
        project
            .apply(Command::SetMasks {
                track: music,
                clip,
                masks: vec![]
            })
            .is_err()
    );
    assert_eq!(project, before);
}

/// A picture clip at 2 s with its sound linked, whose source starts 1 s later.
fn linked_pair() -> (Project, ClipAt, ClipAt) {
    let (mut project, narration, sound) = project_with_narration_clip();
    project.tracks[1].clips[0].source_in_us = S;
    let video = project.tracks[0].id;
    let picture = project
        .insert_clip(
            video,
            Media::Video,
            Clip::new(Uuid::new_v4(), 2 * S, 0, 10 * S),
        )
        .unwrap();
    let picture = ClipAt {
        track: video,
        clip: picture,
    };
    let sound = ClipAt {
        track: narration,
        clip: sound,
    };
    project
        .apply(Command::Link {
            clips: vec![picture, sound],
        })
        .unwrap();
    (project, picture, sound)
}

fn offset(project: &Project, at: ClipAt) -> i128 {
    let clip = &project.track(at.track).unwrap().clips[0];
    i128::from(clip.start_us) - i128::from(clip.source_in_us)
}

#[test]
fn linked_clips_keep_their_sync_through_move_trim_and_split() {
    let (mut project, picture, sound) = linked_pair();
    let sync = (offset(&project, picture), offset(&project, sound));
    project
        .apply(Command::Move {
            track: picture.track,
            clip: picture.clip,
            to: picture.track,
            start_us: 5 * S,
        })
        .unwrap();
    project
        .apply(Command::Trim {
            track: sound.track,
            clip: sound.clip,
            start_us: 6 * S,
            end_us: 14 * S,
        })
        .unwrap();
    assert_eq!(
        project.track(picture.track).unwrap().clips[0].start_us,
        6 * S
    );
    // Picture and sound stay in sync: their source offsets differ exactly as before.
    assert_eq!(
        offset(&project, picture) - offset(&project, sound),
        sync.0 - sync.1
    );
    let rights = project
        .apply(Command::Split {
            track: picture.track,
            clip: picture.clip,
            at_us: 10 * S,
            right: None,
        })
        .unwrap()
        .created;
    assert_eq!(rights.len(), 2);
    let halves = project.linked(picture.track, rights[0]).unwrap();
    assert_eq!(halves.len(), 2);
    project
        .apply(Command::Delete {
            track: picture.track,
            clip: rights[0],
        })
        .unwrap();
    assert_eq!(project.track(sound.track).unwrap().clips.len(), 1);
}

#[test]
fn a_collision_on_one_linked_lane_refuses_the_whole_move() {
    let (mut project, picture, sound) = linked_pair();
    project
        .insert_clip(
            sound.track,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 13 * S, 0, S),
        )
        .unwrap();
    let before = project.clone();
    let moved = project.apply(Command::Move {
        track: picture.track,
        clip: picture.clip,
        to: picture.track,
        start_us: 4 * S,
    });
    assert_eq!(moved, Err(EditError::Overlap { track: sound.track }));
    assert_eq!(project, before);
    project
        .apply(Command::Unlink {
            track: sound.track,
            clip: sound.clip,
        })
        .unwrap();
    assert_eq!(
        project.linked(picture.track, picture.clip).unwrap().len(),
        1
    );
}

#[test]
fn ripple_delete_closes_a_range_across_lanes_and_scenes() {
    // Picture 2–12 s linked to sound 2–12 s (sound source starts 1 s in), music 13–15 s.
    let (mut project, picture, sound) = linked_pair();
    let music = project.tracks[2].id;
    project
        .insert_clip(
            music,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 13 * S, 0, 2 * S),
        )
        .unwrap();
    let intro = scene(&mut project, "Intro", 0, 5 * S);
    let middle = scene(&mut project, "Middle", 5 * S, 7 * S);
    let outro = scene(&mut project, "Outro", 7 * S, 16 * S);
    let before = project.clone();
    project
        .apply(Command::RippleDelete {
            start_us: 4 * S,
            end_us: 7 * S,
            tracks: None,
        })
        .unwrap();

    let sound_clips = &project.track(sound.track).unwrap().clips;
    let pictures = &project.track(picture.track).unwrap().clips;
    assert_eq!((sound_clips.len(), pictures.len()), (2, 2));
    // Left keeps its source; right resumes 3 s further into the source, right at the cut.
    assert_eq!(
        (sound_clips[0].start_us, sound_clips[0].duration_us),
        (2 * S, 2 * S)
    );
    assert_eq!(
        (sound_clips[1].start_us, sound_clips[1].source_in_us),
        (4 * S, S + 5 * S)
    );
    assert_eq!(pictures[1].source_in_us + S, sound_clips[1].source_in_us);
    assert_eq!(pictures[1].link, sound_clips[1].link);
    assert_ne!(pictures[1].link, pictures[0].link);
    assert_eq!(project.track(music).unwrap().clips[0].start_us, 10 * S);
    // The middle scene lay wholly inside the range; the others shrink and move.
    assert!(project.scene(middle).is_err());
    assert_eq!(project.scene(intro).unwrap().end_us, 4 * S);
    assert_eq!(
        (
            project.scene(outro).unwrap().start_us,
            project.scene(outro).unwrap().end_us
        ),
        (4 * S, 13 * S)
    );
    assert_ne!(project, before);
}

#[test]
fn ripple_delete_refuses_to_leave_a_linked_lane_behind() {
    let (mut project, picture, _) = linked_pair();
    let before = project.clone();
    let partial = project.apply(Command::RippleDelete {
        start_us: 4 * S,
        end_us: 6 * S,
        tracks: Some(vec![picture.track]),
    });
    assert!(partial.is_err());
    assert_eq!(project, before);
}

/// Scenes A 0–2 s, B 2–6 s, C 6–7 s; a narration line inside B at 3–5 s and music 1–7 s
/// crossing every scene edge. Returns the project and scene IDs.
fn three_scenes() -> (Project, [Uuid; 3]) {
    let mut project = Project::new("Story");
    let narration = project.tracks[1].id;
    let music = project.tracks[2].id;
    project
        .insert_clip(
            narration,
            Media::Audio,
            Clip::new(Uuid::new_v4(), 3 * S, 0, 2 * S),
        )
        .unwrap();
    project
        .insert_clip(music, Media::Audio, Clip::new(Uuid::new_v4(), S, 0, 6 * S))
        .unwrap();
    let a = scene(&mut project, "A", 0, 2 * S);
    let b = scene(&mut project, "B", 2 * S, 6 * S);
    let c = scene(&mut project, "C", 6 * S, 7 * S);
    (project, [a, b, c])
}

#[test]
fn moving_a_longer_scene_first_keeps_its_timing_and_what_follows() {
    let (mut project, [a, b, c]) = three_scenes();
    let line = project.tracks[1].clips[0].id;
    project
        .apply(Command::MoveScene { scene: b, index: 0 })
        .unwrap();
    let order: Vec<_> = project
        .scenes
        .iter()
        .map(|s| (s.id, s.start_us, s.end_us))
        .collect();
    assert_eq!(
        order,
        vec![(b, 0, 4 * S), (a, 4 * S, 6 * S), (c, 6 * S, 7 * S)]
    );
    // The line keeps its ID and its place 1 s into scene B.
    let narration = &project.tracks[1].clips;
    assert_eq!((narration[0].id, narration[0].start_us), (line, S));
    // Music pieces follow their scenes: B's part (source 1–5 s) first, then A's (source 0–1 s),
    // and C's part is exactly where it was.
    let music: Vec<_> = project.tracks[2]
        .clips
        .iter()
        .map(|c| (c.start_us, c.source_in_us, c.duration_us))
        .collect();
    assert_eq!(music, vec![(0, S, 4 * S), (5 * S, 0, S), (6 * S, 5 * S, S)]);
}

#[test]
fn a_duplicated_scene_has_new_ids_and_pushes_later_scenes_back() {
    let (mut project, [_, b, c]) = three_scenes();
    let original: Vec<_> = project
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .map(|c| c.id)
        .collect();
    let copy = project
        .apply(Command::DuplicateScene { scene: b, id: None })
        .unwrap()
        .created[0];
    assert_eq!(
        (
            project.scene(copy).unwrap().start_us,
            project.scene(copy).unwrap().end_us
        ),
        (6 * S, 10 * S)
    );
    assert_eq!(project.scene(c).unwrap().start_us, 10 * S);
    let narration = &project.tracks[1].clips;
    assert_eq!(narration.len(), 2);
    assert_eq!(narration[1].start_us, 7 * S);
    assert!(!original.contains(&narration[1].id));
    project.validate().unwrap();
}

fn footage(project: &mut Project, with_sound: bool) -> Uuid {
    let sound = with_sound.then(|| {
        let id = Uuid::new_v4();
        project
            .add_asset(Asset {
                id,
                name: "Take sound".into(),
                kind: AssetKind::Audio,
                file: "take.wav".into(),
                duration_us: Some(2 * S),
                sound: None,
            })
            .unwrap();
        id
    });
    let id = Uuid::new_v4();
    project
        .add_asset(Asset {
            id,
            name: "Take".into(),
            kind: AssetKind::Video,
            file: "take.mp4".into(),
            duration_us: Some(2 * S),
            sound,
        })
        .unwrap();
    id
}

#[test]
fn footage_lands_with_its_sound_linked_and_a_collision_places_neither() {
    let mut project = Project::new("Footage");
    let silent = footage(&mut project, false);
    let placed = project.place_footage(silent, 0).unwrap();
    assert_eq!(placed.len(), 1);
    assert!(!project.tracks.iter().any(|t| t.name == FOOTAGE_SOUND));

    let take = footage(&mut project, true);
    let placed = project.place_footage(take, 3 * S).unwrap();
    assert_eq!(placed.len(), 2);
    let clips: Vec<&Clip> = placed
        .iter()
        .map(|at| {
            let lane = project.track(at.track).unwrap();
            &lane.clips[lane.clip_index(at.clip).unwrap()]
        })
        .collect();
    assert_eq!(clips[0].start_us, clips[1].start_us);
    assert_eq!(clips[0].source_in_us, clips[1].source_in_us);
    assert!(clips[0].link.is_some() && clips[0].link == clips[1].link);

    // The sound lane is now busy at 6 s, so placing there must change nothing at all.
    let lane = placed[1].track;
    project
        .insert_clip(lane, Media::Audio, Clip::new(Uuid::new_v4(), 6 * S, 0, S))
        .unwrap();
    let before = project.clone();
    assert!(project.place_footage(take, 6 * S).is_err());
    assert_eq!(project, before);

    // A video's sound must be audio in the library.
    let mut bad = project.clone();
    bad.assets.iter_mut().find(|a| a.id == take).unwrap().sound = Some(silent);
    assert!(bad.validate().is_err());
}

#[test]
fn clip_labels_survive_save_split_and_duplication() {
    let (mut project, narration, clip) = project_with_narration_clip();
    let label = |label: Option<&str>, color| Command::ClipLabel {
        track: narration,
        clip,
        label: label.map(str::to_owned),
        color,
    };
    assert!(
        project.apply(label(Some("   "), None)).is_ok(),
        "blank clears"
    );
    assert_eq!(project.tracks[1].clips[0].label, None);
    let long = "x".repeat(MAX_LABEL_CHARS + 1);
    assert!(project.apply(label(Some(&long), None)).is_err());
    project
        .apply(label(Some(" Hook line "), Some(ClipColor::Teal)))
        .unwrap();
    let saved = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(saved.tracks[1].clips[0].label.as_deref(), Some("Hook line"));
    assert_eq!(saved.tracks[1].clips[0].color, Some(ClipColor::Teal));

    project
        .apply(Command::Split {
            track: narration,
            clip,
            at_us: 5 * S,
            right: None,
        })
        .unwrap();
    project
        .apply(Command::AddScene {
            name: "Open".into(),
            start_us: 0,
            end_us: 12 * S,
            id: None,
        })
        .unwrap();
    let scene = project.scenes[0].id;
    project
        .apply(Command::DuplicateScene { scene, id: None })
        .unwrap();
    let clips = &project.tracks[1].clips;
    assert_eq!(clips.len(), 4, "two halves and their copies");
    assert!(
        clips
            .iter()
            .all(|c| c.label.as_deref() == Some("Hook line") && c.color == Some(ClipColor::Teal))
    );
}

#[test]
fn camera_survives_a_cut_and_scene_move() {
    use camera::{Focus, Motion, Move};
    let mut project = Project::new("Director");
    let track = project.tracks[0].id;
    let clip = project
        .insert_clip(track, Media::Video, Clip::new(Uuid::new_v4(), 0, 0, 6 * S))
        .unwrap();
    let movement = Move {
        focus: Focus {
            x: 0.8,
            y: 0.8,
            width: 0.2,
            height: 0.2,
        },
        zoom: 2.,
        motion: Motion::Smooth,
        start_us: 0,
        arrive_us: 2 * S,
        leave_us: 4 * S,
        end_us: 6 * S,
        dim: 0.,
    };
    let command = |item| Command::SetCamera {
        track,
        clip,
        moves: vec![item],
    };
    project.apply(command(movement)).unwrap();
    let before = project.clone();
    assert!(
        project
            .apply(command(Move {
                focus: Focus {
                    x: 0.9,
                    ..movement.focus
                },
                ..movement
            }))
            .is_err()
    );
    assert!(
        project
            .apply(command(Move {
                leave_us: S,
                ..movement
            }))
            .is_err()
    );
    assert_eq!(project, before);
    let first = scene(&mut project, "A", 0, 3 * S);
    scene(&mut project, "B", 3 * S, 6 * S);
    project.split_clip(track, clip, 3 * S).unwrap();
    project
        .apply(Command::MoveScene {
            scene: first,
            index: 1,
        })
        .unwrap();
    let right = &project.tracks[0].clips[0];
    assert_eq!(right.source_in_us, 3 * S);
    for (time, offset) in [
        (0, 0),
        (S, 320),
        (2 * S, 640),
        (3 * S, 640),
        (5 * S, 320),
        (6 * S, 0),
    ] {
        let frame = right.framing(time);
        assert_eq!(frame.pixels(640, 360).0, offset);
        assert_eq!(frame.pixels(1920, 1080).0, offset * 3);
    }
    assert_eq!(
        Project::from_json(&project.to_json().unwrap()).unwrap(),
        project
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn reframing_fills_the_new_shape_around_focus_targets_and_flags_ones_that_no_longer_fit() {
    use camera::{Focus, Move};
    use reframe::Aspect;
    let mut project = Project::new("Reframe");
    let track = project.tracks[0].id;
    let wide = Uuid::new_v4();
    let target = |x, width| Focus {
        x,
        y: 0.4,
        width,
        height: 0.2,
    };
    let mut add = |start, moves: Vec<Move>| {
        let mut clip = Clip::new(wide, start, 0, 4 * S);
        clip.camera = moves;
        project.insert_clip(track, Media::Video, clip).unwrap()
    };
    // One target on the right; two far apart; one plain shot; one picture in picture.
    let right = add(0, vec![Move::around(target(0.7, 0.2), 2., 0., 0, 2 * S)]);
    let apart = add(
        4 * S,
        vec![
            Move::around(target(0.05, 0.1), 2., 0., 0, S),
            Move::around(target(0.85, 0.1), 2., 0., 2 * S, 3 * S),
        ],
    );
    let plain = add(8 * S, Vec::new());
    let inset = add(12 * S, Vec::new());
    let small = picture::Picture {
        x: 0.25,
        scale: 0.5,
        ..picture::Picture::default()
    };
    project
        .apply(Command::ClipPicture {
            track,
            clip: inset,
            picture: small,
        })
        .unwrap();
    let sources = std::collections::BTreeMap::from([(wide, [1920, 1080])]);
    project
        .apply(Command::Reframe {
            aspect: Aspect::Portrait,
            sources: sources.clone(),
        })
        .unwrap();
    assert_eq!(project.aspect, Aspect::Portrait);
    let clip = |project: &Project, id| {
        project.tracks[0]
            .clips
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .clone()
    };
    // A 16:9 picture covers a 9:16 canvas at 1920/607.5 times its fitted size, slid left so
    // the right-hand target is centred, and the target keeps its share of the picture.
    let filled = clip(&project, right);
    let cover = 1920. / 607.5 * 1.02;
    assert!((filled.picture.scale - cover).abs() < 1e-5);
    assert!((filled.picture.x - -0.3 * 1080. * cover / 1080.).abs() < 1e-3);
    let focus = filled.camera[0].focus;
    assert!((focus.x + focus.width / 2. - 0.5).abs() < 1e-3, "{focus:?}");
    assert!((focus.width - 0.2 * cover).abs() < 1e-3);
    // Vertically only the overscan grows it, about the middle.
    assert!(
        (focus.y + focus.height / 2. - 0.5).abs() < 1e-6 && (focus.height - 0.204).abs() < 1e-6
    );
    assert!(!filled.check_framing);
    // Targets wider apart than a portrait frame cannot both show: the clip is flagged.
    assert!(clip(&project, apart).check_framing);
    assert!(clip(&project, apart).camera.iter().all(|m| {
        let f = m.focus;
        f.x >= 0. && f.x + f.width <= 1.
    }));
    assert_eq!(
        clip(&project, plain).picture.x,
        0.,
        "a plain shot stays centred"
    );
    assert_eq!(
        clip(&project, inset).picture,
        small,
        "picture in picture keeps its place"
    );
    let flagged = project.issues(&[]);
    assert_eq!(
        flagged
            .iter()
            .filter(|f| f.check == issues::Check::Framing)
            .map(|f| (f.start_us, f.end_us))
            .collect::<Vec<_>>(),
        vec![(4 * S, 8 * S)]
    );
    // Adjusting the clip's picture settles it; reframing to the same shape is refused.
    let picture = clip(&project, apart).picture;
    project
        .apply(Command::ClipPicture {
            track,
            clip: apart,
            picture,
        })
        .unwrap();
    assert_eq!(project.framing_to_check().len(), 0);
    assert!(
        project
            .apply(Command::Reframe {
                aspect: Aspect::Portrait,
                sources: sources.clone(),
            })
            .is_err()
    );
    // Back to landscape the plain shot fills the frame exactly as it began.
    project
        .apply(Command::Reframe {
            aspect: Aspect::Landscape,
            sources,
        })
        .unwrap();
    assert!(clip(&project, plain).picture.is_default());
    let saved = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(saved, project);
}

#[test]
fn dialogue_replacements_are_atomic_and_cuts_keep_one_link() {
    let mut project = Project::new("Dialogue");
    let host = Speaker::new("Host".into(), Some("voice".into()));
    project.set_speaker(host.clone()).unwrap();
    let first = project
        .add_turn(host.id, Performance::from_text("First"))
        .unwrap();
    let last = project
        .add_turn(host.id, Performance::from_text("Last"))
        .unwrap();
    let audio = |duration| Asset {
        id: Uuid::new_v4(),
        kind: AssetKind::Audio,
        name: "Take".into(),
        file: "take.wav".into(),
        duration_us: Some(duration),
        sound: None,
    };
    project
        .render_turn(first, audio(S), S, TurnTiming::Keep)
        .unwrap();
    project
        .render_turn(last, audio(S), 2 * S, TurnTiming::Keep)
        .unwrap();
    let before = project.clone();
    assert!(
        project
            .render_turn(first, audio(2 * S), 0, TurnTiming::Keep)
            .is_err()
    );
    assert_eq!(project, before);
    project
        .render_turn(first, audio(S), 0, TurnTiming::Keep)
        .unwrap();
    let mut ripple = project.clone();
    ripple
        .render_turn(first, audio(2 * S), 0, TurnTiming::Ripple)
        .unwrap();
    assert_eq!(ripple.turn_clip(last).unwrap().1.start_us, 3 * S);
    ripple
        .render_turn(first, audio(S), 0, TurnTiming::Ripple)
        .unwrap();
    assert_eq!(ripple.turn_clip(last).unwrap().1.start_us, 2 * S);
    assert!(
        ripple
            .apply(Command::SetTurnGap {
                turn: last,
                gap_us: -100_000
            })
            .is_err()
    );
    let (track, clip) = project.turn_clip(first).unwrap();
    assert_eq!(clip.start_us, S);
    project.split_clip(track, clip.id, S + S / 2).unwrap();
    assert_eq!(
        Project::from_json(&project.to_json().unwrap()).unwrap(),
        project
    );
}

#[test]
fn rendered_turns_follow_the_script_and_a_retry_replaces_only_its_line() {
    let mut project = Project::new("Exchange");
    let (maya, theo) = (
        Speaker::new("Maya".into(), Some("maya-voice".into())),
        Speaker::new("Theo".into(), Some("theo-voice".into())),
    );
    project.set_speaker(maya.clone()).unwrap();
    project.set_speaker(theo.clone()).unwrap();
    let ask = project
        .add_turn(maya.id, Performance::from_text("Ready?"))
        .unwrap();
    let reply = project
        .add_turn(theo.id, Performance::from_text("Ready."))
        .unwrap();
    let take = |turn, duration, timing| Command::RenderTurn {
        turn,
        asset: Asset {
            id: Uuid::new_v4(),
            kind: AssetKind::Audio,
            name: "Dialogue".into(),
            file: format!("{}.wav", Uuid::new_v4().simple()),
            duration_us: Some(duration),
            sound: None,
        },
        start_us: None,
        timing,
    };
    // The first line starts at 0 and the reply right after it.
    assert_eq!(project.turn_start(ask).unwrap(), 0);
    project.apply(take(ask, S, TurnTiming::Keep)).unwrap();
    assert_eq!(project.turn_start(reply).unwrap(), S);
    project.apply(take(reply, S, TurnTiming::Keep)).unwrap();
    let span = |project: &Project, turn| {
        let (_, clip) = project.turn_clip(turn).unwrap();
        (clip.start_us, clip.end_us(), clip.asset_id)
    };
    let (_, _, reply_asset) = span(&project, reply);
    // Retrying the question longer while keeping timing lets it overlap the reply, which is on
    // its own speaker's lane and stays put.
    project
        .apply(take(ask, 3 * S / 2, TurnTiming::Keep))
        .unwrap();
    assert_eq!(span(&project, ask).1, 3 * S / 2);
    assert_eq!(span(&project, reply), (S, 2 * S, reply_asset));
    // Rippling moves the reply by the change in length and keeps its take.
    project.apply(take(ask, 2 * S, TurnTiming::Ripple)).unwrap();
    assert_eq!(span(&project, reply), (3 * S / 2, 5 * S / 2, reply_asset));
    // Through JSON, as agents send it.
    let sent: Command = serde_json::from_value(serde_json::json!({
        "command": "render_turn", "turn": reply, "timing": "keep",
        "asset": { "id": Uuid::new_v4(), "name": "Dialogue", "kind": "audio",
                   "file": "x.wav", "duration_us": S },
    }))
    .unwrap();
    project.apply(sent).unwrap();
    assert_ne!(span(&project, reply).2, reply_asset);
}

#[test]
#[allow(clippy::too_many_lines)]
fn a_dub_keeps_original_takes_until_a_translated_line_replaces_its_own() {
    use crate::dub::Gap;
    use crate::issues::Check;
    let mut original = Project::new("Exchange");
    let (maya, theo) = (
        Speaker::new("Maya".into(), Some("maya-en".into())),
        Speaker::new("Theo".into(), Some("theo-en".into())),
    );
    original.set_speaker(maya.clone()).unwrap();
    original.set_speaker(theo.clone()).unwrap();
    let ask = original
        .add_turn(maya.id, Performance::from_text("Ready?"))
        .unwrap();
    let reply = original
        .add_turn(theo.id, Performance::from_text("Let's go."))
        .unwrap();
    let take = |turn, duration, timing| Command::RenderTurn {
        turn,
        asset: Asset {
            id: Uuid::new_v4(),
            kind: AssetKind::Audio,
            name: "Dialogue".into(),
            file: format!("{}.wav", Uuid::new_v4().simple()),
            duration_us: Some(duration),
            sound: None,
        },
        start_us: None,
        timing,
    };
    original.apply(take(ask, S, TurnTiming::Keep)).unwrap();
    original.apply(take(reply, S, TurnTiming::Keep)).unwrap();
    let span = |project: &Project, turn| {
        let (_, clip) = project.turn_clip(turn).unwrap();
        (clip.start_us, clip.end_us(), clip.asset_id)
    };

    // The dub is a copy of the cut: same lines, same takes, nothing translated yet.
    for bad in ["", "Spanish", "e", "es-", "es-x"] {
        let mut dub = original.clone();
        assert!(
            dub.apply(Command::Dub {
                language: bad.into()
            })
            .is_err(),
            "{bad}"
        );
    }
    let mut dub = original.clone();
    dub.apply(Command::Dub {
        language: "es".into(),
    })
    .unwrap();
    assert!(
        dub.apply(Command::Dub {
            language: "fr".into()
        })
        .is_err()
    );
    let library = [("maya-en", "en"), ("maya-es", "es-MX")];
    assert_eq!(
        dub.dub_gaps(&library),
        vec![
            Gap::OtherLanguage {
                speaker: maya.id,
                voice: "maya-en".into(),
                language: "en".into()
            },
            Gap::MissingVoice {
                speaker: theo.id,
                voice: "theo-en".into()
            },
            Gap::Untranslated { turn: ask },
            Gap::Untranslated { turn: reply },
        ]
    );
    let flagged = dub.issues(&[]);
    assert_eq!(
        flagged
            .iter()
            .filter(|f| f.check == Check::Untranslated)
            .count(),
        2
    );
    assert!(
        original
            .issues(&[])
            .iter()
            .all(|f| f.check != Check::Untranslated)
    );

    // An untranslated line is never re-spoken: its original take stays.
    let before = span(&dub, ask);
    assert!(dub.apply(take(ask, S, TurnTiming::Keep)).is_err());
    assert_eq!(span(&dub, ask), before);

    // Map a voice, translate one line and speak it longer, rippling only the dub.
    let mut spanish = maya.clone();
    spanish.voice_id = Some("maya-es".into());
    dub.apply(Command::SetSpeaker { speaker: spanish }).unwrap();
    dub.apply(Command::EditTurn {
        turn: ask,
        speaker_id: maya.id,
        performance: Performance::from_text("¿Listos?"),
    })
    .unwrap();
    dub.apply(take(ask, 3 * S / 2, TurnTiming::Ripple)).unwrap();
    assert_eq!(span(&dub, ask).1, 3 * S / 2);
    assert_eq!(span(&dub, reply).0, 3 * S / 2);
    assert_eq!(
        span(&dub, reply).2,
        span(&original, reply).2,
        "original audio kept"
    );
    assert_eq!(
        span(&original, reply).0,
        S,
        "the original cut keeps its timing"
    );
    dub.apply(Command::SetTurnGap {
        turn: reply,
        gap_us: 200_000,
    })
    .unwrap();
    assert_eq!(span(&dub, reply).0, 3 * S / 2 + 200_000);
    assert_eq!(
        dub.dub_gaps(&library),
        vec![
            Gap::MissingVoice {
                speaker: theo.id,
                voice: "theo-en".into()
            },
            Gap::Untranslated { turn: reply },
        ]
    );

    // The dub survives saving, and an older file loads as an undubbed cut.
    let saved = Project::from_json(&dub.to_json().unwrap()).unwrap();
    assert_eq!(saved, dub);
    let mut old = serde_json::to_value(&original).unwrap();
    old["schema_version"] = 22.into();
    let migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(migrated.dub, None);
    assert!(migrated.turns.iter().all(|t| t.original.is_none()));
}

#[test]
fn schema_23_keeps_legacy_fades_and_voice_sound_until_edited() {
    let (mut project, track, clip) = project_with_narration_clip();
    project.tracks[1].clips[0].fade_in_us = S;
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 23.into();
    for lane in old["tracks"].as_array_mut().unwrap() {
        lane.as_object_mut().unwrap().remove("de_ess");
    }
    let mut migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(migrated, project);
    let points = migrated.tracks[1].clips[0].visible_curve(Parameter::Volume, 1.0);
    assert!((gain_at(&points, S / 2) - 0.5).abs() < f32::EPSILON);
    migrated
        .apply(Command::Automation {
            parameter: Parameter::Volume,
            track,
            clip,
            points: points.clone(),
        })
        .unwrap();
    migrated
        .apply(Command::DeEss { track, amount: 0.4 })
        .unwrap();
    assert_eq!(migrated.tracks[1].clips[0].fade_in_us, 0);
    let saved = migrated.to_json().unwrap();
    assert_eq!(Project::from_json(&saved).unwrap(), migrated);
    assert!(
        migrated
            .apply(Command::Automation {
                parameter: Parameter::Volume,
                track,
                clip,
                points: vec![points[0]; 2]
            })
            .is_err()
    );
    assert!(
        migrated
            .apply(Command::DeEss { track, amount: 1.5 })
            .is_err()
    );
    assert_eq!(saved, migrated.to_json().unwrap());
}

#[test]
fn independent_curves_follow_source_time_and_schema_24_keeps_volume() {
    let (mut project, track, clip) = project_with_narration_clip();
    let points = vec![
        GainPoint {
            bend: 0.0,
            source_us: 0,
            level: 0.0,
        },
        GainPoint {
            bend: 0.0,
            source_us: 10 * S,
            level: 1.0,
        },
    ];
    project.tracks[1].clips[0].automation = points.clone();
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 24.into();
    let mut migrated = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(project, migrated);
    let set = |parameter, points| Command::Automation {
        track,
        clip,
        parameter,
        points,
    };
    migrated.apply(set(Parameter::Pan, points.clone())).unwrap();
    migrated.apply(set(Parameter::Air, points.clone())).unwrap();
    migrated.apply(set(Parameter::Pan, vec![])).unwrap();
    let mut saved = Project::from_json(&migrated.to_json().unwrap()).unwrap();
    saved.split_clip(track, clip, 7 * S).unwrap();
    let right = &saved.tracks[1].clips[1];
    assert_eq!(right.curve(Parameter::Pan), []);
    assert_eq!(right.automation, points);
    assert!((right.visible_curve(Parameter::Air, 0.6)[0].level - 0.5).abs() < 1e-6);
}

#[test]
fn curved_automation_keeps_its_shape_through_cuts_and_reopening() {
    let (mut project, track, clip) = project_with_narration_clip();
    let points = vec![
        GainPoint {
            source_us: 0,
            level: 0.0,
            bend: 0.8,
        },
        GainPoint {
            source_us: 10 * S,
            level: 1.0,
            bend: 0.0,
        },
    ];
    assert!((gain_at(&points, 5 * S) - 0.9).abs() < 1e-6);
    let apply = |points| Command::Automation {
        track,
        clip,
        parameter: Parameter::Volume,
        points,
    };
    let mut invalid = points.clone();
    invalid[0].bend = 1.0;
    assert!(project.apply(apply(invalid)).is_err());
    project.apply(apply(points.clone())).unwrap();
    project.split_clip(track, clip, 7 * S).unwrap();
    let saved = Project::from_json(&project.to_json().unwrap()).unwrap();
    for half in &saved.tracks[1].clips {
        let visible = half.visible_curve(Parameter::Volume, 1.0);
        assert_eq!(visible.len(), 2);
        for step in 0..=20 {
            let source = half.source_in_us + half.source_len() * step / 20;
            assert!((gain_at(&visible, source) - gain_at(&points, source)).abs() < 1e-6);
        }
    }
}

#[test]
fn old_preset_keeps_custom_automation_dormant_and_defaults_to_linear() {
    let (mut project, track, clip) = project_with_narration_clip();
    let lane = &mut project.tracks[1];
    lane.effects = Some(Effects::new(Preset::Podcast));
    let mut old = serde_json::to_value(&project).unwrap();
    old["schema_version"] = 25.into();
    let voice = &mut old["tracks"][1];
    voice.as_object_mut().unwrap().remove("preset_tone");
    voice["clips"][0]["curves"] =
        serde_json::json!({"air":[{"source_us":0,"level":0.0},{"source_us":10*S,"level":1.0}]});
    let mut restored = Project::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(restored.tracks[1].clips[0].curve(Parameter::Air), []);
    let points = vec![GainPoint {
        source_us: 0,
        level: 0.8,
        bend: 0.0,
    }];
    restored
        .apply(Command::Automation {
            track,
            clip,
            parameter: Parameter::Air,
            points: points.clone(),
        })
        .unwrap();
    restored
        .apply(Command::TrackEffects {
            track,
            effects: None,
        })
        .unwrap();
    assert!((gain_at(restored.tracks[1].clips[0].curve(Parameter::Air), 5 * S) - 0.5).abs() < 1e-6);
    restored
        .apply(Command::TrackEffects {
            track,
            effects: Some(Effects::new(Preset::Podcast)),
        })
        .unwrap();
    assert_eq!(restored.tracks[1].clips[0].curve(Parameter::Air), points);
}

#[test]
fn several_clips_move_copy_and_delete_as_one_edit() {
    let (mut project, picture, sound) = linked_pair();
    let start = |project: &Project, at: ClipAt| {
        let lane = project.track(at.track).unwrap();
        let mut clips = lane.clips.iter();
        clips.find(|clip| clip.id == at.clip).unwrap().start_us
    };
    let length = project.track(picture.track).unwrap().clips[0].duration_us;
    let stay = |at: ClipAt| ClipMove {
        track: at.track,
        clip: at.clip,
        to: at.track,
    };
    let before = (start(&project, picture), start(&project, sound));

    // Its linked sound moves once, named or not.
    for clips in [vec![stay(picture), stay(sound)], vec![stay(picture)]] {
        let mut moved = project.clone();
        moved
            .apply(Command::MoveClips {
                clips,
                by_us: 3 * S as i64,
            })
            .unwrap();
        assert_eq!(start(&moved, picture), before.0 + 3 * S);
        assert_eq!(start(&moved, sound), before.1 + 3 * S);
    }

    // Copies are their own pair: trimming one leaves the originals alone.
    let original = project.clone();
    let copies = project
        .apply(Command::DuplicateClips {
            clips: vec![stay(picture)],
            by_us: length as i64 + 2 * S as i64,
            ids: Vec::new(),
        })
        .unwrap()
        .created;
    assert_eq!(copies.len(), 2);
    let copy = ClipAt {
        clip: copies[0],
        ..picture
    };
    assert_eq!(project.linked(copy.track, copy.clip).unwrap().len(), 2);
    let at = start(&project, copy);
    project
        .apply(Command::Trim {
            track: copy.track,
            clip: copy.clip,
            start_us: at + S,
            end_us: at + length,
        })
        .unwrap();
    for (now, was) in project.tracks.iter().zip(&original.tracks) {
        for clip in &was.clips {
            assert!(now.clips.contains(clip), "the original is unchanged");
        }
    }
    assert_eq!(project.assets, original.assets);

    // One clip may take another's old place.
    let mut shifted = project.clone();
    shifted
        .apply(Command::MoveClips {
            clips: vec![stay(picture), stay(copy)],
            by_us: (length + 3 * S) as i64,
        })
        .unwrap();

    // A collision, the wrong kind of lane, time before zero or a repeated clip changes nothing.
    let kept = project.clone();
    let music = ClipMove {
        to: sound.track,
        ..stay(picture)
    };
    for (clips, by_us) in [
        (vec![stay(picture)], length as i64 + 2 * S as i64),
        (vec![music], 100 * S as i64),
        (vec![stay(picture), stay(copy)], -(before.0 as i64) - 1),
        (vec![stay(picture), stay(picture)], 100 * S as i64),
        (Vec::new(), 1),
    ] {
        assert!(project.apply(Command::MoveClips { clips, by_us }).is_err());
        assert_eq!(project, kept);
    }

    project
        .apply(Command::DeleteClips {
            clips: vec![picture, sound, copy],
        })
        .unwrap();
    assert!(project.tracks.iter().all(|track| track.clips.is_empty()));
}

#[test]
fn replaying_a_duplicate_makes_the_same_clips() {
    let (project, picture, _) = linked_pair();
    let command = Command::DuplicateClips {
        clips: vec![ClipMove {
            track: picture.track,
            clip: picture.clip,
            to: picture.track,
        }],
        by_us: 60 * S as i64,
        ids: Vec::new(),
    };
    let (mut first, mut again) = (project.clone(), project);
    let made = first.apply(command.clone()).unwrap();
    let pinned = command.pinned(&made);
    assert_eq!(again.apply(pinned.clone()).unwrap(), made);
    assert!(again.apply(pinned).is_err(), "those IDs are taken now");
}

#[test]
fn a_bypassed_curve_is_kept_with_its_own_tone_bank() {
    let (mut project, track, clip) = project_with_narration_clip();
    let start = project.track(track).unwrap().clips[0].start_us;
    let air = |level| Command::Automation {
        track,
        clip,
        parameter: Parameter::Air,
        points: vec![GainPoint {
            source_us: 0,
            level,
            bend: 0.0,
        }],
    };
    let bypass = |bypassed| Command::AutomationBypass {
        track,
        clip,
        parameter: Parameter::Air,
        bypassed,
    };
    let heard = |project: &Project| {
        let (level, from_clip) = project
            .track(track)
            .unwrap()
            .heard_at(Parameter::Air, start);
        from_clip.then_some(level)
    };
    assert!(project.apply(bypass(true)).is_err(), "nothing to bypass");
    project.apply(air(0.9)).unwrap();
    assert_eq!(heard(&project), Some(0.9));
    project.apply(bypass(true)).unwrap();
    assert_eq!(heard(&project), None);

    // The preset has its own curves, on or off, and reordering its devices moves none of them.
    let mut effects = Effects::new(Preset::Podcast);
    let switch = |effects| Command::TrackEffects { track, effects };
    project.apply(switch(Some(effects.clone()))).unwrap();
    assert!(project.track(track).unwrap().clips[0].bypassed.is_empty());
    project.apply(air(0.2)).unwrap();
    effects.move_stage(effects.order[0], 2);
    effects.toggle(effects.order[0]);
    project.apply(switch(Some(effects))).unwrap();
    assert_eq!(heard(&project), Some(0.2));
    project.apply(switch(None)).unwrap();
    assert_eq!(heard(&project), None);
    let saved = Project::from_json(&project.to_json().unwrap()).unwrap();
    assert_eq!(saved, project);

    // Both halves of a split keep it, and drawing it again is heard.
    project
        .apply(Command::Split {
            track,
            clip,
            at_us: start + S,
            right: None,
        })
        .unwrap();
    let clips = &project.track(track).unwrap().clips;
    assert!(
        clips
            .iter()
            .all(|clip| clip.bypassed.contains(&Parameter::Air))
    );
    project.apply(air(0.7)).unwrap();
    assert_eq!(heard(&project), Some(0.7));
}

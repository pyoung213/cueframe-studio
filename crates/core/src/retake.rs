//! A sentence retake keeps the surrounding clips on their original source audio.
use crate::{
    Asset, AssetKind, Clip, ClipAt, Direction, EditError, Media, Micros, Performance, Project,
    TrackKind, TurnTiming, invalid, performance::Part,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Sentence {
    pub at: ClipAt,
    pub start_us: Micros,
    pub end_us: Micros,
    pub script: Performance,
    original: Clip,
    fit_us: Option<Micros>,
    splits: [uuid::Uuid; 2],
}

impl Sentence {
    pub fn fit(&self, target: Micros) -> Self {
        let mut fitted = self.clone();
        fitted.fit_us = Some(target);
        fitted
    }

    pub fn whole(at: ClipAt, original: Clip) -> Self {
        Self {
            at,
            start_us: original.start_us,
            end_us: original.end_us(),
            script: original.performance.clone().unwrap_or_default(),
            original,
            fit_us: None,
            splits: [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()],
        }
    }
}

impl Project {
    pub fn sentence(&self, at: ClipAt, word: usize) -> Result<Sentence, EditError> {
        let lane = self.track(at.track)?;
        let clip = &lane.clips[lane.clip_index(at.clip)?];
        if lane.kind != TrackKind::Narration || clip.link.is_some() {
            return invalid("Choose an unlinked narration clip.");
        }
        let (first, last, _, _) = self.sentence_range(clip, word)?;
        self.phrase(at, first, last)
    }

    pub fn phrase(&self, at: ClipAt, first: usize, last: usize) -> Result<Sentence, EditError> {
        let lane = self.track(at.track)?;
        let clip = &lane.clips[lane.clip_index(at.clip)?];
        if lane.kind != TrackKind::Narration || clip.link.is_some() {
            return invalid("Choose an unlinked narration clip.");
        }
        let (start_us, end_us) = self.phrase_range(clip, first, last)?;
        let spoken = self
            .spoken(clip)
            .ok_or_else(|| EditError::Invalid("Time this take first.".into()))?;
        let start = spoken.words[first].start;
        let end = spoken.words[last].end;
        let punctuation = spoken.text[end..]
            .chars()
            .take_while(|c| c.is_ascii_punctuation() || "…。！？”.»".contains(*c))
            .map(char::len_utf8)
            .sum::<usize>();
        let end = end + punctuation;
        let script = if let Some(performance) = clip
            .performance
            .as_ref()
            .filter(|p| p.plain_text() == spoken.text)
        {
            let mut offset = 0;
            let mut parts = Vec::new();
            for part in &performance.parts {
                match part {
                    Part::Text { text, style } => {
                        let from = start.saturating_sub(offset);
                        let to = end.saturating_sub(offset).min(text.len());
                        if from < to {
                            parts.push(Part::Text {
                                text: text[from..to].into(),
                                style: *style,
                            });
                        }
                        offset += text.len();
                    }
                    Part::Cue { .. } if offset >= start && offset < end => parts.push(part.clone()),
                    Part::Cue { .. } => {}
                }
            }
            Performance {
                parts,
                delivery: performance.delivery.clone(),
            }
        } else {
            Performance::from_text(&spoken.text[start..end])
        };
        Ok(Sentence {
            at,
            start_us,
            end_us,
            script,
            original: clip.clone(),
            fit_us: None,
            splits: [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()],
        })
    }

    pub fn replace_sentence(
        &mut self,
        selection: &Sentence,
        asset: Asset,
        (script, direction): (Performance, Direction),
        voice: String,
        timing: TurnTiming,
    ) -> Result<ClipAt, EditError> {
        let Sentence {
            at,
            start_us,
            end_us,
            original,
            ..
        } = selection;
        let lane = self.track(at.track)?;
        if &lane.clips[lane.clip_index(at.clip)?] != original {
            return invalid("This take changed. Select the sentence again.");
        }
        if asset.kind != AssetKind::Audio {
            return invalid("A sentence needs audio.");
        }
        let source = asset.duration_us.unwrap_or_default();
        let duration = selection.fit_us.unwrap_or(source);
        let speed = source as f64 / duration as f64;
        if !(0.9..=1.1).contains(&speed) {
            return invalid("Fit allows 0.90–1.10×. Regenerate or ripple the lane.");
        }
        let delta = i128::from(duration) - i128::from(end_us - start_us);
        let mut next = self.clone();
        let mut target = at.clip;
        if *start_us > original.start_us {
            target = next
                .apply(crate::Command::Split {
                    track: at.track,
                    clip: target,
                    at_us: *start_us,
                    right: Some(selection.splits[0]),
                })?
                .created[0];
        }
        if *end_us < original.end_us() {
            next.apply(crate::Command::Split {
                track: at.track,
                clip: target,
                at_us: *end_us,
                right: Some(selection.splits[1]),
            })?;
        }
        let old = next.remove_clip(at.track, target)?;
        if timing == TurnTiming::Ripple {
            let lane = next.track_mut(at.track)?;
            for later in lane.clips.iter_mut().filter(|c| c.start_us >= *end_us) {
                if later.link.is_some() {
                    return invalid("Unlink the later clips before rippling this lane.");
                }
                later.start_us = u64::try_from(i128::from(later.start_us) + delta)
                    .map_err(|_| EditError::Invalid("Retake exceeds the timeline.".into()))?;
            }
        }
        let mut take = Clip::new(asset.id, *start_us, 0, duration);
        take.speed = speed;
        transfer_curves(&old, &mut take);
        take.id = target;
        take.speaker_id = old.speaker_id;
        take.turn_id = old.turn_id;
        take.voice_id = Some(voice);
        take.performance = Some(script);
        take.direction = direction;
        take.gain_db = old.gain_db;
        take.label = old.label;
        take.color = old.color;
        take.fade_in_us = old.fade_in_us.min(duration);
        take.fade_out_us = old.fade_out_us.min(duration - take.fade_in_us);
        next.add_asset(asset)?;
        next.insert_clip(at.track, Media::Audio, take)?;
        next.validate()?;
        *self = next;
        Ok(ClipAt {
            track: at.track,
            clip: target,
        })
    }
}

fn transfer_curves(old: &Clip, take: &mut Clip) {
    let length = take.source_len();
    let remap = |parameter| {
        let mut points = old.visible_curve(parameter, 1.);
        for point in &mut points {
            point.source_us = (((point.source_us - old.source_in_us) as f64
                / old.source_len() as f64)
                * length as f64)
                .round() as Micros;
        }
        points.dedup_by_key(|point| point.source_us);
        points
    };
    if !old.automation.is_empty() {
        take.automation = remap(crate::Parameter::Volume);
    }
    take.bypassed.clone_from(&old.bypassed);
    for &parameter in old.curves.keys() {
        take.curves.insert(parameter, remap(parameter));
    }
}

impl Project {
    pub fn pause_after(&self, at: ClipAt, word: usize) -> Result<(Micros, Micros), EditError> {
        let lane = self.track(at.track)?;
        let clip = &lane.clips[lane.clip_index(at.clip)?];
        if lane.kind != TrackKind::Narration || clip.link.is_some() {
            return invalid("Choose an unlinked narration clip.");
        }
        let spoken = self
            .spoken(clip)
            .ok_or_else(|| EditError::Invalid("Time these words first.".into()))?;
        let Some([left, right, ..]) = spoken.words.get(word..) else {
            return invalid("Select a gap between two words.");
        };
        if !left.heard || !right.heard || left.end_us > right.start_us {
            return invalid("Time these words again.");
        }
        Ok((left.end_us, right.start_us))
    }

    pub fn change_pause(
        &mut self,
        at: ClipAt,
        word: usize,
        duration: Micros,
    ) -> Result<(), EditError> {
        if duration > 5_000_000 {
            return invalid("Enter a pause from 0 to 5000 ms.");
        }
        let (start, end) = self.pause_after(at, word)?;
        let current = end - start;
        if duration == current {
            return Ok(());
        }
        let mut next = self.clone();
        let split = start + current.min(duration) / 2;
        let right = next.split_clip(at.track, at.clip, split)?;
        let lane = next.track_mut(at.track)?;
        let index = lane.clip_index(right)?;
        let removed = current.saturating_sub(duration);
        let tail = &mut lane.clips[index];
        tail.source_in_us += tail.scaled(removed);
        tail.duration_us -= removed;
        tail.fade_out_us = tail.fade_out_us.min(tail.duration_us);
        tail.start_us += removed;
        for clip in &mut lane.clips[index..] {
            if clip.link.is_some() {
                return invalid("Unlink later clips before changing a pause.");
            }
            clip.start_us = clip.start_us + duration - current;
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
}

//! A sentence retake keeps the surrounding clips on their original source audio.
use crate::{
    Asset, AssetKind, Clip, ClipAt, EditError, Media, Micros, Performance, Project, TrackKind,
    TurnTiming, invalid, performance::Part,
};

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Sentence {
    pub at: ClipAt,
    pub start_us: Micros,
    pub end_us: Micros,
    pub script: Performance,
    original: Clip,
    splits: [uuid::Uuid; 2],
}

impl Sentence {
    pub fn whole(at: ClipAt, original: Clip) -> Self {
        Self {
            at,
            start_us: original.start_us,
            end_us: original.end_us(),
            script: original.performance.clone().unwrap_or_default(),
            original,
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
        let (first, last, start_us, end_us) = self.sentence_range(clip, word)?;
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
            Performance { parts }
        } else {
            Performance::from_text(&spoken.text[start..end])
        };
        Ok(Sentence {
            at,
            start_us,
            end_us,
            script,
            original: clip.clone(),
            splits: [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()],
        })
    }

    pub fn replace_sentence(
        &mut self,
        selection: &Sentence,
        asset: Asset,
        script: Performance,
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
        let duration = asset.duration_us.unwrap_or_default();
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
        take.id = target;
        take.speaker_id = old.speaker_id;
        take.turn_id = old.turn_id;
        take.voice_id = Some(voice);
        take.performance = Some(script);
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

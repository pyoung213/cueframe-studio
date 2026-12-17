use crate::{EditError, Micros, Performance, Project, Speaker};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    SetSpeaker {
        speaker: Speaker,
    },
    AddTurn {
        speaker_id: Uuid,
        performance: Performance,
    },
    Split {
        track: Uuid,
        clip: Uuid,
        at_us: Micros,
    },
    Trim {
        track: Uuid,
        clip: Uuid,
        start_us: Micros,
        end_us: Micros,
    },
    Move {
        track: Uuid,
        clip: Uuid,
        to: Uuid,
        start_us: Micros,
    },
    Delete {
        track: Uuid,
        clip: Uuid,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandResult {
    pub created: Vec<Uuid>,
}

impl Project {
    pub fn apply(&mut self, command: Command) -> Result<CommandResult, EditError> {
        let mut result = CommandResult::default();
        match command {
            Command::SetSpeaker { speaker } => {
                let id = speaker.id;
                let creating = !self.cast.iter().any(|role| role.id == id);
                self.set_speaker(speaker)?;
                if creating {
                    result.created.push(id);
                }
            }
            Command::AddTurn {
                speaker_id,
                performance,
            } => {
                result.created.push(self.add_turn(speaker_id, performance)?);
            }
            Command::Split { track, clip, at_us } => {
                result.created.push(self.split_clip(track, clip, at_us)?);
            }
            Command::Trim {
                track,
                clip,
                start_us,
                end_us,
            } => self.trim_clip(track, clip, start_us, end_us)?,
            Command::Move {
                track,
                clip,
                to,
                start_us,
            } => self.move_clip(track, clip, to, start_us)?,
            Command::Delete { track, clip } => {
                self.remove_clip(track, clip)?;
            }
        }
        Ok(result)
    }
}

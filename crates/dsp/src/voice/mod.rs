mod allocator;
mod mono;

pub use allocator::{Allocation, Note, Steal, VoiceAllocator, VoiceState};
pub use mono::{Glide, MonoAction, MonoVoice};

use std::ops::Range;

pub const KEYS: usize = 128;
pub const SUSTAIN_CONTROL: u8 = 64;
pub const MOD_WHEEL_CONTROL: u8 = 1;
pub const RESET_CONTROLLERS: u8 = 121;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    NoteOn { note: Note, velocity: f32 },
    NoteOff { note: Note },
    Choke { note: Note },
    PitchBend { normalized: f32 },
    Control { number: u8, value: f32 },
    AllNotesOff,
}

pub struct Controllers {
    bend_range_semitones: f32,
    bend: f32,
    values: [f32; KEYS],
}

impl Controllers {
    pub fn new(bend_range_semitones: f32) -> Self {
        let mut controllers = Self {
            bend_range_semitones: 0.0,
            bend: 0.0,
            values: [0.0; KEYS],
        };
        controllers.set_bend_range(bend_range_semitones);
        controllers
    }

    pub fn set_bend_range(&mut self, semitones: f32) {
        self.bend_range_semitones = if semitones.is_finite() {
            semitones.clamp(0.0, 48.0)
        } else {
            0.0
        };
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::PitchBend { normalized } => self.bend = unit(normalized, -1.0),
            Event::Control {
                number: RESET_CONTROLLERS,
                ..
            } => {
                self.bend = 0.0;
                self.values = [0.0; KEYS];
            }
            Event::Control { number, value } => {
                if let Some(slot) = self.values.get_mut(usize::from(number)) {
                    *slot = unit(value, 0.0);
                }
            }
            _ => {}
        }
    }

    pub fn bend_semitones(&self) -> f32 {
        self.bend * self.bend_range_semitones
    }

    pub fn control(&self, number: u8) -> f32 {
        self.values.get(usize::from(number)).copied().unwrap_or(0.0)
    }

    pub fn sustain(&self) -> bool {
        self.control(SUSTAIN_CONTROL) >= 0.5
    }
}

fn unit(value: f32, low: f32) -> f32 {
    if value.is_finite() {
        value.clamp(low, 1.0)
    } else {
        0.0
    }
}

pub struct BlockSplitter {
    frames: usize,
    position: usize,
}

impl BlockSplitter {
    pub fn new(frames: usize) -> Self {
        Self {
            frames,
            position: 0,
        }
    }

    pub fn until(&mut self, timing: usize) -> Range<usize> {
        let start = self.position;
        self.position = timing.clamp(start, self.frames);
        start..self.position
    }

    pub fn rest(&mut self) -> Range<usize> {
        self.until(self.frames)
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;

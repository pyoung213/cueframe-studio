pub const NOTE_STACK: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glide {
    Off,
    Always,
    Legato,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MonoAction {
    None,
    Trigger { key: u8, velocity: f32 },
    Legato { key: u8 },
    Release,
}

pub struct MonoVoice {
    stack: [(u8, f32); NOTE_STACK],
    held: usize,
    legato: bool,
    glide: Glide,
    glide_samples: u32,
    sustain: bool,
    sustained: bool,
    sounding: bool,
    played: bool,
    velocity: f32,
    pitch_semitones: f32,
    start_semitones: f64,
    target_semitones: f64,
    glide_length: u32,
    remaining: u32,
}

impl MonoVoice {
    pub fn new(legato: bool, glide: Glide) -> Self {
        Self {
            stack: [(0, 0.0); NOTE_STACK],
            held: 0,
            legato,
            glide,
            glide_samples: 0,
            sustain: false,
            sustained: false,
            sounding: false,
            played: false,
            velocity: 0.0,
            pitch_semitones: 0.0,
            start_semitones: 0.0,
            target_semitones: 0.0,
            glide_length: 0,
            remaining: 0,
        }
    }

    pub fn set_legato(&mut self, legato: bool) {
        self.legato = legato;
    }

    pub fn set_glide(&mut self, glide: Glide, time_ms: f32, sample_rate_hz: f32) {
        self.glide = glide;
        let samples = f64::from(time_ms) * f64::from(sample_rate_hz) / 1000.0;
        self.glide_samples = if samples > 0.0 {
            samples.round().min(f64::from(u32::MAX)) as u32
        } else {
            0
        };
    }

    pub fn pitch_semitones(&self) -> f32 {
        self.pitch_semitones
    }

    pub fn current_key(&self) -> Option<u8> {
        self.held.checked_sub(1).map(|top| self.stack[top].0)
    }

    pub fn next_pitch_semitones(&mut self) -> f32 {
        if self.remaining > 0 {
            self.remaining -= 1;
            let left = f64::from(self.remaining) / f64::from(self.glide_length);
            self.pitch_semitones = (self.target_semitones
                - (self.target_semitones - self.start_semitones) * left)
                as f32;
        }
        self.pitch_semitones
    }

    pub fn note_on(&mut self, key: u8, velocity: f32) -> MonoAction {
        let velocity = if velocity.is_finite() {
            velocity.min(1.0)
        } else {
            0.0
        };
        if velocity <= 0.0 {
            return self.note_off(key);
        }
        let overlapping = self.held > 0;
        self.remove(key);
        if self.held == NOTE_STACK {
            self.stack.copy_within(1.., 0);
            self.held -= 1;
        }
        self.stack[self.held] = (key, velocity);
        self.held += 1;
        let glide = match self.glide {
            Glide::Off => false,
            Glide::Always => self.played,
            Glide::Legato => overlapping,
        };
        self.move_to(key, glide);
        self.played = true;
        self.sustained = false;
        if overlapping && self.legato {
            return MonoAction::Legato { key };
        }
        self.sounding = true;
        self.velocity = velocity;
        MonoAction::Trigger {
            key,
            velocity: self.velocity,
        }
    }

    pub fn note_off(&mut self, key: u8) -> MonoAction {
        let was_current = self.current_key() == Some(key);
        if !self.remove(key) || !was_current {
            return MonoAction::None;
        }
        match self.held.checked_sub(1).map(|top| self.stack[top]) {
            Some((previous, velocity)) => {
                self.move_to(previous, self.glide != Glide::Off);
                if self.legato {
                    MonoAction::Legato { key: previous }
                } else {
                    self.velocity = velocity;
                    MonoAction::Trigger {
                        key: previous,
                        velocity,
                    }
                }
            }
            None if self.sustain => {
                self.sustained = true;
                MonoAction::None
            }
            None => self.release(),
        }
    }

    pub fn set_sustain(&mut self, down: bool) -> MonoAction {
        self.sustain = down;
        if !down && self.sustained && self.held == 0 {
            self.sustained = false;
            return self.release();
        }
        MonoAction::None
    }

    pub fn release_all(&mut self) -> MonoAction {
        self.held = 0;
        self.sustained = false;
        if self.sounding {
            self.release()
        } else {
            MonoAction::None
        }
    }

    fn release(&mut self) -> MonoAction {
        self.sounding = false;
        MonoAction::Release
    }

    fn remove(&mut self, key: u8) -> bool {
        let Some(index) = self.stack[..self.held]
            .iter()
            .position(|&(held, _)| held == key)
        else {
            return false;
        };
        self.stack.copy_within(index + 1..self.held, index);
        self.held -= 1;
        true
    }

    fn move_to(&mut self, key: u8, glide: bool) {
        self.target_semitones = f64::from(key);
        self.start_semitones = f64::from(self.pitch_semitones);
        if glide && self.glide_samples > 0 {
            self.remaining = self.glide_samples;
            self.glide_length = self.glide_samples;
        } else {
            self.remaining = 0;
            self.pitch_semitones = f32::from(key);
        }
    }
}

#[cfg(test)]
#[path = "mono_tests.rs"]
mod tests;

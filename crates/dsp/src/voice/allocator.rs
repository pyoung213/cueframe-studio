#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Steal {
    Oldest,
    Quietest,
    Lowest,
    Highest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceState {
    Idle,
    Held,
    Sustained,
    Released,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    pub channel: u8,
    pub key: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Allocation {
    pub voice: usize,
    pub stolen: Option<Note>,
    pub same_key: bool,
}

#[derive(Clone, Copy)]
struct Slot {
    note: Note,
    velocity: f32,
    state: VoiceState,
    started: u64,
    released: u64,
}

pub struct VoiceAllocator<const VOICES: usize> {
    slots: [Slot; VOICES],
    steal: Steal,
    sustain: bool,
    clock: u64,
    polyphony: usize,
}

impl<const VOICES: usize> VoiceAllocator<VOICES> {
    pub fn new(steal: Steal) -> Self {
        Self {
            slots: [Slot {
                note: Note { channel: 0, key: 0 },
                velocity: 0.0,
                state: VoiceState::Idle,
                started: 0,
                released: 0,
            }; VOICES],
            steal,
            sustain: false,
            clock: 0,
            polyphony: VOICES,
        }
    }

    pub fn set_polyphony(&mut self, voices: usize) {
        self.polyphony = voices.clamp(1, VOICES.max(1)).min(VOICES);
    }

    pub fn set_steal(&mut self, steal: Steal) {
        self.steal = steal;
    }

    pub fn state(&self, voice: usize) -> VoiceState {
        self.slots
            .get(voice)
            .map_or(VoiceState::Idle, |slot| slot.state)
    }

    pub fn note(&self, voice: usize) -> Option<Note> {
        let slot = self.slots.get(voice)?;
        (slot.state != VoiceState::Idle).then_some(slot.note)
    }

    pub fn velocity(&self, voice: usize) -> f32 {
        self.slots.get(voice).map_or(0.0, |slot| slot.velocity)
    }

    pub fn note_on(
        &mut self,
        note: Note,
        velocity: f32,
        level: impl Fn(usize) -> f32,
    ) -> Option<Allocation> {
        let velocity = if velocity.is_finite() {
            velocity.min(1.0)
        } else {
            0.0
        };
        if velocity <= 0.0 {
            self.note_off(note);
            return None;
        }
        if VOICES == 0 {
            return None;
        }
        self.clock += 1;
        let same = self.find(|slot| slot.state != VoiceState::Idle && slot.note == note);
        let voice = same
            .or_else(|| {
                self.slots[..self.polyphony]
                    .iter()
                    .position(|slot| slot.state == VoiceState::Idle)
            })
            .or_else(|| self.earliest_released(VoiceState::Released))
            .or_else(|| self.earliest_released(VoiceState::Sustained))
            .unwrap_or_else(|| self.victim(level));
        let previous = self.slots[voice];
        let stolen =
            (same.is_none() && previous.state != VoiceState::Idle).then_some(previous.note);
        self.slots[voice] = Slot {
            note,
            velocity,
            state: VoiceState::Held,
            started: self.clock,
            released: 0,
        };
        Some(Allocation {
            voice,
            stolen,
            same_key: same.is_some(),
        })
    }

    pub fn note_off(&mut self, note: Note) -> Option<usize> {
        let voice = self.find(|slot| slot.state == VoiceState::Held && slot.note == note)?;
        self.clock += 1;
        self.slots[voice].released = self.clock;
        if self.sustain {
            self.slots[voice].state = VoiceState::Sustained;
            return None;
        }
        self.slots[voice].state = VoiceState::Released;
        Some(voice)
    }

    pub fn choke(&mut self, note: Note) -> Option<usize> {
        let voice = self.find(|slot| slot.state != VoiceState::Idle && slot.note == note)?;
        self.slots[voice].state = VoiceState::Idle;
        Some(voice)
    }

    pub fn set_sustain(&mut self, down: bool, mut release: impl FnMut(usize)) {
        self.sustain = down;
        if down {
            return;
        }
        self.clock += 1;
        for (voice, slot) in self.slots.iter_mut().enumerate() {
            if slot.state == VoiceState::Sustained {
                slot.state = VoiceState::Released;
                slot.released = self.clock;
                release(voice);
            }
        }
    }

    pub fn release_all(&mut self, mut release: impl FnMut(usize)) {
        self.clock += 1;
        for (voice, slot) in self.slots.iter_mut().enumerate() {
            if matches!(slot.state, VoiceState::Held | VoiceState::Sustained) {
                slot.state = VoiceState::Released;
                slot.released = self.clock;
                release(voice);
            }
        }
    }

    pub fn finished(&mut self, voice: usize) -> bool {
        match self.slots.get_mut(voice) {
            Some(slot) if slot.state == VoiceState::Released => {
                slot.state = VoiceState::Idle;
                true
            }
            _ => false,
        }
    }

    fn find(&self, matches: impl Fn(&Slot) -> bool) -> Option<usize> {
        self.slots.iter().position(matches)
    }

    fn earliest_released(&self, state: VoiceState) -> Option<usize> {
        (0..self.polyphony)
            .filter(|&voice| self.slots[voice].state == state)
            .min_by_key(|&voice| self.slots[voice].released)
    }

    fn victim(&self, level: impl Fn(usize) -> f32) -> usize {
        let started = |voice: &usize| self.slots[*voice].started;
        let key = |voice: &usize| self.slots[*voice].note.key;
        let voices = 0..self.polyphony;
        let chosen = match self.steal {
            Steal::Oldest => voices.min_by_key(started),
            Steal::Lowest => voices.min_by_key(|voice| (key(voice), started(voice))),
            Steal::Highest => voices.min_by_key(|voice| (u8::MAX - key(voice), started(voice))),
            Steal::Quietest => voices.min_by(|a, b| {
                let quiet = |voice: usize| {
                    let level = level(voice);
                    if level.is_nan() { 0.0 } else { level.abs() }
                };
                quiet(*a)
                    .total_cmp(&quiet(*b))
                    .then(started(a).cmp(&started(b)))
            }),
        };
        chosen.unwrap_or(0)
    }
}

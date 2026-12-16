pub struct Lookahead {
    audio: Vec<f32>,
    write: usize,
    candidates: Vec<(usize, f32)>,
    front: usize,
    count: usize,
    clock: usize,
    delay_samples: usize,
}

impl Lookahead {
    pub fn new(delay_samples: usize) -> Option<Self> {
        let length = delay_samples.checked_add(1)?;
        Some(Self {
            audio: vec![0.0; length],
            write: 0,
            candidates: vec![(0, 0.0); length],
            front: 0,
            count: 0,
            clock: 0,
            delay_samples,
        })
    }

    pub fn delay_samples(&self) -> usize {
        self.delay_samples
    }

    pub fn reset(&mut self) {
        self.audio.fill(0.0);
        self.write = 0;
        self.front = 0;
        self.count = 0;
        self.clock = 0;
    }

    pub fn process(&mut self, input: f32) -> (f32, f32) {
        self.process_sidechain(input, input.abs())
    }

    pub fn process_sidechain(&mut self, audio: f32, level: f32) -> (f32, f32) {
        let length = self.audio.len();
        self.audio[self.write] = audio;
        self.write = (self.write + 1) % length;
        let delayed = self.audio[self.write];
        let level = if level.is_nan() { 0.0 } else { level };
        if self.count > 0 && self.clock - self.candidates[self.front].0 > self.delay_samples {
            self.front = (self.front + 1) % length;
            self.count -= 1;
        }
        while self.count > 0 {
            let back = (self.front + self.count - 1) % length;
            if self.candidates[back].1 > level {
                break;
            }
            self.count -= 1;
        }
        let back = (self.front + self.count) % length;
        self.candidates[back] = (self.clock, level);
        self.count += 1;
        self.clock += 1;
        (delayed, self.candidates[self.front].1)
    }
}

#[cfg(test)]
#[path = "lookahead_tests.rs"]
mod tests;

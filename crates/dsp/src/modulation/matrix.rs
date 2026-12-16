use crate::ramp::LinearRamp;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub source: usize,
    pub destination: usize,
    pub amount: f32,
}

struct Slot {
    active: Option<(usize, usize)>,
    next: Option<Route>,
    switching: bool,
    target: f32,
    amount: LinearRamp,
}

impl Slot {
    fn new() -> Self {
        Self {
            active: None,
            next: None,
            switching: false,
            target: 0.0,
            amount: LinearRamp::new(0.0),
        }
    }

    fn assign(&mut self, route: Option<Route>, smoothing: u32) {
        let pair = route.map(|route| (route.source, route.destination));
        let amount = route.map_or(0.0, |route| route.amount);
        if self.active.is_none() || self.active == pair {
            self.active = pair;
            self.switching = false;
            self.next = None;
            self.retarget(amount, smoothing);
        } else if self.switching && self.next.map(|next| (next.source, next.destination)) == pair {
            self.next = route;
        } else {
            self.next = route;
            self.switching = true;
            self.retarget(0.0, smoothing);
        }
        self.settle_switch(smoothing);
    }

    fn retarget(&mut self, target: f32, smoothing: u32) {
        if target != self.target || smoothing == 0 {
            self.target = target;
            self.amount.set_target(target, smoothing);
        }
    }

    fn settle_switch(&mut self, smoothing: u32) {
        if self.switching && self.amount.is_settled() {
            self.switching = false;
            self.active = self.next.map(|route| (route.source, route.destination));
            if let Some(route) = self.next.take() {
                self.retarget(route.amount, smoothing);
            }
        }
    }
}

pub struct ModMatrix<const SOURCES: usize, const DESTINATIONS: usize, const ROUTES: usize> {
    sources: [LinearRamp; SOURCES],
    slots: [Slot; ROUTES],
    smoothing: u32,
}

impl<const SOURCES: usize, const DESTINATIONS: usize, const ROUTES: usize>
    ModMatrix<SOURCES, DESTINATIONS, ROUTES>
{
    pub fn new(smoothing_ms: f32, sample_rate_hz: f32) -> Self {
        let mut matrix = Self {
            sources: std::array::from_fn(|_| LinearRamp::new(0.0)),
            slots: std::array::from_fn(|_| Slot::new()),
            smoothing: 0,
        };
        matrix.set_smoothing(smoothing_ms, sample_rate_hz);
        matrix
    }

    pub fn set_smoothing(&mut self, smoothing_ms: f32, sample_rate_hz: f32) {
        let samples = f64::from(smoothing_ms) * f64::from(sample_rate_hz) / 1000.0;
        self.smoothing = if samples.is_finite() {
            samples.clamp(0.0, f64::from(u32::MAX)).round() as u32
        } else {
            0
        };
    }

    pub fn set_route(&mut self, slot: usize, route: Option<Route>) -> bool {
        let valid =
            route.is_none_or(|route| route.source < SOURCES && route.destination < DESTINATIONS);
        let Some(target) = self.slots.get_mut(slot).filter(|_| valid) else {
            return false;
        };
        let route = route.map(|route| Route {
            amount: finite_or_zero(route.amount).clamp(-1.0, 1.0),
            ..route
        });
        target.assign(route, self.smoothing);
        true
    }

    pub fn set_source(&mut self, source: usize, value: f32) {
        if let Some(ramp) = self.sources.get_mut(source) {
            ramp.set_target(finite_or_zero(value), self.smoothing);
        }
    }

    pub fn write_source(&mut self, source: usize, value: f32) {
        if let Some(ramp) = self.sources.get_mut(source) {
            ramp.set_target(finite_or_zero(value), 0);
        }
    }

    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            slot.amount.finish();
            slot.settle_switch(0);
        }
        self.sources.iter_mut().for_each(LinearRamp::finish);
    }

    pub fn process(&mut self) -> [f32; DESTINATIONS] {
        let values: [f32; SOURCES] = std::array::from_fn(|i| self.sources[i].next_value());
        let mut outputs = [0.0; DESTINATIONS];
        for slot in &mut self.slots {
            let amount = slot.amount.next_value();
            if let Some((source, destination)) = slot.active {
                outputs[destination] += amount * values[source];
            }
            slot.settle_switch(self.smoothing);
        }
        outputs
    }
}

fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
#[path = "matrix_tests.rs"]
mod tests;

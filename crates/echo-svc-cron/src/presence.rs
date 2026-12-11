use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceState {
    Present,
    Arrived,
    Left,
    Looking,
}

pub struct Facts {
    pub absent_seconds: u64,
}

#[derive(Default)]
pub struct Presence;

impl Presence {
    pub fn sample(&mut self, _at: Duration, _seen: bool, _engaged: Option<bool>) {}

    pub fn check(&self, _want: PresenceState, _armed_at: Duration, _min_absent: Duration) -> Option<Facts> {
        None
    }
}

#[cfg(test)]
mod tests;

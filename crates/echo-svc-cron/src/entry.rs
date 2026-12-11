use super::{CronError, WakeId};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Session,
    Durable,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Kind {
    At(Timestamp),
    Every {
        period: Duration,
        max_fires: Option<u32>,
        until: Option<Timestamp>,
    },
    Watch(WatchSpec),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WatchSpec;

impl Kind {
    pub(super) fn next_after(&self, now: Timestamp, min_period: Duration) -> Result<Timestamp, CronError> {
        match *self {
            Self::At(at) if at > now => Ok(at),
            Self::At(_) => Err(CronError::InPast),
            Self::Every { period, .. } if period < min_period => Err(CronError::PeriodTooShort),
            Self::Every {
                period,
                max_fires,
                until,
            } => {
                let next = now.checked_add(period).map_err(|_| CronError::InPast)?;
                if max_fires == Some(0) || until.is_some_and(|until| next > until) {
                    return Err(CronError::InPast);
                }
                Ok(next)
            }
            Self::Watch(_) => Err(CronError::Unavailable),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    pub scope: Scope,
    pub prompt: String,
    pub params: Option<Map<String, Value>>,
    pub label: Option<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum ArmedBy {
    Voice,
    Runner,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Arm {
    pub at: Timestamp,
    pub by: ArmedBy,
    pub speak: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Armed {
    pub(super) entry: Entry,
    pub(super) arm: Arm,
    pub(super) next: Timestamp,
}

impl Armed {
    pub(super) fn advance(&mut self, now: Timestamp) -> bool {
        let Kind::Every { max_fires, .. } = &mut self.entry.kind else {
            return false;
        };
        if let Some(left) = max_fires {
            *left = left.saturating_sub(1);
        }
        let Ok(next) = self.entry.kind.next_after(now, Duration::ZERO) else {
            return false;
        };
        self.next = next;
        true
    }
}

pub struct Due {
    pub id: WakeId,
    pub prompt: String,
    pub params: Option<Map<String, Value>>,
    pub scope: Scope,
    pub loop_id: Option<WakeId>,
    pub label: Option<String>,
    pub at: Timestamp,
    pub arm: Arm,
}

impl Due {
    pub(super) fn from_armed(id: WakeId, armed: &Armed) -> Self {
        Self {
            id,
            prompt: armed.entry.prompt.clone(),
            params: armed.entry.params.clone(),
            scope: armed.entry.scope,
            loop_id: None,
            label: armed.entry.label.clone(),
            at: armed.next,
            arm: armed.arm,
        }
    }
}

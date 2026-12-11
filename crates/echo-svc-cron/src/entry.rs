use super::{CronError, CronExpr, WakeId};
use jiff::{Timestamp, tz::TimeZone};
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
    Cron {
        expr: CronExpr,
        #[serde(with = "jiff::fmt::serde::tz::required")]
        tz: TimeZone,
        max_fires: Option<u32>,
        until: Option<Timestamp>,
    },
    Watch(WatchSpec),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WatchSpec;

impl Kind {
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::At(_) => "timer",
            Self::Every { .. } => "loop",
            Self::Cron { .. } => "schedule",
            Self::Watch(_) => "watch",
        }
    }

    pub(super) fn next_after(&self, now: Timestamp, min_period: Duration) -> Result<Timestamp, CronError> {
        let (next, max_fires, until) = match self {
            Self::At(at) if *at > now => return Ok(*at),
            Self::At(_) => return Err(CronError::InPast),
            Self::Every { period, .. } if *period < min_period => return Err(CronError::PeriodTooShort),
            Self::Every {
                period,
                max_fires,
                until,
            } => (now.checked_add(*period).ok(), max_fires, until),
            Self::Cron {
                expr,
                tz,
                max_fires,
                until,
            } => (
                expr.next_after(now.to_zoned(tz.clone())).map(|at| at.timestamp()),
                max_fires,
                until,
            ),
            Self::Watch(_) => return Err(CronError::Unavailable),
        };
        next.filter(|&next| *max_fires != Some(0) && until.is_none_or(|until| next <= until))
            .ok_or(CronError::InPast)
    }
}

pub struct EntryView {
    pub id: WakeId,
    pub kind: &'static str,
    pub label: Option<String>,
    pub next: Timestamp,
    pub zone: Option<TimeZone>,
    pub armed_by: ArmedBy,
}

impl From<(&String, &Armed)> for EntryView {
    fn from((id, armed): (&String, &Armed)) -> Self {
        Self {
            id: WakeId(id.clone()),
            kind: armed.entry.kind.name(),
            label: armed.entry.label.clone(),
            next: armed.next,
            zone: armed.zone(),
            armed_by: armed.arm.by,
        }
    }
}

pub struct EntryEdit {
    pub prompt: Option<String>,
    pub params: Option<Map<String, Value>>,
    pub label: Option<String>,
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

impl ArmedBy {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Runner => "runner",
        }
    }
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
    fn zone(&self) -> Option<TimeZone> {
        match &self.entry.kind {
            Kind::Cron { tz, .. } => Some(tz.clone()),
            _ => None,
        }
    }

    pub(super) fn advance(&mut self, now: Timestamp) -> bool {
        let max_fires = match &mut self.entry.kind {
            Kind::Every { max_fires, .. } | Kind::Cron { max_fires, .. } => max_fires,
            _ => return false,
        };
        if let Some(left) = max_fires {
            *left = left.saturating_sub(1);
            if *left == 0 {
                return false;
            }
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
    pub fired_at: Timestamp,
    pub kind: &'static str,
    pub zone: Option<TimeZone>,
}

impl Due {
    pub(super) fn from_armed(id: WakeId, armed: &Armed, fired_at: Timestamp) -> Self {
        Self {
            id,
            prompt: armed.entry.prompt.clone(),
            params: armed.entry.params.clone(),
            scope: armed.entry.scope,
            loop_id: None,
            label: armed.entry.label.clone(),
            at: armed.next,
            arm: armed.arm,
            fired_at,
            kind: armed.entry.kind.name(),
            zone: armed.zone(),
        }
    }
}

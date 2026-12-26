//! Main and terminology requests share the desktop limits. Each request,
//! including a retry, claims both the per-channel and shared slots at once.
use std::{
    sync::{Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

use brayer::engine::errors::EngineError;
use serde_json::Value;

use super::{Cancel, reply::Failure};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Body = 0,
    Terms = 1,
}

impl Kind {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Body => "translation",
            Self::Terms => "terminology",
        }
    }
}

struct Slots {
    minimum_spacing: Duration,
    next: Instant,
    maximum: usize,
    active: usize,
}

impl Slots {
    fn new(qps: u64, maximum: u64) -> Self {
        Self {
            minimum_spacing: Duration::from_secs_f64(1.0 / qps.clamp(1, 1000) as f64),
            next: Instant::now(),
            maximum: maximum.clamp(1, 1024) as usize,
            active: 0,
        }
    }

    fn take(&mut self, now: Instant) {
        self.active += 1;
        self.next = now + self.minimum_spacing;
    }
}

struct Inner {
    shared: Slots,
    channels: [Slots; 2],
}

pub(super) struct Budget {
    state: Mutex<Inner>,
    ready: Condvar,
}

pub(super) struct Permit<'a> {
    budget: &'a Budget,
    kind: Kind,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut state = self.budget.state.lock().unwrap();
        state.shared.active -= 1;
        state.channels[self.kind as usize].active -= 1;
        self.budget.ready.notify_all();
    }
}

impl Budget {
    pub(super) fn new(translation: &Value, policy: &Value) -> Self {
        let number = |v: &Value, default| v.as_u64().filter(|&n| n > 0).unwrap_or(default);
        let qps = number(&translation["qps"], 4);
        let limit = number(&policy["api_qps_cap"], qps);
        let workers = number(&policy["api_inflight_limit"], 16);
        let body = number(&translation["pool_max_workers"], workers);
        let terms = number(&translation["term_pool_max_workers"], body);
        let term_qps = number(&translation["term_qps"], qps);
        Self {
            state: Mutex::new(Inner {
                shared: Slots::new(limit, workers),
                channels: [Slots::new(qps, body), Slots::new(term_qps, terms)],
            }),
            ready: Condvar::new(),
        }
    }

    /// Observe the gate under the same lock used by acquire. The clock of
    /// the HTTP server may lag arbitrarily far behind reservation times.
    #[cfg(test)]
    pub(super) fn gate(&self, kind: Option<Kind>) -> (Duration, usize, Instant) {
        let state = self.state.lock().unwrap();
        let gate = match kind {
            Some(channel) => &state.channels[channel as usize],
            None => &state.shared,
        };
        (gate.minimum_spacing, gate.maximum, gate.next)
    }

    /// Remote recommendations and adaptive pacing may tighten the configured
    /// limits. They never raise the user's QPS or the desktop policy ceiling.
    pub(super) fn constrain(&self, qps: u64, workers: u64) {
        let mut state = self.state.lock().unwrap();
        let extra = Slots::new(qps, workers);
        let shared = &mut state.shared;
        if extra.minimum_spacing > shared.minimum_spacing {
            shared.next += extra.minimum_spacing - shared.minimum_spacing;
            shared.minimum_spacing = extra.minimum_spacing;
        }
        shared.maximum = shared.maximum.min(extra.maximum);
    }

    pub(super) fn pause(&self, kind: Kind, duration: Duration) {
        let mut state = self.state.lock().unwrap();
        let channel = &mut state.channels[kind as usize];
        channel.next = channel.next.max(Instant::now() + duration);
    }

    pub(super) fn acquire(
        &self,
        kind: Kind,
        cancel: &Cancel,
        stopped: &OnceLock<Failure>,
    ) -> Result<Permit<'_>, EngineError> {
        let mut state = self.state.lock().unwrap();
        loop {
            cancel.check()?;
            if let Some(reason) = stopped.get() {
                return Err(reason.error());
            }
            let now = Instant::now();
            let channel = &state.channels[kind as usize];
            let next = state.shared.next.max(channel.next);
            let full =
                state.shared.active >= state.shared.maximum || channel.active >= channel.maximum;
            if now >= next && !full {
                state.shared.take(now);
                state.channels[kind as usize].take(now);
                return Ok(Permit { budget: self, kind });
            }
            let poll = Duration::from_millis(40);
            let wait = if full { poll } else { (next - now).min(poll) };
            state = self.ready.wait_timeout(state, wait).unwrap().0;
        }
    }
}

//! Timing logs. Performance is a feature: a click must feel instant.
//!
//! `RUST_LOG=moonmail::perf=debug` (or `just debug`) logs every timed step.
//! A step on the UI thread slower than [`SLOW`] is logged as a warning, with
//! its breakdown, whatever the log level, so regressions show up in normal
//! runs too.
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

/// UI-thread work longer than this is logged as a warning.
pub const SLOW: Duration = Duration::from_millis(16);
/// Interactive SQLite reader queries longer than this emit a warning.
pub const SLOW_READER: Duration = Duration::from_millis(25);

/// Log a UI-thread step that began at `start`.
pub fn ui(step: &'static str, start: Instant) -> Duration {
    let elapsed = start.elapsed();
    let ms = millis(elapsed);
    if elapsed >= SLOW {
        tracing::warn!(target: "moonmail::perf", step, ms, "slow step on the UI thread");
    } else {
        tracing::debug!(target: "moonmail::perf", step, ms);
    }
    elapsed
}

/// Log an interactive reader query that began at `start`. Emits a warning if
/// it exceeds [`SLOW_READER`] (25 ms) so SQLite contention or missing indexes
/// show up immediately in logs.
pub fn reader(step: &'static str, start: Instant) -> Duration {
    let elapsed = start.elapsed();
    let ms = millis(elapsed);
    if elapsed >= SLOW_READER {
        tracing::warn!(target: "moonmail::perf", step, ms, "slow interactive reader query");
    } else {
        tracing::debug!(target: "moonmail::perf", step, ms, "reader");
    }
    elapsed
}

/// Log a background step that began at `start`; it never delays the UI.
pub fn record(step: &'static str, start: Instant) -> Duration {
    let elapsed = start.elapsed();
    tracing::debug!(target: "moonmail::perf", step, ms = millis(elapsed), "background");
    elapsed
}

/// Named laps of one UI-thread operation, logged together when dropped:
/// `select 23.4 ms: detail 0.2, inspect 8.1, reader 4.0, …`.
pub struct Laps {
    name: &'static str,
    detail: String,
    start: Instant,
    last: Instant,
    laps: Vec<(&'static str, Duration)>,
    quiet: bool,
}

impl Laps {
    pub fn new(name: &'static str) -> Self {
        let now = Instant::now();
        Self {
            name,
            detail: String::new(),
            start: now,
            last: now,
            laps: Vec::new(),
            quiet: false,
        }
    }

    /// Log only when slow: for a loop that runs many times a second.
    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// Log at debug level as well, after [`Self::quiet`].
    pub fn loud(&mut self) {
        self.quiet = false;
    }

    /// Context logged with the timings, such as the action name.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    /// Close the lap that ended now.
    pub fn lap(&mut self, label: &'static str) {
        let now = Instant::now();
        self.laps.push((label, now - self.last));
        self.last = now;
    }

    fn summary(&self) -> String {
        let mut text = String::new();
        for (label, duration) in &self.laps {
            if !text.is_empty() {
                text.push_str(", ");
            }
            let _ = write!(text, "{label} {:.1}", millis(*duration));
        }
        text
    }
}

impl Drop for Laps {
    fn drop(&mut self) {
        let total = self.start.elapsed();
        let ms = millis(total);
        let (name, detail) = (self.name, self.detail.as_str());
        if total >= SLOW {
            let laps = self.summary();
            tracing::warn!(target: "moonmail::perf", name, detail, ms, laps, "slow on the UI thread");
        } else if !self.quiet && tracing::enabled!(target: "moonmail::perf", tracing::Level::DEBUG)
        {
            let laps = self.summary();
            tracing::debug!(target: "moonmail::perf", name, detail, ms, laps);
        }
    }
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

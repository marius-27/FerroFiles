use std::time::{Duration, Instant};

/// Turns bursts of change events into few refreshes: one follows shortly
/// after the last event, but no later than [`RefreshTimer::MAX_WAIT`] after
/// the first, so a folder that never stops changing is still updated.
#[derive(Debug, Default)]
pub struct RefreshTimer {
    /// First and last event since the last refresh.
    events: Option<(Instant, Instant)>,
}

impl RefreshTimer {
    pub const QUIET: Duration = Duration::from_millis(300);
    pub const MAX_WAIT: Duration = Duration::from_secs(2);

    pub fn changed(&mut self, now: Instant) {
        let first = self.events.map_or(now, |(first, _)| first);
        self.events = Some((first, now));
    }

    /// How long until a refresh is due: zero when it is time, `None` when
    /// nothing has changed.
    pub fn due_in(&self, now: Instant) -> Option<Duration> {
        let (first, last) = self.events?;
        let due = (last + Self::QUIET).min(first + Self::MAX_WAIT);
        Some(due.saturating_duration_since(now))
    }

    /// Forgets the events: the folder is about to be read, or was left.
    pub fn clear(&mut self) {
        self.events = None;
    }
}

/// Identifies one background request (e.g. a directory load).
pub type RequestId = u64;

/// Hands out increasing request ids so that only the newest request's
/// result is applied. A slow load finishing after a newer navigation
/// must not replace the folder the user moved to.
#[derive(Debug, Default)]
pub struct RequestTracker {
    latest: RequestId,
    pending: bool,
}

impl RequestTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new request; every earlier one becomes stale.
    pub fn begin(&mut self) -> RequestId {
        self.latest += 1;
        self.pending = true;
        self.latest
    }

    /// Marks `id` as finished. Returns `true` only if it is the newest
    /// request, i.e. its result should be applied.
    pub fn finish(&mut self, id: RequestId) -> bool {
        if id == self.latest && self.pending {
            self.pending = false;
            true
        } else {
            false
        }
    }

    /// True while the newest request has not finished.
    pub fn any_pending(&self) -> bool {
        self.pending
    }

    /// True while `id` is the newest request and has not finished.
    pub fn is_pending(&self, id: RequestId) -> bool {
        self.pending && id == self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_request_is_applied() {
        let mut tracker = RequestTracker::new();
        let slow = tracker.begin();
        let fast = tracker.begin();

        assert!(tracker.finish(fast));
        assert!(!tracker.finish(slow), "a stale result must be ignored");
    }

    #[test]
    fn a_request_finishes_once() {
        let mut tracker = RequestTracker::new();
        let id = tracker.begin();
        assert!(tracker.is_pending(id));
        assert!(tracker.finish(id));
        assert!(!tracker.is_pending(id));
        assert!(!tracker.finish(id));
    }

    #[test]
    fn stale_request_is_not_pending() {
        let mut tracker = RequestTracker::new();
        let old = tracker.begin();
        let new = tracker.begin();
        assert!(!tracker.is_pending(old));
        assert!(tracker.is_pending(new));
    }
}

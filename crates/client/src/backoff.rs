/// Limits how often something costly happens. The first time is free, and each repeat has to wait
/// twice as long as the one before.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Backoff {
    first: u64,
    most: u64,
    wait: u64,
    last: Option<u64>,
}

impl Backoff {
    /// The shortest and longest waits, in seconds.
    pub const fn new(first: u64, most: u64) -> Self {
        Self {
            first,
            most,
            wait: 0,
            last: None,
        }
    }

    pub fn ready(&self, now: u64) -> bool {
        // A clock that was put back must not make us wait for it to catch up.
        self.last
            .is_none_or(|last| now < last || now - last >= self.wait)
    }

    pub fn used(&mut self, now: u64) {
        let quiet = |last| now.saturating_sub(last) >= 24 * self.most;
        self.wait = match self.last.is_none_or(quiet) {
            true => self.first,
            false => (2 * self.wait).min(self.most),
        };
        self.last = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_and_then_start_again() {
        let mut b = Backoff::new(10, 60);
        let mut used = Vec::new();
        for now in 0..300 {
            if b.ready(now) {
                b.used(now);
                used.push(now);
            }
        }
        assert_eq!(used, [0, 10, 30, 70, 130, 190, 250]);
        assert!(b.ready(100), "the clock was put back");
        b.used(250 + 23 * 60);
        assert!(!b.ready(250 + 23 * 60 + 59), "not quiet for long enough");
        b = Backoff::new(10, 60);
        b.used(0);
        b.used(250);
        b.used(250 + 24 * 60);
        assert!(b.ready(250 + 24 * 60 + 10), "quiet for long enough");
    }
}

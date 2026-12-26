//! Numbers for `/stats`: how fast our messages are confirmed, and how connections are doing.
//!
//! Kept in memory until the app closes, and never sent to anyone. Holds no text or addresses.

use std::{
    collections::{BTreeMap, VecDeque},
    time::{Duration, Instant},
};

use tetherless_core::MemberId;
use tetherless_net::Quality;

/// How many of our newest messages are counted.
pub const MAX_COUNTED: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub messages: Confirmations,
    /// Everyone we are connected to. `None` if the network cannot say.
    pub connections: BTreeMap<MemberId, Option<Quality>>,
}

/// How long our messages took until another member's app first said it had read them in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Confirmations {
    pub waiting: usize,
    /// Confirmed the first time, over a connection that was already there.
    pub at_once: Option<Times>,
    /// Sent again, or confirmed over a connection made later. These say more about how long
    /// someone was away than about speed.
    pub later: Option<Times>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Times {
    pub count: usize,
    pub middle: Duration,
    /// 95 in 100 took at most this long.
    pub most: Duration,
    pub slowest: Duration,
}

impl Times {
    fn of(mut all: Vec<Duration>) -> Option<Self> {
        all.sort_unstable();
        let count = all.len();
        Some(Self {
            count,
            slowest: *all.last()?,
            middle: all[(count - 1) / 2],
            most: all[(count * 95).div_ceil(100) - 1],
        })
    }
}

struct Sent {
    id: [u8; 16],
    started: Instant,
    again: bool,
    /// How long it took, and whether that belongs in `later`.
    confirmed: Option<(Duration, bool)>,
}

/// Uses the steady clock, so changing the PC's time does not matter.
#[derive(Default)]
pub(crate) struct Timings(VecDeque<Sent>);

impl Timings {
    pub fn sent(&mut self, id: [u8; 16], started: Instant) {
        if self.0.len() == MAX_COUNTED {
            self.0.pop_front();
        }
        self.0.push_back(Sent {
            id,
            started,
            again: false,
            confirmed: None,
        });
    }

    fn find(&mut self, id: [u8; 16]) -> Option<&mut Sent> {
        self.0.iter_mut().rev().find(|m| m.id == id)
    }

    pub fn sent_again(&mut self, id: [u8; 16]) {
        if let Some(message) = self.find(id) {
            message.again = true;
        }
    }

    /// Whoever confirmed it was on the losing side of a split, so it is waiting again.
    pub fn waiting_again(&mut self, id: [u8; 16]) {
        if let Some(message) = self.find(id) {
            message.again = true;
            message.confirmed = None;
        }
    }

    /// `connected` is when the connection that brought the confirmation was made.
    pub fn confirmed(&mut self, id: [u8; 16], at: Instant, connected: Instant) {
        if let Some(message) = self.find(id)
            && message.confirmed.is_none()
        {
            let later = message.again || connected > message.started;
            message.confirmed = Some((at.saturating_duration_since(message.started), later));
        }
    }

    pub fn summary(&self) -> Confirmations {
        let times = |wanted: bool| {
            let all = self.0.iter().filter_map(|m| m.confirmed);
            Times::of(all.filter(|(_, l)| *l == wanted).map(|(t, _)| t).collect())
        };
        Confirmations {
            waiting: self.0.iter().filter(|m| m.confirmed.is_none()).count(),
            at_once: times(false),
            later: times(true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn times_are_the_middle_the_slow_ones_and_the_slowest() {
        assert_eq!(Times::of(vec![]), None);
        let times = |all: Vec<u64>| {
            let t = Times::of(all.into_iter().map(ms).collect()).unwrap();
            (t.count, t.middle, t.most, t.slowest)
        };
        assert_eq!(times(vec![7]), (1, ms(7), ms(7), ms(7)));
        assert_eq!(times(vec![9, 1, 5]), (3, ms(5), ms(9), ms(9)));
        // Backwards, so it has to sort them.
        let hundred = (1..=100).rev().collect();
        assert_eq!(times(hundred), (100, ms(50), ms(95), ms(100)));
    }

    #[test]
    fn late_confirmations_are_counted_separately() {
        let start = Instant::now();
        let at = |n| start + ms(n);
        let mut timings = Timings::default();
        for n in 1..=5 {
            timings.sent([n; 16], at(100));
        }
        timings.confirmed([1; 16], at(140), at(0));
        // A second member confirms it too.
        timings.confirmed([1; 16], at(900), at(0));
        // They had to connect first.
        timings.confirmed([2; 16], at(600), at(500));
        timings.sent_again([3; 16]);
        timings.confirmed([3; 16], at(400), at(0));
        timings.confirmed([4; 16], at(130), at(0));
        timings.waiting_again([4; 16]);
        // Not one of ours from this session.
        timings.confirmed([9; 16], at(130), at(0));

        let seen = timings.summary();
        assert_eq!(seen.waiting, 2);
        assert_eq!(seen.at_once, Times::of(vec![ms(40)]));
        assert_eq!(seen.later, Times::of(vec![ms(300), ms(500)]));
        timings.confirmed([4; 16], at(1100), at(0));
        let seen = timings.summary();
        assert_eq!((seen.waiting, seen.later.unwrap().slowest), (1, ms(1000)));
    }

    #[test]
    fn only_the_newest_messages_are_kept() {
        let now = Instant::now();
        let mut timings = Timings::default();
        for n in 0..MAX_COUNTED + 50 {
            let mut id = [0; 16];
            id[..8].copy_from_slice(&n.to_le_bytes());
            timings.sent(id, now);
        }
        assert_eq!(timings.0.len(), MAX_COUNTED);
        timings.confirmed([0; 16], now, now);
        assert_eq!(timings.summary().waiting, MAX_COUNTED, "forgot the oldest");
    }
}

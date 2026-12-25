use std::time::{Duration, Instant};

const LASTS: Duration = Duration::from_millis(500);

/// Stops input that was meant for whatever was on screen before.
#[derive(Debug, Clone, Copy)]
pub struct Guard {
    until: Instant,
}

impl Guard {
    pub fn new(now: Instant) -> Self {
        Self { until: now + LASTS }
    }

    /// Input that comes too early starts the wait again, or a key that is held down would get
    /// through in the end.
    pub fn lets_through(&mut self, now: Instant) -> bool {
        let is_over = self.is_over(now);
        if !is_over {
            *self = Self::new(now);
        }
        is_over
    }

    pub fn is_over(&self, now: Instant) -> bool {
        now >= self.until
    }

    pub fn left(&self, now: Instant) -> Duration {
        self.until.saturating_duration_since(now)
    }
}

/// For a question that can appear while the person types. Nothing works until there was no key or
/// click for a while. After that everything does at once, but an answer needs such a pause before
/// it every time, so nobody gives one by typing on.
#[derive(Debug)]
pub struct Presses {
    guard: Guard,
    last: Press,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// For whatever was there before.
    Early,
    /// Too soon after another one to be an answer.
    Quick,
    /// It was meant as an answer all the same.
    Refused,
    Meant,
}

impl Presses {
    pub fn new(now: Instant) -> Self {
        Self {
            guard: Guard::new(now),
            last: Press::Early,
        }
    }

    /// Has to hear of a key or click before whatever it is for does.
    pub fn press(&mut self, now: Instant) -> Press {
        self.last = match (self.guard.is_over(now), self.last) {
            (true, _) => Press::Meant,
            (false, Press::Early) => Press::Early,
            (false, Press::Quick | Press::Refused | Press::Meant) => Press::Quick,
        };
        self.guard = Guard::new(now);
        self.last
    }

    /// Whether the last one, which leads to what happens now, can be an answer.
    pub fn answers(&mut self) -> bool {
        match self.last {
            Press::Meant => true,
            Press::Quick => {
                self.last = Press::Refused;
                false
            }
            Press::Early | Press::Refused => false,
        }
    }

    /// Whether to say that input is ignored. Not after a press that did something, or everything
    /// would flicker with each of them.
    pub fn looks_open(&self, now: Instant) -> bool {
        match self.last {
            Press::Quick | Press::Meant => true,
            Press::Early | Press::Refused => self.guard.is_over(now),
        }
    }

    pub fn left(&self, now: Instant) -> Duration {
        self.guard.left(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_that_is_held_down_never_gets_through() {
        let start = Instant::now();
        let mut guard = Guard::new(start);
        for repeat in 1..50 {
            assert!(!guard.lets_through(start + Duration::from_millis(100) * repeat));
        }
        let released = start + Duration::from_millis(100) * 49;
        assert!(!guard.is_over(released + Duration::from_millis(499)));
        assert!(guard.lets_through(released + LASTS));
    }

    /// After presses at these times, in milliseconds.
    fn after(times: impl IntoIterator<Item = u64>) -> (Presses, impl Fn(u64) -> Instant) {
        let start = Instant::now();
        let at = move |millis| start + Duration::from_millis(millis);
        let mut presses = Presses::new(start);
        for time in times {
            presses.press(at(time));
        }
        (presses, at)
    }

    #[test]
    fn a_press_counts_after_a_pause_and_an_answer_needs_its_own() {
        for (before, now, expected) in [
            (&[][..], 499, Press::Early),
            (&[], 500, Press::Meant),
            (&[100, 200], 699, Press::Early),
            (&[100, 200], 700, Press::Meant),
            (&[500], 501, Press::Quick),
            (&[500, 600, 700], 1199, Press::Quick),
            (&[500, 600, 700], 1200, Press::Meant),
        ] {
            let (mut presses, at) = after(before.iter().copied());
            assert_eq!(presses.press(at(now)), expected, "{before:?} {now}");
        }
    }

    #[test]
    fn whoever_types_on_never_gets_through() {
        let last = 80 * 49;
        let (mut presses, at) = after((1..50).map(|key| 80 * key));
        assert!(!presses.answers());
        assert!(!presses.looks_open(at(last + 499)));
        assert!(presses.looks_open(at(last + 500)));
    }

    #[test]
    fn an_answer_that_comes_too_soon_is_seen_to_be_ignored() {
        let (mut presses, at) = after([500, 600]);
        assert!(presses.looks_open(at(601)));
        assert!(!presses.answers());
        assert!(!presses.looks_open(at(601)));
        assert!(presses.looks_open(at(1100)));
        presses.press(at(1100));
        assert!(presses.answers());
    }
}

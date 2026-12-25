use std::sync::Mutex;

use datawicket_runtime::Clock;
use time::{Duration, OffsetDateTime};

/// The time of the Mac until a test moves it on.
#[derive(Default)]
pub struct LateClock(Mutex<Duration>);

impl LateClock {
    pub fn move_on(&self, by: Duration) {
        *self.0.lock().unwrap() += by;
    }
}

impl Clock for LateClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc() + *self.0.lock().unwrap()
    }
}

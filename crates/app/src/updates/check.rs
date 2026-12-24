use datawicket_store::{Setting, SettingKey, Settings, StoreError};
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::{Duration, OffsetDateTime};

use super::{AskGitHub, THIS_VERSION};

const KEY: SettingKey = SettingKey("updates");
const PAUSE: Duration = Duration::DAY;

#[derive(Debug, Error)]
pub enum CheckError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("this copy has no usable version: {0}")]
    OwnVersion(#[from] semver::Error),
}

/// The last question, and the newest version known from it or an earlier one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LastCheck {
    #[serde(with = "time::serde::rfc3339")]
    asked_at: OffsetDateTime,
    newest: Option<Version>,
}

impl LastCheck {
    /// A clock that was set back must not stop the checks until it has caught up.
    fn is_recent(&self, now: OffsetDateTime) -> bool {
        (Duration::ZERO..PAUSE).contains(&(now - self.asked_at))
    }
}

#[derive(Clone)]
pub struct UpdateCheck {
    pub settings: Settings,
    pub ask_github: AskGitHub,
}

impl UpdateCheck {
    /// A version newer than this one. Asks GitHub if the last time was a day ago.
    pub async fn newer_version(&self, now: OffsetDateTime) -> Result<Option<Version>, CheckError> {
        let this = Version::parse(THIS_VERSION)?;
        let last = self.settings.load::<LastCheck>(KEY).await?;
        let newest = match last {
            Some(last) if last.is_recent(now) => last.newest,
            Some(LastCheck { newest, .. }) => self.ask(newest, now).await?,
            None => self.ask(None, now).await?,
        };
        Ok(newest.filter(|newest| *newest > this))
    }

    /// Saves the time first, so that a Mac without a connection asks once a day too.
    async fn ask(
        &self,
        known: Option<Version>,
        now: OffsetDateTime,
    ) -> Result<Option<Version>, StoreError> {
        self.save(known.clone(), now).await?;
        // Being offline is normal and nothing to bother anybody with.
        let Ok(newest) = (self.ask_github)().await else {
            return Ok(known);
        };
        self.save(Some(newest.clone()), now).await?;
        Ok(Some(newest))
    }

    async fn save(&self, newest: Option<Version>, now: OffsetDateTime) -> Result<(), StoreError> {
        let value = LastCheck {
            asked_at: now,
            newest,
        };
        self.settings.save(Setting { key: KEY, value }).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use time::macros::datetime;

    use super::*;
    use crate::{test_world::World, updates::github::GitHubError};

    const NOON: OffsetDateTime = datetime!(2026-12-25 12:00 UTC);

    /// GitHub, which counts how often it is asked.
    fn check(world: &World, newest: Option<Version>) -> (UpdateCheck, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        let check = UpdateCheck {
            settings: Settings::new(world.store.clone()),
            ask_github: Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
                let newest = newest.clone().ok_or(GitHubError::NoVersion);
                Box::pin(async { newest })
            }),
        };
        (check, asked)
    }

    fn newer() -> Version {
        Version::new(1_000, 0, 0)
    }

    #[test]
    fn asks_once_a_day_and_remembers_the_answer() {
        let world = World::new(&[]);
        let (check, asked) = check(&world, Some(newer()));
        for (later, times) in [
            (Duration::ZERO, 1),
            (Duration::HOUR, 1),
            (Duration::DAY - Duration::SECOND, 1),
            (Duration::DAY, 2),
            (Duration::DAY - Duration::HOUR, 3),
        ] {
            let found = world.block_on(check.newer_version(NOON + later)).unwrap();
            assert_eq!(found, Some(newer()), "{later}");
            assert_eq!(asked.load(Ordering::Relaxed), times, "{later}");
        }
    }

    #[test]
    fn a_failure_is_no_error_and_counts_as_a_question() {
        let world = World::new(&[]);
        let (answers, _) = check(&world, Some(newer()));
        world.block_on(answers.newer_version(NOON)).unwrap();
        let (fails, asked) = check(&world, None);
        for later in [Duration::DAY, Duration::DAY + Duration::HOUR] {
            let found = world.block_on(fails.newer_version(NOON + later)).unwrap();
            assert_eq!(found, Some(newer()), "{later}");
        }
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn says_nothing_about_this_version_or_an_older_one() {
        let this = Version::parse(THIS_VERSION).unwrap();
        for newest in [this, Version::new(0, 0, 1)] {
            let world = World::new(&[]);
            let (check, _) = check(&world, Some(newest));
            assert_eq!(world.block_on(check.newer_version(NOON)).unwrap(), None);
        }
    }
}

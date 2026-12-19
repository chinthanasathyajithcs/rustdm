//! Checking links without overloading the sites they are on: a few checks at
//! once for each site, and one at a time, after the wait it asks for, once a
//! site says it is busy. A site that stays busy is left alone.

use super::{Answer, CHECKS_AT_ONCE, CHECK_TIMEOUT};
use crate::error::Error;
use crate::probe::probe_unless_busy;
use crate::retry::backoff_delay;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use url::Url;

/// Links checked at the same time on one site.
pub const CHECKS_PER_SITE: usize = 4;
/// Busy answers in a row after which a site is left alone.
const MAX_BUSY: u32 = 3;
/// A site that wants a longer wait is left alone.
const LONGEST_WAIT: Duration = Duration::from_secs(10);

/// Every site the links of one page are on.
pub(super) struct Sites {
    client: reqwest::Client,
    all: Semaphore,
    each: Mutex<HashMap<String, Arc<Site>>>,
}

/// One site, and how it copes.
struct Site {
    turns: Semaphore,
    mood: Mutex<Mood>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Mood {
    /// Busy answers since the last good one.
    busy_in_a_row: u32,
    /// Turns still to take away, so that one is left.
    turns_to_drop: usize,
    was_busy: bool,
    not_before: Option<Instant>,
    closed: bool,
}

impl Sites {
    pub fn new(client: &reqwest::Client) -> Self {
        Self {
            client: client.clone(),
            all: Semaphore::new(CHECKS_AT_ONCE),
            each: Mutex::default(),
        }
    }

    /// Check one link when its site has a turn free.
    pub async fn check(&self, url: &Url) -> Answer {
        let site = self.site_of(url);
        loop {
            let Ok(turn) = site.turns.acquire().await else {
                return Answer::Busy;
            };
            if let Some(until) = site.mood().not_before {
                tokio::time::sleep_until(until).await;
            }
            if site.mood().closed {
                return Answer::Busy;
            }
            let answer = {
                let _one_of_all = self.all.acquire().await;
                let check = probe_unless_busy(&self.client, url);
                tokio::time::timeout(CHECK_TIMEOUT, check).await
            };
            let busy_wait = match &answer {
                Ok(Err(Error::Busy { wait, .. })) => Some(*wait),
                _ => None,
            };
            match busy_wait {
                Some(wait) => site.said_busy(wait),
                None => site.answered(),
            }
            if site.drops_a_turn() {
                turn.forget();
            }
            if busy_wait.is_none() {
                return match answer {
                    Ok(Ok(found)) => Answer::Got(Box::new(found)),
                    Ok(Err(Error::BrowserCheck)) => Answer::BrowserCheck,
                    Ok(Err(Error::HomeRedirect { .. })) => Answer::AtHome,
                    _ => Answer::Unreachable,
                };
            }
        }
    }

    fn site_of(&self, url: &Url) -> Arc<Site> {
        let host = url.host_str().unwrap_or_default().to_string();
        let mut each = self.each.lock().unwrap();
        Arc::clone(each.entry(host).or_insert_with(|| {
            Arc::new(Site {
                turns: Semaphore::new(CHECKS_PER_SITE),
                mood: Mutex::default(),
            })
        }))
    }
}

impl Site {
    fn mood(&self) -> Mood {
        *self.mood.lock().unwrap()
    }

    fn answered(&self) {
        self.mood.lock().unwrap().busy_in_a_row = 0;
    }

    /// The site is busy: one check at a time from now on, after `asked_wait`
    /// or a growing pause.
    fn said_busy(&self, asked_wait: Option<Duration>) {
        let now = Instant::now();
        let mut mood = self.mood.lock().unwrap();
        // Answers to checks sent before the pause began are one "busy".
        let already_waiting = mood.not_before.is_some_and(|until| until > now);
        if !already_waiting {
            mood.busy_in_a_row += 1;
        }
        let wait = asked_wait.unwrap_or_else(|| backoff_delay(mood.busy_in_a_row, 0.5));
        mood.closed |= wait > LONGEST_WAIT || mood.busy_in_a_row >= MAX_BUSY;
        if mood.closed {
            mood.not_before = None;
            return;
        }
        mood.not_before = mood.not_before.max(Some(now + wait));
        if !mood.was_busy {
            mood.was_busy = true;
            let free = self.turns.forget_permits(CHECKS_PER_SITE - 1);
            mood.turns_to_drop = CHECKS_PER_SITE - 1 - free;
        }
    }

    /// Whether the turn just used is one to take away.
    fn drops_a_turn(&self) -> bool {
        let mut mood = self.mood.lock().unwrap();
        let drops = mood.turns_to_drop > 0;
        mood.turns_to_drop = mood.turns_to_drop.saturating_sub(1);
        drops
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> Site {
        Site {
            turns: Semaphore::new(CHECKS_PER_SITE),
            mood: Mutex::default(),
        }
    }

    #[tokio::test]
    async fn a_busy_site_keeps_one_turn() {
        let site = site();
        let in_use: Vec<_> = (0..CHECKS_PER_SITE)
            .map(|_| site.turns.try_acquire().unwrap())
            .collect();
        for turn in in_use {
            site.said_busy(None);
            if site.drops_a_turn() {
                turn.forget();
            }
        }
        assert_eq!(site.turns.available_permits(), 1);
        assert_eq!(site.mood().busy_in_a_row, 1, "one pause, one busy");
        assert!(!site.mood().closed);
    }

    #[tokio::test]
    async fn free_turns_are_taken_away_at_once() {
        let site = site();
        let turn = site.turns.try_acquire().unwrap();
        site.said_busy(None);
        assert!(!site.drops_a_turn());
        drop(turn);
        assert_eq!(site.turns.available_permits(), 1);
    }

    #[tokio::test]
    async fn a_site_wanting_a_long_wait_is_left_alone() {
        let site = site();
        site.said_busy(Some(Duration::from_secs(2)));
        assert!(!site.mood().closed);
        site.said_busy(Some(LONGEST_WAIT + Duration::from_secs(1)));
        assert!(site.mood().closed);
    }
}

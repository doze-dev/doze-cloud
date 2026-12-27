//! The time by which stored data expires. A clock can be wrong: set years ahead by hand, by a dead battery or by a virtual machine, it
//! would end the life of everything that has one at once, and setting it right brings nothing back. So whatever removes data by its age
//! asks [`by`], not the clock.
//!
//! A step of more than [`STEP_MS`] ahead of where the time should be (when it was last seen, plus what has gone by since) is not believed
//! until the clock has held it for [`HOLD_MS`]. Until then data expires by the time there would be without the step. A machine that was
//! off for days looks the same, so what ended meanwhile goes an hour late. Times shown and written are the clock's own.
//!
//! Without [`watch`] (every test, `doze-cloud aws data`) the clock is believed.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The most the clock may step ahead and be believed at once.
pub const STEP_MS: i64 = 86_400_000;
/// How long a clock that stepped further must hold.
pub const HOLD_MS: i64 = 3_600_000;
/// How far the time goes on before the watcher is told again.
const TELL_EVERY_MS: i64 = 6 * 3_600_000;
/// When a deadline that is held back is looked at again.
const LOOK_AGAIN_MS: i64 = 60_000;

/// What a watcher is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// The clock is believed: the time to start from next time.
    Believed { now_ms: i64 },
    /// The clock stepped ahead, and nothing expires by it yet.
    Held { now_ms: i64, instead_ms: i64 },
}

type Tell = Box<dyn Fn(Seen) + Send>;

struct Watch {
    guard: Guard,
    /// Milliseconds that only go forward, whatever is done to the clock.
    ticks: fn() -> i64,
    tell: Tell,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
/// The time nothing expires past while the clock is not believed.
static LIMIT: AtomicI64 = AtomicI64::new(i64::MAX);

/// Watches the clock from here on. `last_ms` is the time it had when the data was last in use.
pub fn watch(last_ms: Option<i64>, now_ms: i64, ticks: fn() -> i64, tell: Tell) {
    let guard = Guard::new(last_ms.unwrap_or(now_ms), ticks());
    *WATCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(Watch { guard, ticks, tell });
    by(now_ms);
}

/// The time data expires by, when the clock says `now_ms`.
pub fn by(now_ms: i64) -> i64 {
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(w) = watch.as_mut() else {
        return now_ms;
    };
    let (limit, told) = w.guard.look(now_ms, (w.ticks)());
    LIMIT.store(limit.unwrap_or(i64::MAX), Ordering::Release);
    if let Some(seen) = told {
        (w.tell)(seen);
    }
    limit.unwrap_or(now_ms)
}

/// [`by`] as it last answered, for a check made once per record.
#[must_use]
pub fn limited(now_ms: i64) -> i64 {
    now_ms.min(LIMIT.load(Ordering::Acquire))
}

/// When to look at a deadline for expiry at `at_ms`: then, or a little later when it is over by the clock and held back.
#[must_use]
pub fn look_at(at_ms: i64, now_ms: i64) -> i64 {
    if at_ms <= now_ms && at_ms > limited(now_ms) {
        now_ms + LOOK_AGAIN_MS
    } else {
        at_ms
    }
}

/// Judges a clock against ticks that only go forward.
#[derive(Clone, Copy, Debug)]
struct Guard {
    /// The last time believed, and the ticks then.
    believed: (i64, i64),
    told_ms: Option<i64>,
    /// The time and the ticks when the clock stepped ahead.
    stepped: Option<(i64, i64)>,
}

impl Guard {
    const fn new(last_ms: i64, ticks: i64) -> Self {
        Self {
            believed: (last_ms, ticks),
            told_ms: None,
            stepped: None,
        }
    }

    /// The limit while the clock is not believed, and what to tell.
    fn look(&mut self, now: i64, ticks: i64) -> (Option<i64>, Option<Seen>) {
        let instead = self.believed.0.saturating_add(ticks - self.believed.1);
        if now.saturating_sub(instead) > STEP_MS {
            let (from, at) = *self.stepped.get_or_insert((now, ticks));
            // A clock that steps again while it is in doubt starts anew.
            let again = (now.saturating_sub(from) - (ticks - at)).abs() > STEP_MS;
            if again {
                self.stepped = Some((now, ticks));
            }
            if again || ticks - at < HOLD_MS {
                let first = again || (now, ticks) == (from, at);
                let held = Seen::Held {
                    now_ms: now,
                    instead_ms: instead,
                };
                return (Some(instead), first.then_some(held));
            }
        }
        let was = self.stepped.take().is_some();
        self.believed = (now, ticks);
        let tell = was
            || self
                .told_ms
                .is_none_or(|t| now.saturating_sub(t).abs() >= TELL_EVERY_MS);
        if tell {
            self.told_ms = Some(now);
        }
        (None, tell.then_some(Seen::Believed { now_ms: now }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_800_000_000_000;
    const HOUR: i64 = 3_600_000;
    const DAY: i64 = 24 * HOUR;

    #[test]
    fn a_step_ahead_is_believed_once_it_has_held_an_hour() {
        let mut g = Guard::new(T, 0);
        assert_eq!(g.look(T + 5, 5).0, None);
        let (limit, told) = g.look(T + 400 * DAY, 10);
        assert_eq!(limit, Some(T + 10));
        assert!(matches!(told, Some(Seen::Held { .. })));
        assert_eq!(
            g.look(T + 400 * DAY + HOUR - 11, HOUR - 1),
            (Some(T + HOUR - 1), None),
            "the time without the step goes on"
        );
        let now = T + 400 * DAY + HOUR;
        assert_eq!(
            g.look(now, HOUR + 10),
            (None, Some(Seen::Believed { now_ms: now }))
        );
    }

    #[test]
    fn a_clock_set_right_again_is_believed_at_once() {
        let mut g = Guard::new(T, 0);
        assert!(g.look(T + 9 * DAY, 10).0.is_some());
        assert_eq!(g.look(T + 20, 20).0, None);
        assert!(g.look(T + 9 * DAY, 2 * HOUR).0.is_some(), "a new step");
    }

    #[test]
    fn a_second_step_starts_the_hour_again() {
        let mut g = Guard::new(T, 0);
        assert!(g.look(T + 9 * DAY, 0).0.is_some());
        assert!(g.look(T + 900 * DAY, HOUR - 1).0.is_some());
        assert!(g.look(T + 900 * DAY + HOUR, 2 * HOUR - 2).0.is_some());
        assert_eq!(g.look(T + 900 * DAY + HOUR + 1, 2 * HOUR).0, None);
    }

    #[test]
    fn a_step_back_or_under_a_day_is_believed() {
        let mut g = Guard::new(T, 0);
        assert_eq!(g.look(T - 900 * DAY, 1).0, None);
        assert_eq!(g.look(T - 900 * DAY + DAY, 2).0, None);
    }

    #[test]
    fn a_machine_that_was_long_asleep_is_no_step() {
        let mut g = Guard::new(T, 0);
        assert_eq!(g.look(T + 30 * DAY, 30 * DAY).0, None);
    }

    #[test]
    fn the_time_is_told_every_six_hours() {
        let mut g = Guard::new(T, 0);
        assert!(g.look(T, 0).1.is_some());
        assert!(g.look(T + HOUR, HOUR).1.is_none());
        assert!(g.look(T + 6 * HOUR, 6 * HOUR).1.is_some());
    }
}

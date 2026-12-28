//! The time by which stored data expires. A clock can be wrong: set years ahead by hand, by a dead battery or by a virtual machine, it
//! would end the life of everything that has one at once, and setting it right brings nothing back. So whatever removes data by its age
//! asks [`by`], not the clock.
//!
//! A step of more than [`STEP_MS`] ahead of where the time should be (when it was last seen, plus what has gone by since) is not believed
//! until the clock has held it for [`HOLD_MS`]. Until then data expires by the time there would be without the step. A machine that was
//! off for days looks the same, so what ended meanwhile goes an hour late. Times shown and written are the clock's own.
//!
//! The hour adds up over starts, or a person who never works an hour at a stretch would have nothing expire any more. What went by between
//! two starts cannot be told from a further step, so up to [`SAME_STEP_MS`] of it is taken for time off, and more, or a clock that went
//! back, begins the hour again.
//!
//! Without [`watch`] (every test, `doze-cloud aws data`) the clock is believed.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The most the clock may step ahead and be believed at once.
pub const STEP_MS: i64 = 86_400_000;
/// How long a clock that stepped further must hold.
pub const HOLD_MS: i64 = 3_600_000;
/// How far a clock in doubt may have gone on between two starts and be the same step still.
pub const SAME_STEP_MS: i64 = 8 * 86_400_000;
/// How much more of the hour is held before the watcher is told again: what a kill can lose of it.
const TELL_HELD_MS: i64 = 5 * 60_000;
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
    /// It still says so: how long it has held by now, to go on from next time.
    Holding { now_ms: i64, held_ms: i64 },
}

/// What the last run told, to start from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The time last believed.
    pub believed_ms: i64,
    /// A clock in doubt then ([`Seen::Holding`]): the time it had, and how long it had held.
    pub doubted: Option<(i64, i64)>,
}

type Tell = Arc<dyn Fn(Seen) + Send + Sync>;

struct Watch {
    guard: Guard,
    /// Milliseconds that only go forward, whatever is done to the clock.
    ticks: fn() -> i64,
    tell: Tell,
}

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);
/// The time nothing expires past while the clock is not believed.
static LIMIT: AtomicI64 = AtomicI64::new(i64::MAX);

/// Watches the clock from here on. `last` is what was told when the data was last in use.
pub fn watch(last: Option<Kept>, now_ms: i64, ticks: fn() -> i64, tell: Tell) {
    let first = Kept {
        believed_ms: now_ms,
        doubted: None,
    };
    let guard = Guard::new(last.unwrap_or(first), ticks());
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
    let told = told.map(|seen| (Arc::clone(&w.tell), seen));
    drop(watch);
    // WHY: told with the lock released: the watcher writes to disk, and every call that asks for the time would wait.
    if let Some((tell, seen)) = told {
        tell(seen);
    }
    limit.unwrap_or(now_ms)
}

/// What to start from next time, at a stop; `None` when nobody watches the clock.
pub fn stopping(now_ms: i64) -> Option<Seen> {
    let mut watch = WATCH.lock().unwrap_or_else(PoisonError::into_inner);
    let w = watch.as_mut()?;
    let ticks = (w.ticks)();
    let (limit, _) = w.guard.look(now_ms, ticks);
    Some(match limit {
        None => Seen::Believed { now_ms },
        Some(_) => w.guard.holding(now_ms, ticks),
    })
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
    /// What an earlier run saw of a clock in doubt: the time it had, and how long it had held.
    earlier: Option<(i64, i64)>,
    stepped: Option<Step>,
}

/// A step ahead that is not believed yet.
#[derive(Clone, Copy, Debug)]
struct Step {
    /// The time and the ticks when it was first seen here.
    at: (i64, i64),
    /// How long it had held before that.
    before_ms: i64,
    told_ticks: i64,
}

impl Step {
    const fn new(now: i64, ticks: i64, before_ms: i64) -> Self {
        Self {
            at: (now, ticks),
            before_ms,
            told_ticks: ticks,
        }
    }

    const fn held(&self, ticks: i64) -> i64 {
        self.before_ms.saturating_add(ticks - self.at.1)
    }
}

impl Guard {
    const fn new(last: Kept, ticks: i64) -> Self {
        Self {
            believed: (last.believed_ms, ticks),
            told_ms: None,
            earlier: last.doubted,
            stepped: None,
        }
    }

    /// How long the step a new process finds had held before.
    fn held_before(&mut self, now: i64) -> i64 {
        self.earlier
            .take()
            .filter(|(seen, _)| (-STEP_MS..=SAME_STEP_MS).contains(&now.saturating_sub(*seen)))
            .map_or(0, |(_, held)| held.max(0))
    }

    fn holding(&self, now_ms: i64, ticks: i64) -> Seen {
        let held_ms = self.stepped.map_or(0, |s| s.held(ticks));
        Seen::Holding { now_ms, held_ms }
    }

    /// The limit while the clock is not believed, and what to tell.
    fn look(&mut self, now: i64, ticks: i64) -> (Option<i64>, Option<Seen>) {
        let instead = self.believed.0.saturating_add(ticks - self.believed.1);
        if now.saturating_sub(instead) > STEP_MS {
            let mut first = self.stepped.is_none();
            let before = if first { self.held_before(now) } else { 0 };
            let mut step = self.stepped.unwrap_or(Step::new(now, ticks, before));
            // A clock that steps again while it is in doubt starts anew.
            if (now.saturating_sub(step.at.0) - (ticks - step.at.1)).abs() > STEP_MS {
                step = Step::new(now, ticks, 0);
                first = true;
            }
            if step.held(ticks) < HOLD_MS {
                let more = ticks - step.told_ticks >= TELL_HELD_MS;
                if more {
                    step.told_ticks = ticks;
                }
                self.stepped = Some(step);
                let told = first.then_some(Seen::Held {
                    now_ms: now,
                    instead_ms: instead,
                });
                return (
                    Some(instead),
                    told.or_else(|| more.then(|| self.holding(now, ticks))),
                );
            }
            self.stepped = Some(step);
        }
        self.earlier = None;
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
    fn the_watcher_is_told_with_the_lock_free() {
        static FREE: AtomicI64 = AtomicI64::new(-1);
        let tell = Arc::new(|_| {
            // It writes a file: every SQS and DynamoDB call would wait for the disk.
            FREE.store(WATCH.try_lock().is_ok().into(), Ordering::SeqCst);
        });
        watch(None, T, || 0, tell);
        assert_eq!(FREE.load(Ordering::SeqCst), 1);
        *WATCH.lock().unwrap() = None;
    }

    const fn from(believed_ms: i64) -> Kept {
        Kept {
            believed_ms,
            doubted: None,
        }
    }

    #[test]
    fn a_step_ahead_is_believed_once_it_has_held_an_hour() {
        let mut g = Guard::new(from(T), 0);
        assert_eq!(g.look(T + 5, 5).0, None);
        let (limit, told) = g.look(T + 400 * DAY, 10);
        assert_eq!(limit, Some(T + 10));
        assert!(matches!(told, Some(Seen::Held { .. })));
        assert_eq!(
            g.look(T + 400 * DAY + HOUR - 11, HOUR - 1).0,
            Some(T + HOUR - 1),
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
        let mut g = Guard::new(from(T), 0);
        assert!(g.look(T + 9 * DAY, 10).0.is_some());
        assert_eq!(g.look(T + 20, 20).0, None);
        assert!(g.look(T + 9 * DAY, 2 * HOUR).0.is_some(), "a new step");
    }

    #[test]
    fn a_second_step_starts_the_hour_again() {
        let mut g = Guard::new(from(T), 0);
        assert!(g.look(T + 9 * DAY, 0).0.is_some());
        assert!(g.look(T + 900 * DAY, HOUR - 1).0.is_some());
        assert!(g.look(T + 900 * DAY + HOUR, 2 * HOUR - 2).0.is_some());
        assert_eq!(g.look(T + 900 * DAY + HOUR + 1, 2 * HOUR).0, None);
    }

    #[test]
    fn a_step_back_or_under_a_day_is_believed() {
        let mut g = Guard::new(from(T), 0);
        assert_eq!(g.look(T - 900 * DAY, 1).0, None);
        assert_eq!(g.look(T - 900 * DAY + DAY, 2).0, None);
    }

    #[test]
    fn a_machine_that_was_long_asleep_is_no_step() {
        let mut g = Guard::new(from(T), 0);
        assert_eq!(g.look(T + 30 * DAY, 30 * DAY).0, None);
    }

    /// Fifty minutes of use from `start` on; what the next run starts from. `killed`: it ends without a last word.
    fn session(last: Kept, start: i64, killed: bool) -> Kept {
        let mut kept = last;
        let mut keep = |seen: Seen| match seen {
            Seen::Believed { now_ms } => kept = from(now_ms),
            Seen::Holding { now_ms, held_ms } => kept.doubted = Some((now_ms, held_ms)),
            Seen::Held { .. } => {}
        };
        let mut g = Guard::new(last, 0);
        for min in 0..50 {
            if let (_, Some(seen)) = g.look(start + min * 60_000, min * 60_000) {
                keep(seen);
            }
        }
        if !killed {
            let (now, ticks) = (start + 50 * 60_000, 50 * 60_000);
            keep(match g.look(now, ticks).0 {
                None => Seen::Believed { now_ms: now },
                Some(_) => g.holding(now, ticks),
            });
        }
        kept
    }

    #[test]
    fn sessions_shorter_than_the_hour_add_up() {
        // Used 50 minutes a day, after a weekend off.
        for killed in [false, true] {
            let first = session(from(T), T + 3 * DAY, killed);
            assert_eq!(first.believed_ms, T);
            let second = session(first, T + 4 * DAY, killed);
            assert!(
                second.believed_ms > T + 4 * DAY,
                "believed on the second day"
            );
            assert_eq!(second.doubted, None);
        }
        // Once a week.
        let first = session(from(T), T + 7 * DAY, false);
        assert!(session(first, T + 14 * DAY, false).believed_ms > T + 14 * DAY);
    }

    #[test]
    fn another_step_between_two_starts_begins_the_hour_again() {
        let first = session(from(T), T + 3 * DAY, false);
        assert_eq!(
            session(first, T + 400 * DAY, false).believed_ms,
            T,
            "further"
        );
        let ahead = session(from(T), T + 400 * DAY, false);
        assert_eq!(session(ahead, T + 9 * DAY, false).believed_ms, T, "back");
        assert!(
            session(ahead, T + HOUR, false).believed_ms > T,
            "right again: believed at once"
        );
    }

    #[test]
    fn the_time_is_told_every_six_hours() {
        let mut g = Guard::new(from(T), 0);
        assert!(g.look(T, 0).1.is_some());
        assert!(g.look(T + HOUR, HOUR).1.is_none());
        assert!(g.look(T + 6 * HOUR, 6 * HOUR).1.is_some());
    }
}

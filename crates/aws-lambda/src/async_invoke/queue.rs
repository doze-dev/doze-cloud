//! The line asynchronous invocations wait in for their function (`async_invoke.rs` says how it is used).
//!
//! A function that cannot take an event (no place for it, or it cannot be run here now) waits as a whole, not each of its events:
//!
//! | The function | Runners it may have | Left by |
//! |---|---|---|
//! | runs | as many as it may have places, at most [`RUNNING_PER_FUNCTION`] | its last runner's event is put back: it waits |
//! | waits | none; what comes joins the line | its wait is over, or the version that could not be run ran for somebody else: one try |
//! | has one try | one | the event got a place: it runs; it is put back: it waits, twice as long |

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most events of one function that wait, and the most bytes of their payloads.
pub(crate) const QUEUED_EVENTS: usize = 10_000;
pub(crate) const QUEUED_BYTES: usize = 64 * 1024 * 1024;
/// How many of one function's events run at once.
pub(crate) const RUNNING_PER_FUNCTION: usize = 8;
/// The longest a function waits before it is tried again (s).
const MAX_WAIT_SECS: u64 = 300;

/// Events waiting, per function.
#[derive(Debug)]
pub(crate) struct Queue<T> {
    state: Mutex<Lines<T>>,
}

#[derive(Debug)]
struct Lines<T> {
    by_function: HashMap<String, Line<T>>,
    /// The waits begun so far: a wait that was cut short is told from the one that came after it.
    waits: u64,
}

#[derive(Debug)]
struct Line<T> {
    waiting: VecDeque<(T, usize)>,
    bytes: usize,
    running: usize,
    /// How many runners it may have.
    places: usize,
    /// The tries in a row that got no place; with any, one runner tries.
    refused: u32,
    /// Its wait, while it waits.
    wait: Option<u64>,
    /// The version that could not be run, when that was why.
    broken: Option<String>,
}

impl<T> Line<T> {
    const fn new() -> Self {
        Self {
            waiting: VecDeque::new(),
            bytes: 0,
            running: 0,
            places: RUNNING_PER_FUNCTION,
            refused: 0,
            wait: None,
            broken: None,
        }
    }

    fn may_run(&self) -> bool {
        let most = if self.refused > 0 { 1 } else { self.places };
        self.wait.is_none() && self.running < most
    }

    fn join(&mut self, item: T, bytes: usize) {
        self.waiting.push_back((item, bytes));
        self.bytes += bytes;
    }

    /// The next item, with a runner's place for it.
    fn take(&mut self) -> Option<T> {
        if !self.may_run() {
            return None;
        }
        let (item, bytes) = self.waiting.pop_front()?;
        self.bytes -= bytes;
        self.running += 1;
        Some(item)
    }

    fn full(&self, bytes: usize) -> bool {
        self.waiting.len() >= QUEUED_EVENTS || self.bytes + bytes > QUEUED_BYTES
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(Lines {
                by_function: HashMap::new(),
                waits: 0,
            }),
        }
    }
}

/// What became of an event offered to the queue.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admit<T> {
    /// Run it now: a runner's place was taken for it.
    Run(T),
    Queued,
    /// The queue is full.
    Dropped(T),
}

/// A wait of a function that has begun: [`Queue::wake`] after so many seconds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Wait {
    pub(crate) secs: u64,
    pub(crate) id: u64,
}

impl<T> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, Lines<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers `item` (of `bytes` payload) for `function`.
    pub(crate) fn admit(&self, function: &str, item: T, bytes: usize) -> Admit<T> {
        let mut lines = self.lock();
        let line = lines.line(function);
        if line.waiting.is_empty() && line.may_run() {
            line.running += 1;
            return Admit::Run(item);
        }
        if line.full(bytes) {
            return Admit::Dropped(item);
        }
        line.join(item, bytes);
        Admit::Queued
    }

    /// Whether an event of `bytes` payload offered for `function` now would be dropped.
    pub(crate) fn full(&self, function: &str, bytes: usize) -> bool {
        let lines = self.lock();
        lines.by_function.get(function).is_some_and(|l| {
            let runs = l.waiting.is_empty() && l.may_run();
            !runs && l.full(bytes)
        })
    }

    /// Offers an item that was accepted before, whatever waits already: the one to run, when a runner's place was taken for it.
    pub(crate) fn admit_kept(&self, function: &str, item: T, bytes: usize) -> Option<T> {
        let mut lines = self.lock();
        let line = lines.line(function);
        line.join(item, bytes);
        line.take()
    }

    /// A runner of `function` is done with its event: the next one, or `None` and its place is given back.
    pub(crate) fn next(&self, function: &str) -> Option<T> {
        let mut lines = self.lock();
        let line = lines.by_function.get_mut(function)?;
        line.running = line.running.saturating_sub(1);
        let next = line.take();
        lines.tidy(function);
        next
    }

    /// An event for one more runner, when the function may have one.
    pub(crate) fn more(&self, function: &str) -> Option<T> {
        self.lock().by_function.get_mut(function)?.take()
    }

    /// The runner of `item` got no place for it, or (`broken`) could not run that version: the item joins the line again, at its end so
    /// that it does not hold up what can be run, and the runner goes. The function waits when it was the last one.
    pub(crate) fn put_back(
        &self,
        function: &str,
        (item, bytes): (T, usize),
        broken: Option<String>,
    ) -> Option<Wait> {
        let mut lines = self.lock();
        let id = lines.waits + 1;
        let line = lines.line(function);
        line.join(item, bytes);
        line.running = line.running.saturating_sub(1);
        if line.running > 0 || line.wait.is_some() {
            return None;
        }
        let secs = (1_u64 << line.refused.min(9)).min(MAX_WAIT_SECS);
        line.refused += 1;
        line.wait = Some(id);
        line.broken = broken;
        lines.waits = id;
        Some(Wait { secs, id })
    }

    /// The function's wait `id` is over: the event to try, unless the wait was cut short.
    pub(crate) fn wake(&self, function: &str, id: u64) -> Option<T> {
        let mut lines = self.lock();
        let line = lines.by_function.get_mut(function)?;
        if line.wait != Some(id) {
            return None;
        }
        line.wait = None;
        line.take()
    }

    /// An event of `function` got a place: there is no more need to wait.
    pub(crate) fn placed(&self, function: &str) {
        if let Some(line) = self.lock().by_function.get_mut(function) {
            line.refused = 0;
            line.wait = None;
            line.broken = None;
        }
    }

    /// `version` of `function` runs, for whomever. When that is what could not be run, the function need not wait any longer.
    pub(crate) fn runs(&self, function: &str, version: &str) {
        if let Some(line) = self.lock().by_function.get_mut(function)
            && line.broken.as_deref() == Some(version)
        {
            line.refused = 0;
            line.wait = None;
            line.broken = None;
        }
    }

    /// The function's reserved concurrency as it is now: more runners than that would only be refused.
    pub(crate) fn reserve(&self, function: &str, reserved: Option<i64>) {
        if let Some(line) = self.lock().by_function.get_mut(function) {
            line.places = reserved
                .and_then(|r| usize::try_from(r).ok())
                .map_or(RUNNING_PER_FUNCTION, |r| r.clamp(1, RUNNING_PER_FUNCTION));
        }
    }
}

impl<T> Lines<T> {
    fn line(&mut self, function: &str) -> &mut Line<T> {
        self.by_function
            .entry(function.to_owned())
            .or_insert_with(Line::new)
    }

    /// An idle function keeps no entry.
    fn tidy(&mut self, function: &str) {
        let idle = |l: &Line<T>| l.running == 0 && l.waiting.is_empty();
        if self.by_function.get(function).is_some_and(idle) {
            self.by_function.remove(function);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_runs_eight_at_once_and_the_rest_wait_in_order() {
        let q = Queue::default();
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit("f", i, 1), Admit::Run(i));
        }
        assert_eq!(q.admit("f", 100, 1), Admit::Queued);
        assert_eq!(q.admit("f", 101, 1), Admit::Queued);
        // Another function is not held up by the first.
        assert_eq!(q.admit("g", 7, 1), Admit::Run(7));
        assert_eq!(q.next("f"), Some(100));
        assert_eq!(q.next("f"), Some(101));
        for _ in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.next("f"), None);
        }
        assert!(
            !q.lock().by_function.contains_key("f"),
            "an idle function keeps no entry"
        );
    }

    #[test]
    fn what_waits_is_bounded_for_each_function() {
        let q = Queue::default();
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit("f", i, 1), Admit::Run(i));
        }
        assert_eq!(q.admit("f", 1, QUEUED_BYTES), Admit::Queued);
        assert_eq!(q.admit("f", 2, 1), Admit::Dropped(2), "bytes are bounded");
        assert_eq!(q.next("f"), Some(1));
        for i in 0..QUEUED_EVENTS {
            assert_eq!(q.admit("f", i, 0), Admit::Queued);
        }
        assert!(q.full("f", 0));
        assert_eq!(q.admit("f", 0, 0), Admit::Dropped(0), "events are bounded");
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit("h", i, 0), Admit::Run(i));
        }
        assert_eq!(q.admit("h", 9, 0), Admit::Queued, "each function's own");
    }

    #[test]
    fn a_function_without_a_place_waits_as_a_whole_and_twice_as_long_each_time() {
        let q = Queue::default();
        assert_eq!(q.admit("f", 1, 0), Admit::Run(1));
        assert_eq!(q.admit("f", 2, 0), Admit::Run(2));
        assert_eq!(q.put_back("f", (1, 0), None), None, "another still runs");
        let mut wait = q.put_back("f", (2, 0), None).unwrap();
        assert_eq!(q.admit("f", 3, 0), Admit::Queued, "it waits");
        assert_eq!(q.more("f"), None);
        let mut waits = vec![wait.secs];
        for _ in 0..10 {
            let one = q.wake("f", wait.id).unwrap();
            assert_eq!(q.more("f"), None, "one try");
            assert_eq!(q.wake("f", wait.id), None, "once");
            wait = q.put_back("f", (one, 0), None).unwrap();
            waits.push(wait.secs);
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        assert!(q.wake("f", wait.id).is_some());
        q.placed("f");
        assert!(q.more("f").is_some() && q.more("f").is_some(), "it drains");
    }

    #[test]
    fn a_function_has_no_more_runners_than_places() {
        let q = Queue::default();
        assert_eq!(q.admit("f", 1, 0), Admit::Run(1));
        q.reserve("f", Some(2));
        assert_eq!(q.admit("f", 2, 0), Admit::Run(2));
        assert_eq!(q.admit("f", 3, 0), Admit::Queued);
        assert_eq!(q.next("f"), Some(3));
        q.reserve("f", None);
        assert_eq!(q.admit("f", 4, 0), Admit::Run(4));
    }

    #[test]
    fn a_wait_ends_when_the_version_that_could_not_be_run_runs() {
        let q = Queue::default();
        assert_eq!(q.admit("f", 1, 0), Admit::Run(1));
        let wait = q.put_back("f", (1, 0), Some("2".into())).unwrap();
        q.runs("f", "1");
        assert_eq!(q.more("f"), None, "another version");
        q.runs("f", "2");
        assert_eq!(q.more("f"), Some(1));
        assert_eq!(q.wake("f", wait.id), None, "the wait was cut short");
        // Refused for want of a place, a run for somebody else says nothing: it has the place.
        q.put_back("f", (1, 0), None).unwrap();
        q.runs("f", "2");
        assert_eq!(q.more("f"), None);
    }
}

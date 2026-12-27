//! The queue asynchronous invocations wait in for their function (`async_invoke.rs` says how it is used).

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, PoisonError};

/// The most new events waiting, of every function, and the most bytes of their payloads; and as many again of one function's older ones.
pub(crate) const QUEUED_EVENTS: usize = 10_000;
pub(crate) const QUEUED_BYTES: usize = 64 * 1024 * 1024;
/// How many of one function's events run at once.
pub(crate) const RUNNING_PER_FUNCTION: usize = 8;

/// Events waiting, per function.
#[derive(Debug)]
pub(crate) struct Queue<T> {
    state: Mutex<Waiting<T>>,
}

#[derive(Debug)]
struct Waiting<T> {
    by_function: HashMap<String, Line<T>>,
    events: usize,
    bytes: usize,
}

#[derive(Debug)]
struct Line<T> {
    waiting: VecDeque<(T, usize)>,
    /// The older events whose turn has come: put back once, or left by an earlier run. They and the new ones take turns.
    older: VecDeque<(T, usize)>,
    /// How many older ones there are, those that still sleep too, and their bytes.
    older_events: usize,
    older_bytes: usize,
    older_next: bool,
    running: usize,
}

impl<T> Line<T> {
    const fn empty() -> Self {
        Self {
            waiting: VecDeque::new(),
            older: VecDeque::new(),
            older_events: 0,
            older_bytes: 0,
            older_next: false,
            running: 0,
        }
    }

    const fn older_full(&self) -> bool {
        self.older_events >= QUEUED_EVENTS || self.older_bytes > QUEUED_BYTES
    }

    const fn one_older(&mut self, bytes: usize) {
        self.older_events += 1;
        self.older_bytes += bytes;
    }

    const fn one_older_less(&mut self, bytes: usize) {
        self.older_events = self.older_events.saturating_sub(1);
        self.older_bytes = self.older_bytes.saturating_sub(bytes);
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(Waiting {
                by_function: HashMap::new(),
                events: 0,
                bytes: 0,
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

impl<T> Waiting<T> {
    fn line(&mut self, function: &str) -> &mut Line<T> {
        self.by_function
            .entry(function.to_owned())
            .or_insert_with(Line::empty)
    }
}

impl<T> Queue<T> {
    /// Offers `item` (of `bytes` payload) for `function`.
    pub(crate) fn admit(&self, function: &str, item: T, bytes: usize) -> Admit<T> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let s = &mut *guard;
        let full = s.events >= QUEUED_EVENTS || s.bytes + bytes > QUEUED_BYTES;
        let line = s.line(function);
        if line.older_full() {
            return Admit::Dropped(item);
        }
        if line.running < RUNNING_PER_FUNCTION {
            line.running += 1;
            return Admit::Run(item);
        }
        if full {
            return Admit::Dropped(item);
        }
        line.waiting.push_back((item, bytes));
        s.events += 1;
        s.bytes += bytes;
        Admit::Queued
    }

    /// Whether an event of `bytes` payload offered for `function` now would be dropped.
    pub(crate) fn full(&self, function: &str, bytes: usize) -> bool {
        let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.by_function.get(function).is_some_and(|l| {
            let full = s.events >= QUEUED_EVENTS || s.bytes + bytes > QUEUED_BYTES;
            l.older_full() || (full && l.running >= RUNNING_PER_FUNCTION)
        })
    }

    /// Offers an item an earlier run took, whatever waits already: it back, when a runner's place was taken for it.
    pub(crate) fn admit_kept(&self, function: &str, item: T, bytes: usize) -> Option<T> {
        self.put_back(function, bytes);
        self.back(function, item, bytes)
    }

    /// An item of `function` is put back, and is offered again later ([`Self::back`]): until then its runner takes others.
    pub(crate) fn put_back(&self, function: &str, bytes: usize) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.line(function).one_older(bytes);
    }

    /// Offers an item that was put back: it back, when a runner's place was taken for it.
    pub(crate) fn back(&self, function: &str, item: T, bytes: usize) -> Option<T> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let line = guard.line(function);
        if line.running < RUNNING_PER_FUNCTION {
            line.running += 1;
            line.one_older_less(bytes);
            return Some(item);
        }
        line.older.push_back((item, bytes));
        None
    }

    /// A runner of `function` is done with its event: the next one, new and older ones by turns, or `None` and its place is given back.
    pub(crate) fn next(&self, function: &str) -> Option<T> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let s = &mut *guard;
        let line = s.by_function.get_mut(function)?;
        line.older_next = !line.older_next;
        if (line.older_next || line.waiting.is_empty())
            && let Some((item, bytes)) = line.older.pop_front()
        {
            line.one_older_less(bytes);
            return Some(item);
        }
        if let Some((item, bytes)) = line.waiting.pop_front() {
            s.events -= 1;
            s.bytes -= bytes;
            return Some(item);
        }
        line.running = line.running.saturating_sub(1);
        if line.running == 0 && line.older_events == 0 {
            s.by_function.remove(function);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_runs_eight_at_once_and_the_rest_wait_in_order_within_the_bounds() {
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
            !q.state.lock().unwrap().by_function.contains_key("f"),
            "an idle function keeps no entry"
        );
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit("f", i, 1), Admit::Run(i));
        }
        assert_eq!(q.admit("f", 1, QUEUED_BYTES), Admit::Queued);
        assert_eq!(q.admit("f", 2, 1), Admit::Dropped(2), "bytes are bounded");
        assert_eq!(q.next("f"), Some(1));
        for i in 0..QUEUED_EVENTS {
            assert_eq!(q.admit("f", i, 0), Admit::Queued);
        }
        assert_eq!(q.admit("f", 0, 0), Admit::Dropped(0), "events are bounded");
    }

    #[test]
    fn what_was_put_back_holds_up_no_other_function_and_takes_turns_with_what_is_new() {
        let q = Queue::default();
        for i in 0..QUEUED_EVENTS {
            q.put_back("f", 0);
            assert_eq!(q.full("f", 1), i + 1 == QUEUED_EVENTS, "{i}");
        }
        assert_eq!(q.admit("f", 1, 1), Admit::Dropped(1), "bounded too");
        assert_eq!(
            q.admit("g", 2, 1),
            Admit::Run(2),
            "another function's are not"
        );
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.back("f", i, 0), Some(i));
        }
        assert_eq!(q.back("f", 50, 0), None);
        assert_eq!(q.back("f", 51, 0), None);
        assert_eq!(q.admit("f", 90, 0), Admit::Queued);
        assert_eq!(q.admit("f", 91, 0), Admit::Queued);
        let order = [q.next("f"), q.next("f"), q.next("f"), q.next("f")];
        assert_eq!(order, [Some(50), Some(90), Some(51), Some(91)]);
        for _ in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.next("f"), None);
        }
        assert!(
            q.state.lock().unwrap().by_function.contains_key("f"),
            "others still sleep"
        );
    }
}

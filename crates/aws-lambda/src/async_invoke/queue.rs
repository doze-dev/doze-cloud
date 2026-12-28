//! The lines asynchronous invocations wait in for their function (`async_invoke.rs` says how it is used).
//!
//! A function has a line for each qualifier its events were sent to (`$LATEST` without one; an alias is a line of its own, as it may point
//! elsewhere tomorrow). The runners, the reserved concurrency and the bounds are the function's, and its lines take turns.
//!
//! What cannot take an event waits as a whole, not each of its events. No place for the function (`429`): the function waits. A version
//! that cannot be run here now (`5xx`): its line waits, and the others go on. The states are the same for both:
//!
//! | The function, or the line | Runners it may have | Left by |
//! |---|---|---|
//! | runs | the function: as many as it may have places, at most [`RUNNING_PER_FUNCTION`]; a line: what the function has | an event is put back: it waits (the function: when that was its last runner) |
//! | waits | none; what comes joins the line | its wait is over, or cut short ([`Queue::freed`]): one try; [`Queue::runs`], [`Queue::changed`]: it runs |
//! | has one try | one | the event got a place (the function) or ran (the line): it runs; it is put back: it waits, twice as long |

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most events of one function that wait, and the most bytes of their payloads.
pub(crate) const QUEUED_EVENTS: usize = 10_000;
pub(crate) const QUEUED_BYTES: usize = 64 * 1024 * 1024;
/// How many of one function's events run at once.
pub(crate) const RUNNING_PER_FUNCTION: usize = 8;
/// The longest a function waits before it is tried again (s).
const MAX_WAIT_SECS: u64 = 300;

/// Events waiting, per function and qualifier.
#[derive(Debug)]
pub(crate) struct Queue<T> {
    state: Mutex<Functions<T>>,
}

#[derive(Debug)]
struct Functions<T> {
    by_name: HashMap<String, Function<T>>,
    /// The waits begun so far: a wait that was cut short is told from the one that came after it.
    waits: u64,
}

/// Whether a function or a line waits.
#[derive(Debug, Default)]
struct Pause {
    /// It was refused, and has one try at a time until it is not.
    refused: bool,
    /// The waits in a row.
    row: u32,
    /// Its wait, while it waits.
    id: Option<u64>,
}

impl Pause {
    fn may_run(&self, running: usize, most: usize) -> bool {
        self.id.is_none() && running < if self.refused { 1 } else { most }
    }

    /// Begins the wait `id`: how long it is (s).
    fn begin(&mut self, id: u64) -> u64 {
        let secs = (1_u64 << self.row.min(9)).min(MAX_WAIT_SECS);
        self.row += 1;
        self.refused = true;
        self.id = Some(id);
        secs
    }
}

#[derive(Debug)]
struct Function<T> {
    /// The line whose turn is next comes first.
    lines: VecDeque<Line<T>>,
    waiting: usize,
    bytes: usize,
    running: usize,
    /// How many runners it may have.
    places: usize,
    pause: Pause,
    /// A place came free since its only runner began: one that finds none need not wait for the next.
    freed: bool,
}

#[derive(Debug)]
struct Line<T> {
    qualifier: String,
    waiting: VecDeque<(T, usize)>,
    running: usize,
    pause: Pause,
    /// The version that could not be run, when it waits.
    broken: Option<String>,
}

impl<T> Line<T> {
    fn may_run(&self) -> bool {
        self.pause.may_run(self.running, RUNNING_PER_FUNCTION)
    }

    fn resume(&mut self) {
        self.pause = Pause::default();
        self.broken = None;
    }
}

impl<T> Function<T> {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            waiting: 0,
            bytes: 0,
            running: 0,
            places: RUNNING_PER_FUNCTION,
            pause: Pause::default(),
            freed: false,
        }
    }

    fn may_run(&self) -> bool {
        self.pause.may_run(self.running, self.places)
    }

    fn find(&mut self, qualifier: &str) -> Option<&mut Line<T>> {
        self.lines.iter_mut().find(|l| l.qualifier == qualifier)
    }

    /// Whether an event for `qualifier` would run at once.
    fn direct(&self, qualifier: &str) -> bool {
        let line = self.lines.iter().find(|l| l.qualifier == qualifier);
        self.may_run() && line.is_none_or(|l| l.waiting.is_empty() && l.may_run())
    }

    fn full(&self, bytes: usize) -> bool {
        self.waiting >= QUEUED_EVENTS || self.bytes + bytes > QUEUED_BYTES
    }

    fn join(&mut self, qualifier: &str, item: T, bytes: usize) {
        self.waiting += 1;
        self.bytes += bytes;
        if let Some(line) = self.find(qualifier) {
            line.waiting.push_back((item, bytes));
            return;
        }
        self.lines.push_back(Line {
            qualifier: qualifier.to_owned(),
            waiting: VecDeque::from([(item, bytes)]),
            running: 0,
            pause: Pause::default(),
            broken: None,
        });
    }

    /// The next item of the line whose turn it is, with a runner's place for it.
    fn take(&mut self) -> Option<T> {
        if !self.may_run() {
            return None;
        }
        let ready = |l: &Line<T>| l.may_run() && !l.waiting.is_empty();
        let at = self.lines.iter().position(ready)?;
        let mut line = self.lines.remove(at)?;
        let taken = line.waiting.pop_front();
        line.running += 1;
        self.lines.push_back(line);
        let (item, bytes) = taken?;
        self.waiting -= 1;
        self.bytes -= bytes;
        if self.running == 0 {
            self.freed = false;
        }
        self.running += 1;
        Some(item)
    }

    /// A runner of `qualifier`'s is done with its event.
    fn done(&mut self, qualifier: &str) {
        self.running = self.running.saturating_sub(1);
        if let Some(line) = self.find(qualifier) {
            line.running = line.running.saturating_sub(1);
        }
    }
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(Functions {
                by_name: HashMap::new(),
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

/// A wait that has begun: [`Queue::wake`] after so many seconds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Wait {
    pub(crate) secs: u64,
    pub(crate) id: u64,
}

impl<T> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, Functions<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers `item` (of `bytes` payload) for `qualifier` of `function`.
    pub(crate) fn admit(
        &self,
        (function, qualifier): (&str, &str),
        item: T,
        bytes: usize,
    ) -> Admit<T> {
        let mut all = self.lock();
        let f = all.function(function);
        let direct = f.direct(qualifier);
        if !direct && f.full(bytes) {
            return Admit::Dropped(item);
        }
        f.join(qualifier, item, bytes);
        // This one, unless another line's turn has just come: the runner is the function's.
        match direct.then(|| f.take()).flatten() {
            Some(item) => Admit::Run(item),
            None => Admit::Queued,
        }
    }

    /// Whether an event of `bytes` payload offered for `qualifier` of `function` now would be dropped.
    pub(crate) fn full(&self, (function, qualifier): (&str, &str), bytes: usize) -> bool {
        let all = self.lock();
        let f = all.by_name.get(function);
        f.is_some_and(|f| !f.direct(qualifier) && f.full(bytes))
    }

    /// Queues an item that was accepted before, whatever waits already; [`Self::more`] runs it when it may run.
    pub(crate) fn admit_kept(&self, (function, qualifier): (&str, &str), item: T, bytes: usize) {
        self.lock().function(function).join(qualifier, item, bytes);
    }

    /// A runner of `qualifier` is done with its event: the function's next one, or `None` and its place is given back.
    pub(crate) fn next(&self, (function, qualifier): (&str, &str)) -> Option<T> {
        let mut all = self.lock();
        let f = all.by_name.get_mut(function)?;
        f.done(qualifier);
        let next = f.take();
        all.tidy(function);
        next
    }

    /// An event for one more runner, when the function may have one.
    pub(crate) fn more(&self, function: &str) -> Option<T> {
        self.lock().by_name.get_mut(function)?.take()
    }

    /// The runner of `item` got no place for it, or (`broken`) could not run that version: the item joins its line again, at the end so
    /// that it does not hold up what can be run, and the runner goes. The answer is the wait that begins with it, if one does.
    pub(crate) fn put_back(
        &self,
        (function, qualifier): (&str, &str),
        (item, bytes): (T, usize),
        broken: Option<String>,
    ) -> Option<Wait> {
        let mut all = self.lock();
        let id = all.waits + 1;
        let f = all.function(function);
        f.join(qualifier, item, bytes);
        f.done(qualifier);
        let pause = if broken.is_some() {
            // It had a place: that is not what is wrong.
            f.pause = Pause::default();
            let line = f.find(qualifier)?;
            if line.pause.id.is_some() {
                return None;
            }
            line.broken = broken;
            &mut line.pause
        } else {
            // The runners that are left give their places back, and take the next events.
            f.pause.refused = true;
            if f.running > 0 || f.freed || f.pause.id.is_some() {
                return None;
            }
            &mut f.pause
        };
        let secs = pause.begin(id);
        all.waits = id;
        Some(Wait { secs, id })
    }

    /// The wait `id` is over, unless it was cut short: what waited has one try.
    pub(crate) fn wake(&self, function: &str, id: u64) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            let lines = f.lines.iter_mut().map(|l| &mut l.pause);
            let mut all = std::iter::once(&mut f.pause).chain(lines);
            if let Some(pause) = all.find(|p| p.id == Some(id)) {
                pause.id = None;
            }
        }
    }

    /// An event for `qualifier` got a place, and ran: there is no more need to wait.
    pub(crate) fn placed(&self, (function, qualifier): (&str, &str)) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            f.pause = Pause::default();
            if let Some(line) = f.find(qualifier) {
                line.resume();
            }
        }
    }

    /// An invocation of the function, whosever, gave its place back: when the function waits for one, it has a try.
    pub(crate) fn freed(&self, function: &str) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            f.freed = true;
            f.pause.id = None;
            if f.running > 0 {
                // Beside a runner that is left. A refusal says so again.
                f.pause.refused = false;
            }
        }
    }

    /// `version` of `function` runs, for whomever: the lines for which it could not be run need not wait any longer.
    pub(crate) fn runs(&self, function: &str, version: &str) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            let broken = |l: &&mut Line<T>| l.broken.as_deref() == Some(version);
            f.lines.iter_mut().filter(broken).for_each(Line::resume);
        }
    }

    /// The function was changed: none of its waits says anything about it as it is now.
    pub(crate) fn changed(&self, function: &str) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            f.pause = Pause::default();
            f.lines.iter_mut().for_each(Line::resume);
        }
    }

    /// The function's reserved concurrency as it is now: more runners than that would only be refused.
    pub(crate) fn reserve(&self, function: &str, reserved: Option<i64>) {
        if let Some(f) = self.lock().by_name.get_mut(function) {
            f.places = reserved
                .and_then(|r| usize::try_from(r).ok())
                .map_or(RUNNING_PER_FUNCTION, |r| r.clamp(1, RUNNING_PER_FUNCTION));
        }
    }
}

impl<T> Functions<T> {
    fn function(&mut self, name: &str) -> &mut Function<T> {
        self.by_name
            .entry(name.to_owned())
            .or_insert_with(Function::new)
    }

    /// An idle line, and an idle function, keep no entry.
    fn tidy(&mut self, function: &str) {
        if let Some(f) = self.by_name.get_mut(function) {
            f.lines.retain(|l| l.running > 0 || !l.waiting.is_empty());
            if f.lines.is_empty() {
                self.by_name.remove(function);
            }
        }
    }
}

#[cfg(test)]
mod model;

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines of the function `f`, and one of `g`.
    const F: (&str, &str) = ("f", "$LATEST");
    const F1: (&str, &str) = ("f", "1");
    const G: (&str, &str) = ("g", "$LATEST");

    #[test]
    fn a_function_runs_eight_at_once_and_the_rest_wait_in_order() {
        let q = Queue::default();
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit(F, i, 1), Admit::Run(i));
        }
        assert_eq!(q.admit(F, 100, 1), Admit::Queued);
        assert_eq!(q.admit(F, 101, 1), Admit::Queued);
        // Another function is not held up by the first.
        assert_eq!(q.admit(G, 7, 1), Admit::Run(7));
        assert_eq!(q.next(F), Some(100));
        assert_eq!(q.next(F), Some(101));
        for _ in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.next(F), None);
        }
        assert!(
            !q.lock().by_name.contains_key("f"),
            "an idle function keeps no entry"
        );
    }

    #[test]
    fn the_lines_of_a_function_take_turns() {
        let q = Queue::default();
        q.admit_kept(F, 0, 0);
        q.reserve("f", Some(1));
        assert_eq!(q.more("f"), Some(0));
        for (line, items) in [(F, [1, 2, 3]), (F1, [11, 12, 13])] {
            for i in items {
                assert_eq!(q.admit(line, i, 0), Admit::Queued, "one place for both");
            }
        }
        let mut last = F;
        for want in [1, 11, 2, 12, 3, 13] {
            assert_eq!(q.next(last), Some(want));
            last = if want > 10 { F1 } else { F };
        }
        assert_eq!(q.next(last), None);
    }

    #[test]
    fn what_waits_is_bounded_for_each_function() {
        let q = Queue::default();
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit(F, i, 1), Admit::Run(i));
        }
        assert_eq!(q.admit(F, 1, QUEUED_BYTES), Admit::Queued);
        assert_eq!(q.admit(F1, 2, 1), Admit::Dropped(2), "bytes are bounded");
        assert_eq!(q.next(F), Some(1));
        for i in 0..QUEUED_EVENTS {
            let line = if i % 2 == 0 { F } else { F1 };
            assert_eq!(q.admit(line, i, 0), Admit::Queued);
        }
        assert!(q.full(F, 0) && q.full(F1, 0));
        assert_eq!(q.admit(F, 0, 0), Admit::Dropped(0), "events are bounded");
        for i in 0..RUNNING_PER_FUNCTION {
            assert_eq!(q.admit(G, i, 0), Admit::Run(i));
        }
        assert_eq!(q.admit(G, 9, 0), Admit::Queued, "each function's own");
    }

    #[test]
    fn a_function_without_a_place_waits_as_a_whole_and_twice_as_long_each_time() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        assert_eq!(q.admit(F, 2, 0), Admit::Run(2));
        assert_eq!(q.put_back(F, (1, 0), None), None, "another still runs");
        assert_eq!(q.more("f"), None, "and takes the next");
        let mut wait = q.put_back(F, (2, 0), None).unwrap();
        assert_eq!(q.admit(F, 3, 0), Admit::Queued, "it waits");
        assert_eq!(q.admit(F1, 4, 0), Admit::Queued, "whatever the version");
        assert_eq!(q.more("f"), None);
        let mut waits = vec![wait.secs];
        for _ in 0..10 {
            q.wake("f", wait.id);
            let one = q.more("f").unwrap();
            assert_eq!(q.more("f"), None, "one try");
            let line = if one == 4 { F1 } else { F };
            wait = q.put_back(line, (one, 0), None).unwrap();
            waits.push(wait.secs);
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        q.wake("f", wait.id);
        assert!(q.more("f").is_some());
        q.placed(F);
        assert!(q.more("f").is_some() && q.more("f").is_some(), "it drains");
    }

    #[test]
    fn a_place_that_comes_free_ends_the_wait_for_one() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        let wait = q.put_back(F, (1, 0), None).unwrap();
        q.freed("f");
        assert_eq!(q.more("f"), Some(1));
        q.wake("f", wait.id);
        // It came free after this one was refused and before it was put back: no wait begins.
        q.freed("f");
        assert_eq!(q.put_back(F, (1, 0), None), None);
        assert_eq!(q.more("f"), Some(1), "one try more");
        assert!(q.put_back(F, (1, 0), None).is_some());
    }

    #[test]
    fn a_place_that_comes_free_beside_a_runner_is_taken() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        assert_eq!(q.admit(F, 2, 0), Admit::Run(2));
        assert_eq!(q.put_back(F, (2, 0), None), None);
        assert_eq!(q.more("f"), None, "a caller has the other place");
        q.freed("f");
        assert_eq!(q.more("f"), Some(2), "the long event 1 still runs");
    }

    #[test]
    fn a_function_has_no_more_runners_than_places() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        q.reserve("f", Some(2));
        assert_eq!(q.admit(F, 2, 0), Admit::Run(2));
        assert_eq!(q.admit(F1, 3, 0), Admit::Queued);
        assert_eq!(q.next(F), Some(3));
        q.reserve("f", None);
        assert_eq!(q.admit(F, 4, 0), Admit::Run(4));
    }

    #[test]
    fn a_version_that_cannot_be_run_waits_and_the_others_go_on() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        assert_eq!(q.admit(F, 2, 0), Admit::Run(2));
        assert_eq!(
            q.put_back(F, (1, 0), Some("$LATEST".into())).unwrap().secs,
            1
        );
        assert_eq!(
            q.put_back(F, (2, 0), Some("$LATEST".into())),
            None,
            "one wait"
        );
        assert_eq!(q.more("f"), None);
        assert_eq!(q.admit(F1, 11, 0), Admit::Run(11));
        q.runs("f", "1");
        q.placed(F1);
        q.freed("f");
        assert_eq!(q.next(F1), None, "the other still waits");
        assert_eq!(q.admit(F, 3, 0), Admit::Queued);
    }

    #[test]
    fn a_wait_ends_when_the_version_that_could_not_be_run_runs() {
        let q = Queue::default();
        assert_eq!(q.admit(F, 1, 0), Admit::Run(1));
        let wait = q.put_back(F, (1, 0), Some("2".into())).unwrap();
        q.runs("f", "1");
        assert_eq!(q.more("f"), None, "another version");
        q.runs("f", "2");
        assert_eq!(q.more("f"), Some(1));
        // Refused for want of a place, a run for somebody else says nothing: it has the place.
        q.put_back(F, (1, 0), None).unwrap();
        q.wake("f", wait.id);
        q.runs("f", "2");
        assert_eq!(
            q.more("f"),
            None,
            "the wait that was cut short ends no other"
        );
    }
}

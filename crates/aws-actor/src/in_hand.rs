//! The kept work this process has in hand, by its row's key. Work that must outlive a stop is a row on disk until it is over, and the next
//! start does what the rows say. The server takes calls before that start has read them, so a row may be one this process made a moment
//! ago: whoever means to do a row's work takes its key here first, and only one of them gets it.
//!
//! | State of the key | The process does what it accepted | The start hands out what is on disk |
//! |---|---|---|
//! | not here | taken | taken, and kept here for good: the one who made the row may still come for it |
//! | taken | left alone | left alone |
//! | over while no start reads | forgotten | (its row is gone) |
//! | over while a start reads | forgotten when that is done | left alone: what was read may still hold the row |

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What is known of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    /// Taken by what accepted it.
    Taken,
    /// Over, and a start that is reading may still hand it out.
    Over,
    /// Handed out by a start.
    Left,
}

#[derive(Debug, Default)]
struct Keys {
    held: HashMap<String, Held>,
    /// The starts that are reading.
    reading: usize,
}

/// The keys in hand, for the life of a service (an actor comes and goes).
#[derive(Debug, Default)]
pub struct InHand(Mutex<Keys>);

/// A start that is reading what is on disk, until it is dropped.
#[derive(Debug)]
pub struct Resuming<'a>(&'a InHand);

impl InHand {
    fn keys(&self) -> MutexGuard<'_, Keys> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_as(&self, key: &str, held: Held) -> bool {
        let mut keys = self.keys();
        if keys.held.contains_key(key) {
            return false;
        }
        keys.held.insert(key.to_owned(), held);
        true
    }

    /// Takes work this process accepted: `false` when it is in hand already.
    #[must_use]
    pub fn take(&self, key: &str) -> bool {
        self.take_as(key, Held::Taken)
    }

    /// The work is over and its row is gone.
    pub fn over(&self, key: &str) {
        let mut keys = self.keys();
        let reading = keys.reading > 0;
        match keys.held.get_mut(key) {
            Some(held @ Held::Taken) if reading => *held = Held::Over,
            Some(Held::Taken) => {
                keys.held.remove(key);
            }
            Some(Held::Over | Held::Left) | None => {}
        }
    }

    /// Begins a start's reading of the rows: before the first is read.
    pub fn resuming(&self) -> Resuming<'_> {
        self.keys().reading += 1;
        Resuming(self)
    }
}

impl Resuming<'_> {
    /// Takes work found on disk: `false` when this process has, or had, it in hand.
    #[must_use]
    pub fn take(&self, key: &str) -> bool {
        self.0.take_as(key, Held::Left)
    }
}

impl Drop for Resuming<'_> {
    fn drop(&mut self) {
        let mut keys = self.0.keys();
        keys.reading = keys.reading.saturating_sub(1);
        if keys.reading == 0 {
            keys.held.retain(|_, held| *held != Held::Over);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_accepted_before_the_start_has_read_is_not_handed_out_again() {
        let h = InHand::default();
        assert!(h.take("mine"));
        let start = h.resuming();
        assert!(!start.take("mine"));
        assert!(start.take("left"));
        assert!(!h.take("left"), "whoever made the row comes late");
    }

    #[test]
    fn work_that_ended_while_the_start_read_is_not_handed_out_from_what_it_read() {
        let h = InHand::default();
        assert!(h.take("mine"));
        let start = h.resuming();
        h.over("mine");
        assert!(!start.take("mine"));
        drop(start);
        assert!(h.keys().held.is_empty(), "and forgotten then");
    }

    #[test]
    fn work_that_is_over_is_forgotten() {
        let h = InHand::default();
        assert!(h.take("mine"));
        h.over("mine");
        assert!(h.keys().held.is_empty());
        let start = h.resuming();
        assert!(start.take("left"));
        h.over("left");
        drop(start);
        assert!(!h.take("left"), "one a start handed out stays known");
    }
}

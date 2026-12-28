//! The queue against a function on paper, its steps in any order: nothing is stranded, nothing spins, and every event ends once.
//! Each step of `async_invoke.rs` and `invoke.rs` that touches the queue is one here.

use super::*;
const L: [(&str, &str); 3] = [("f", "$LATEST"), ("f", "1"), ("f", "live")];
#[derive(Clone, Copy, Debug)]
enum At {
    Try,
    Broken,
    Refused,
    Run,
    Freed,
    Placed,
    Next,
}
struct W {
    q: Queue<(u32, usize)>,
    rs: Vec<((u32, usize), At)>,
    sync: Vec<bool>,
    held: i64,
    reserve: i64,
    broken: [bool; 3],
    timers: Vec<u64>,
    done: Vec<u32>,
    tries: u64,
    made: u32,
}
impl W {
    fn more(&mut self) {
        while let Some(i) = self.q.more("f") {
            self.rs.push((i, At::Try));
        }
    }
    fn runner(&mut self, i: usize) {
        let (it, at) = self.rs[i];
        let line = L[it.1];
        let next = match at {
            At::Try => {
                self.q.reserve("f", Some(self.reserve));
                self.tries += 1;
                if self.held >= self.reserve {
                    At::Refused
                } else if self.broken[it.1] {
                    self.q.freed("f");
                    self.more();
                    At::Broken
                } else {
                    self.held += 1;
                    self.q.runs("f", line.1);
                    self.more();
                    At::Run
                }
            }
            At::Broken | At::Refused => {
                self.rs.remove(i);
                let b = matches!(at, At::Broken).then(|| line.1.to_owned());
                if let Some(w) = self.q.put_back(line, (it, 0), b) {
                    assert!(w.secs >= 1);
                    self.timers.push(w.id);
                }
                self.more();
                return;
            }
            At::Run => {
                self.held -= 1;
                At::Freed
            }
            At::Freed => {
                self.q.freed("f");
                self.more();
                At::Placed
            }
            At::Placed => {
                self.q.placed(line);
                self.more();
                self.done.push(it.0);
                At::Next
            }
            At::Next => {
                self.rs.remove(i);
                if let Some(n) = self.q.next(line) {
                    self.rs.push((n, At::Try));
                }
                return;
            }
        };
        self.rs[i].1 = next;
    }
    /// All that needs no timer and no change from outside; a spin does not end.
    fn settle(&mut self, r: &mut impl FnMut(usize) -> usize) {
        let mut n = 0_u32;
        while !self.rs.is_empty() || !self.sync.is_empty() {
            n += 1;
            assert!(n < 200_000, "it spins");
            let k = r(self.rs.len() + self.sync.len());
            if k < self.rs.len() {
                self.runner(k)
            } else {
                self.sync_step(k - self.rs.len())
            }
        }
    }
    fn sync_step(&mut self, k: usize) {
        if self.sync[k] {
            self.held -= 1;
            self.sync[k] = false;
        } else {
            self.sync.remove(k);
            self.q.freed("f");
            self.more();
        }
    }
    fn check(&self) {
        let all = self.q.lock();
        let Some(f) = all.by_name.get("f") else {
            assert_eq!(self.done.len() as u32, self.made);
            return;
        };
        assert!(f.waiting > 0, "an empty entry stays");
        assert_eq!(f.waiting + self.done.len(), self.made as usize);
        assert_eq!(f.running, 0);
        let timed = |p: &Pause| p.id.is_some_and(|i| self.timers.contains(&i));
        for l in &f.lines {
            assert_eq!(l.running, 0);
            if !l.waiting.is_empty() {
                assert!(timed(&f.pause) || timed(&l.pause), "stranded: {f:?}");
            }
        }
    }
}
impl W {
    fn new(reserve: i64) -> Self {
        Self {
            q: Queue::default(),
            rs: vec![],
            sync: vec![],
            held: 0,
            reserve,
            broken: [false; 3],
            timers: vec![],
            done: vec![],
            tries: 0,
            made: 0,
        }
    }

    /// Something from outside, or one step of a runner.
    fn step(&mut self, r: &mut impl FnMut(usize) -> usize) {
        match r(16) {
            0..=3 => {
                let it = (self.made, r(3));
                self.made += 1;
                match self.q.admit(L[it.1], it, 0) {
                    Admit::Run(i) => self.rs.push((i, At::Try)),
                    Admit::Queued => {}
                    Admit::Dropped(_) => panic!("there is room"),
                }
            }
            4 if self.held < self.reserve => {
                self.held += 1;
                self.sync.push(true);
            }
            5 if !self.sync.is_empty() => {
                let k = r(self.sync.len());
                self.sync_step(k);
            }
            6 => {
                let k = r(3);
                self.broken[k] = !self.broken[k];
                if r(2) == 0 {
                    self.q.changed("f");
                    self.more();
                }
            }
            7 => {
                self.reserve = 1 + i64::try_from(r(3)).unwrap();
                self.q.changed("f");
                self.more();
            }
            8 if !self.timers.is_empty() => {
                let k = r(self.timers.len());
                self.wake(k);
            }
            9 if r(4) == 0 => {
                self.settle(r);
                self.check();
            }
            10.. if !self.rs.is_empty() => {
                let k = r(self.rs.len());
                self.runner(k);
            }
            _ => {}
        }
    }

    fn wake(&mut self, timer: usize) {
        let id = self.timers.remove(timer);
        self.q.wake("f", id);
        self.more();
    }

    /// Repaired, and nobody says so: the timers alone bring every event to its end, once.
    fn end(&mut self, r: &mut impl FnMut(usize) -> usize) {
        self.settle(r);
        self.check();
        self.broken = [false; 3];
        let mut rounds = 0;
        while !self.timers.is_empty() {
            rounds += 1;
            assert!(rounds < 1000);
            self.wake(0);
            self.settle(r);
            self.check();
        }
        self.done.sort_unstable();
        self.done.dedup();
        assert_eq!(self.done.len(), self.made as usize, "once each");
        assert!(self.q.lock().by_name.is_empty());
    }
}

#[test]
fn nothing_is_stranded_and_nothing_spins() {
    let orders = std::env::var("ORDERS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(4_000_u64);
    for seed in 1..=orders {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut r = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 20) as usize) % n.max(1)
        };
        let mut w = W::new(1 + i64::try_from(r(3)).unwrap());
        for _ in 0..80 {
            w.step(&mut r);
        }
        w.end(&mut r);
    }
}

//! Whether the machine's clock may expire data ([`aws_core::expiry`]): the time it was last believed is kept in the data folder
//! (`clock-seen`), so a start under a clock that is far ahead of it waits too. A second line is there while the clock is in doubt: the time
//! it had and how long it had held, so that the hour it must hold adds up over starts.

use std::path::Path;
use std::sync::Arc;

use aws_core::expiry::{self, Kept, Seen};
use doze_fs::fs::{RealFs, write_durably};

const FILE: &str = "clock-seen";

/// Watches the clock for the data in `data`, which must be there.
pub(crate) fn watch(data: &Path) {
    let file = data.join(FILE);
    // WHY: a file that is not there or does not hold a time is a folder no doze-cloud has watched the clock for: it starts here.
    let last = std::fs::read_to_string(&file).ok().and_then(|t| read(&t));
    let tell = Arc::new(move |seen| match seen {
        Seen::Believed { .. } | Seen::Holding { .. } => {
            if let Err(e) = keep(&file, seen) {
                tracing::warn!("{FILE} could not be written in the data folder: {e}");
            }
        }
        Seen::Held { now_ms, instead_ms } => tracing::warn!(
            "the clock is {} days ahead of when this data was last in use: nothing expires by it until it has held for an hour of use",
            now_ms.saturating_sub(instead_ms) / expiry::STEP_MS
        ),
    });
    expiry::watch(last, now_ms(), ticks, tell);
}

/// Keeps what the next start goes on from.
pub(crate) fn stopped(data: &Path) {
    if let Some(seen) = expiry::stopping(now_ms()) {
        // WHY: without it the next start may wait an hour before it expires anything, no more.
        keep(&data.join(FILE), seen).ok();
    }
}

/// The file's lines: the time last believed; and, of a clock in doubt, the time it had and how long it had held.
fn read(text: &str) -> Option<Kept> {
    let mut lines = text.lines();
    let believed_ms = lines.next()?.trim().parse().ok()?;
    let doubted = lines.next().and_then(|l| {
        let (seen, held) = l.trim().split_once(' ')?;
        Some((seen.parse().ok()?, held.parse().ok()?))
    });
    Some(Kept {
        believed_ms,
        doubted,
    })
}

/// Writes what was seen. A clock in doubt leaves the time last believed as it is.
fn keep(file: &Path, seen: Seen) -> std::io::Result<()> {
    let text = match seen {
        Seen::Believed { now_ms } => format!("{now_ms}\n"),
        Seen::Holding { now_ms, held_ms } => {
            let Some(last) = read(&std::fs::read_to_string(file)?) else {
                return Ok(());
            };
            format!("{}\n{now_ms} {held_ms}\n", last.believed_ms)
        }
        Seen::Held { .. } => return Ok(()),
    };
    write_durably(&RealFs, file, text.as_bytes())
}

fn now_ms() -> i64 {
    doze_runtime::Clock::now_ms(&doze_runtime::SystemClock)
}

/// Milliseconds since some start, those the machine slept included.
#[cfg(unix)]
fn ticks() -> i64 {
    #[cfg(target_os = "linux")]
    const CLOCK: rustix::time::ClockId = rustix::time::ClockId::Boottime;
    // macOS's goes on while the machine sleeps.
    #[cfg(not(target_os = "linux"))]
    const CLOCK: rustix::time::ClockId = rustix::time::ClockId::Monotonic;
    let t = rustix::time::clock_gettime(CLOCK);
    t.tv_sec * 1000 + t.tv_nsec / 1_000_000
}

/// Milliseconds since the first call.
#[cfg(not(unix))]
fn ticks() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);
    i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX)
}

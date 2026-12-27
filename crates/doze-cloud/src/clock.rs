//! Whether the machine's clock may expire data ([`aws_core::expiry`]): the time it was last believed is kept in the data folder
//! (`clock-seen`), so a start under a clock that is far ahead of it waits too.

use std::path::Path;

use aws_core::expiry::{self, Seen};
use doze_fs::fs::{RealFs, write_durably};

const FILE: &str = "clock-seen";

/// Watches the clock for the data in `data`, which must be there.
pub(crate) fn watch(data: &Path) {
    let file = data.join(FILE);
    // WHY: a file that is not there or does not hold a time is a folder no doze-cloud has watched the clock for: it starts here.
    let last = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse().ok());
    let tell = Box::new(move |seen| match seen {
        Seen::Believed { now_ms } => {
            if let Err(e) = write_durably(&RealFs, &file, format!("{now_ms}\n").as_bytes()) {
                tracing::warn!("{FILE} could not be written in the data folder: {e}");
            }
        }
        Seen::Held { now_ms, instead_ms } => tracing::warn!(
            "the clock is {} days ahead of when this data was last in use: nothing expires by it until it has held for an hour",
            now_ms.saturating_sub(instead_ms) / expiry::STEP_MS
        ),
    });
    expiry::watch(last, now_ms(), ticks, tell);
}

/// Keeps the time of a stop, when the clock is believed.
pub(crate) fn stopped(data: &Path) {
    let now = now_ms();
    if expiry::by(now) == now {
        // WHY: without it the next start may wait an hour before it expires anything, no more.
        write_durably(&RealFs, &data.join(FILE), format!("{now}\n").as_bytes()).ok();
    }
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

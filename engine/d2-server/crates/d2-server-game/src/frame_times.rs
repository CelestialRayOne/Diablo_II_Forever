//! How long the game frames of all games take, for the load test (`loadtest/run.py`). With `D2_FRAME_TIMES` set, the
//! counts since the last line go to standard error every two seconds: `frame times work|gap <tenth of a ms>:<count> ...`.
//! `work` is one frame's own time, `gap` the time from one frame of a game to its next, 40 ms when it is on time.

use std::fmt::Write as _;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// Tenths of a millisecond; the last one counts everything longer.
const STEPS: usize = 5_000;
const EVERY_MILLIS: u64 = 2_000;

type Counts = [AtomicU32; STEPS];
static WORK: Counts = [const { AtomicU32::new(0) }; STEPS];
static GAP: Counts = [const { AtomicU32::new(0) }; STEPS];
static START: LazyLock<Option<Instant>> = LazyLock::new(|| std::env::var_os("D2_FRAME_TIMES").map(|_| Instant::now()));
static PRINTED: AtomicU64 = AtomicU64::new(0);

fn count(counts: &Counts, time: Duration) {
    counts[(time.as_micros() / 100).min(STEPS as u128 - 1) as usize].fetch_add(1, Relaxed);
}

fn line(name: &str, counts: &Counts) -> String {
    let mut line = format!("frame times {name}");
    for (step, count) in counts.iter().enumerate() {
        let count = count.swap(0, Relaxed);
        if count > 0 {
            let _ = write!(line, " {step}:{count}");
        }
    }
    line
}

/// Counts the frame that ran from `started` until now; `last` is the start of the game's frame before it.
pub(crate) fn record(started: Instant, last: &mut Option<Instant>) {
    let Some(start) = *START else { return };
    count(&WORK, started.elapsed());
    if let Some(last) = last.replace(started) {
        count(&GAP, started.duration_since(last));
    }
    let (now, printed) = (start.elapsed().as_millis() as u64, PRINTED.load(Relaxed));
    if now >= printed + EVERY_MILLIS && PRINTED.compare_exchange(printed, now, Relaxed, Relaxed).is_ok() {
        eprintln!("{}\n{}", line("work", &WORK), line("gap", &GAP));
    }
}

#[test]
fn a_line_counts_each_time_once() {
    static COUNTS: Counts = [const { AtomicU32::new(0) }; STEPS];
    for micros in [40, 1_250, 1_299, 9_000_000] {
        count(&COUNTS, Duration::from_micros(micros));
    }
    assert_eq!(line("work", &COUNTS), "frame times work 0:1 12:2 4999:1");
    assert_eq!(line("work", &COUNTS), "frame times work");
}

//! Work split over short-lived scoped threads. Where no thread can be started, the work runs on the calling
//! thread; a panic on another thread resumes on the calling one.
use std::sync::Mutex;

/// Bytes from which hashing or parsing is worth another thread.
pub(crate) const LARGE: usize = 1 << 20;

/// Threads used at most for one split.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(8)
}

/// Runs `a` and `b` at once and returns both results.
pub(crate) fn join<A: Send, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
    let task = Mutex::new(Some(a));
    let take = || task.lock().ok().and_then(|mut slot| slot.take());
    std::thread::scope(|s| {
        let spawned = std::thread::Builder::new().spawn_scoped(s, || take().map(|f| f()));
        let rb = b();
        let ra = match spawned {
            Ok(handle) => handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => None,
        };
        // The task runs here if no thread could be started.
        let ra = ra.unwrap_or_else(|| take().expect("a task runs once")());
        (ra, rb)
    })
}

/// [`join`] when `parallel`, otherwise `a` then `b` on the calling thread.
pub(crate) fn join_if<A: Send, B>(parallel: bool, a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
    if parallel { join(a, b) } else { (a(), b()) }
}

/// `f` of consecutive groups of `items` (each of at least `min` items, at most one group per thread), in
/// order.
pub(crate) fn groups<T: Sync, R: Send>(items: &[T], min: usize, f: impl Fn(&[T]) -> R + Sync) -> Vec<R> {
    let n = threads().min(items.len() / min.max(1)).max(1);
    if n == 1 {
        return vec![f(items)];
    }
    let per = items.len().div_ceil(n);
    let mut parts = items.chunks(per);
    let first = parts.next().unwrap_or_default();
    std::thread::scope(|s| {
        let f = &f;
        let spawned: Vec<_> =
            parts.map(|part| std::thread::Builder::new().spawn_scoped(s, move || f(part)).map_err(|_| part)).collect();
        let mut out = Vec::with_capacity(spawned.len() + 1);
        out.push(f(first));
        for task in spawned {
            out.push(match task {
                Ok(handle) => handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                Err(part) => f(part),
            });
        }
        out
    })
}

/// [`groups`] over mutable items.
pub(crate) fn groups_mut<T: Send, R: Send>(items: &mut [T], min: usize, f: impl Fn(&mut [T]) -> R + Sync) -> Vec<R> {
    let n = threads().min(items.len() / min.max(1)).max(1);
    if n == 1 {
        return vec![f(items)];
    }
    let per = items.len().div_ceil(n);
    // A part is taken once, by its thread or, if that thread could not be started, by the calling one.
    let parts: Vec<Mutex<Option<&mut [T]>>> = items.chunks_mut(per).map(|p| Mutex::new(Some(p))).collect();
    let run = |slot: &Mutex<Option<&mut [T]>>| slot.lock().ok().and_then(|mut p| p.take()).map(&f);
    std::thread::scope(|s| {
        let run = &run;
        let spawned: Vec<_> =
            parts[1..].iter().map(|slot| std::thread::Builder::new().spawn_scoped(s, move || run(slot)).ok()).collect();
        let mut out = Vec::with_capacity(parts.len());
        out.extend(run(&parts[0]));
        for (slot, task) in parts[1..].iter().zip(spawned) {
            let done = task.and_then(|h| h.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
            out.extend(done.or_else(|| run(slot)));
        }
        out
    })
}

/// Sorts `items` by `key`, of which `first` is the leading byte: the items are spread by that byte, then the
/// ranges are sorted on several threads. The order is that of `sort_unstable_by_key` up to equal keys.
pub(crate) fn sort_by_key<T: Clone + Send + Sync, K: Ord>(
    items: &mut [T],
    first: impl Fn(&T) -> u8,
    key: impl Fn(&T) -> K + Sync,
) {
    if items.len() < 1 << 16 || threads() == 1 {
        items.sort_unstable_by_key(key);
        return;
    }
    let mut starts = [0usize; 257];
    for item in items.iter() {
        starts[usize::from(first(item)) + 1] += 1;
    }
    for b in 0..256 {
        starts[b + 1] += starts[b];
    }
    let mut next = starts;
    let spread = items.to_vec();
    for item in spread {
        let b = usize::from(first(&item));
        items[next[b]] = item;
        next[b] += 1;
    }
    let mut ranges = Vec::with_capacity(256);
    let mut rest = items;
    for b in 0..256 {
        let (range, tail) = std::mem::take(&mut rest).split_at_mut(starts[b + 1] - starts[b]);
        ranges.push(range);
        rest = tail;
    }
    groups_mut(&mut ranges, 1, |part| part.iter_mut().for_each(|range| range.sort_unstable_by_key(&key)));
}

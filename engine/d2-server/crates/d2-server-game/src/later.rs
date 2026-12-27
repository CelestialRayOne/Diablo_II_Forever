//! Work done beside the game: a hero with very many items is read and written by another thread, so the frame of
//! everyone in the game does not wait for it.

use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
    thread::{self, JoinHandle},
};

/// Heroes with fewer items are read and written within the frame; that takes a few milliseconds at most.
pub const MANY_ITEMS: usize = 1000;
/// Threads that copy the items of one hero.
const COPIERS: usize = 4;

/// The result of work that another thread may still be doing.
pub struct Later<T>(State<T>);

enum State<T> {
    Done(io::Result<T>),
    Running(JoinHandle<io::Result<T>>),
}

impl<T: Send + 'static> Later<T> {
    pub fn run(work: impl FnOnce() -> io::Result<T> + Send + 'static) -> Self {
        let work = Arc::new(Mutex::new(Some(work)));
        let theirs = Arc::clone(&work);
        let take = |work: &Mutex<Option<_>>| work.lock().unwrap_or_else(PoisonError::into_inner).take();
        let started = thread::Builder::new().name("d2r-hero".into()).spawn(move || {
            let work = theirs.lock().unwrap_or_else(PoisonError::into_inner).take();
            work.map_or_else(|| Err(io::Error::other("work was taken")), |work| work())
        });
        match started {
            Ok(handle) => Self(State::Running(handle)),
            // Without a thread the hero is still saved, only not beside the game.
            Err(_) => Self(State::Done(take(&work).map_or_else(|| Err(io::Error::other("work was taken")), |work| work()))),
        }
    }
}

impl<T> Later<T> {
    pub fn done(result: io::Result<T>) -> Self {
        Self(State::Done(result))
    }

    pub fn is_ready(&self) -> bool {
        match &self.0 {
            State::Done(_) => true,
            State::Running(handle) => handle.is_finished(),
        }
    }

    pub fn wait(self) -> io::Result<T> {
        match self.0 {
            State::Done(result) => result,
            State::Running(handle) => handle.join().unwrap_or_else(|_| Err(io::Error::other("the work on a hero failed"))),
        }
    }
}

/// A copy of the items of one instant.
pub(crate) fn copy<T: Clone + Send + Sync>(items: &[T]) -> Vec<T> {
    map(items, T::clone)
}

/// The result of `work` for each item, in order. The frame waits for it, so several threads share very many.
pub(crate) fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    if items.len() < MANY_ITEMS {
        return items.iter().map(work).collect();
    }
    let work = &work;
    let (mine, rest) = items.split_at(items.len().div_ceil(COPIERS));
    thread::scope(|scope| {
        let parts: Vec<_> = rest.chunks(mine.len())
            .map(|part| (part, thread::Builder::new().spawn_scoped(scope, move || part.iter().map(work).collect::<Vec<R>>())))
            .collect();
        let mut all = Vec::with_capacity(items.len());
        all.extend(mine.iter().map(work));
        for (part, copied) in parts {
            match copied.map(|thread| thread.join()) {
                Ok(Ok(mut part)) => all.append(&mut part),
                _ => all.extend(part.iter().map(work)),
            }
        }
        all
    })
}

/// Frees very many items without the frame waiting for it.
pub(crate) fn discard<T: Send + 'static>(items: Vec<T>) {
    if items.len() >= MANY_ITEMS {
        free(items);
    }
}

/// Frees something that holds very many items.
pub fn free<T: Send + 'static>(value: T) {
    // Without a thread it is freed here.
    let _ = thread::Builder::new().spawn(move || drop(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_by_several_threads_has_every_item_in_its_place() {
        for count in [0, 1, MANY_ITEMS - 1, MANY_ITEMS, MANY_ITEMS + 1, 4 * MANY_ITEMS + 3] {
            let items: Vec<String> = (0..count).map(|i| i.to_string()).collect();
            assert_eq!(copy(&items), items);
        }
    }

    #[test]
    fn work_beside_the_game_keeps_its_result_and_its_failure() {
        let (go, wait) = std::sync::mpsc::channel();
        let work = Later::run(move || wait.recv().map(|()| 7).map_err(io::Error::other));
        assert!(!work.is_ready());
        go.send(()).unwrap();
        assert_eq!(work.wait().unwrap(), 7);
        assert!(Later::<u8>::run(|| panic!("a broken hero")).wait().is_err());
        assert!(Later::done(Ok(1)).is_ready());
    }
}

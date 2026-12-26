//! Work done beside the game: a hero with very many items is read and written by another thread, so the frame of
//! everyone in the game does not wait for it.

use std::{
    io,
    sync::{Arc, Mutex, PoisonError},
    thread::{self, JoinHandle},
};

/// Heroes with fewer items are read and written within the frame; that takes a few milliseconds at most.
pub const MANY_ITEMS: usize = 1000;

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

#[cfg(test)]
mod tests {
    use super::*;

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

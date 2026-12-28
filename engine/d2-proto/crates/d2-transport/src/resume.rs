//! A byte stream that outlives its connection, TCP or QUIC. Both ends keep what the other has not acknowledged; a new
//! connection carries on at the first byte the other end is missing, so nothing arrives twice or not at all.
//!
//! Each frame is `length u16, acknowledged u32` (little endian) and that many bytes. Length 0 only acknowledges;
//! [`END`] closes the sending side and counts as one byte. Who may bring a new connection is not decided here: the
//! caller authenticates it before [`ResumableStream::attach`].
//!
//! No thread of its own on the server side: reads and writes move the frames, so an owner that waits must keep reading.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use crate::PeerStream;

const HEAD: usize = 6;
const END: u16 = u16::MAX;
const MAX_FRAME: usize = 16 * 1024;
/// Bytes kept for the other end before a write has to wait.
const MAX_KEPT: usize = 8 * 1024 * 1024;
/// Received bytes the owner has not read yet; beyond this the socket is left alone.
const MAX_INBOX: usize = 1024 * 1024;
const ACK_BYTES: u64 = 16 * 1024;
const ACK_DELAY: Duration = Duration::from_millis(200);
const KEEPALIVE: Duration = Duration::from_secs(1);
/// A connection this quiet is replaced: both ends send at least every [`KEEPALIVE`].
pub const DEAD_AFTER: Duration = Duration::from_secs(6);
/// How long the dialling end looks for the other before it gives the stream up.
pub const SEARCH_FOR: Duration = Duration::from_secs(150);
/// The longest wait inside one lock, so that acknowledgements, redials and another thread's writes stay on time.
const SLICE: Duration = Duration::from_millis(20);
const DOWN_POLL: Duration = Duration::from_millis(5);

/// Why a dial brought no connection.
#[derive(Debug)]
pub enum DialError {
    /// Nobody answered, or the answer broke off: try again.
    Retry(io::Error),
    /// The other end no longer has the stream.
    Gone,
}

/// Opens and authenticates a new connection: takes the count of bytes received so far and returns the other end's.
pub type Dial = Arc<dyn Fn(u64) -> Result<(PeerStream, u64), DialError> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Up,
    /// Without a connection; the stream itself lives on.
    Down,
    /// Given up: nobody has the other end any more.
    Gone,
}

/// The stream's condition, readable from any thread.
#[derive(Clone)]
pub struct LinkWatch(Arc<Watch>);

struct Watch {
    start: Instant,
    heard: AtomicU64,
    state: AtomicU8,
    returns: AtomicU64,
}

impl LinkWatch {
    fn new() -> Self {
        Self(Arc::new(Watch { start: Instant::now(), heard: AtomicU64::new(0), state: AtomicU8::new(0), returns: AtomicU64::new(0) }))
    }

    fn hear(&self) {
        self.0.heard.store(self.0.start.elapsed().as_millis() as u64, Ordering::Release);
    }

    fn set(&self, state: LinkState) {
        self.0.state.store(state as u8, Ordering::Release);
    }

    pub fn state(&self) -> LinkState {
        match self.0.state.load(Ordering::Acquire) {
            0 => LinkState::Up,
            1 => LinkState::Down,
            _ => LinkState::Gone,
        }
    }

    /// How long the other end has said nothing at all.
    pub fn quiet_for(&self) -> Duration {
        self.0.start.elapsed().saturating_sub(Duration::from_millis(self.0.heard.load(Ordering::Acquire)))
    }

    /// How many times a new connection took over.
    pub fn returns(&self) -> u64 {
        self.0.returns.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Finish {
    Open,
    Wanted,
    Acknowledged,
}

struct State {
    raw: Option<PeerStream>,
    addresses: (SocketAddr, SocketAddr),
    nonblocking: bool,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    /// Bytes from offset `base` on that the other end has not acknowledged.
    kept: VecDeque<u8>,
    base: u64,
    /// The offset up to which this connection has frames.
    framed: u64,
    finish: Finish,
    /// Frame bytes the socket has not taken yet.
    out: Vec<u8>,
    out_done: usize,
    partial: Vec<u8>,
    inbox: VecDeque<u8>,
    received: u64,
    acknowledged: u64,
    ended: bool,
    last_sent: Instant,
    dial: Option<Dial>,
    dialling: Option<Receiver<Option<(PeerStream, u64)>>>,
}

struct Link {
    state: Mutex<State>,
    watch: LinkWatch,
    /// Owner handles; a [`Keeper`] is not one.
    owners: AtomicUsize,
    /// Writers that want the lock from a thread that reads without a pause.
    writers: AtomicUsize,
    /// Ends a dial nobody waits for.
    abandoned: Arc<AtomicBool>,
    /// The other end may come back for the rest after the last owner is gone.
    worth_keeping: AtomicBool,
    over_quic: bool,
}

fn temporary(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted)
}

impl State {
    fn data_end(&self) -> u64 {
        self.base + self.kept.len() as u64
    }

    fn lose(&mut self, watch: &LinkWatch) {
        if let Some(raw) = self.raw.take() {
            let _ = raw.shutdown(Shutdown::Both);
        }
        if watch.state() == LinkState::Up {
            watch.set(LinkState::Down);
        }
        self.out.clear();
        self.out_done = 0;
        self.partial.clear();
    }

    /// Forgets what the other end has. False when it claims bytes it was never sent.
    fn acknowledge(&mut self, count: u64) -> bool {
        if count > self.framed.saturating_sub(self.base) {
            return false;
        }
        let held = self.kept.len() as u64;
        self.kept.drain(..count.min(held) as usize);
        self.base += count;
        if count > held {
            self.finish = Finish::Acknowledged;
        }
        if self.kept.is_empty() && self.kept.capacity() > 64 * 1024 {
            self.kept = VecDeque::new();
        }
        true
    }

    /// The next frame this connection needs, into the empty `out`.
    fn frame(&mut self, now: Instant) -> bool {
        let unsent = self.data_end().saturating_sub(self.framed) as usize;
        let quiet = now.saturating_duration_since(self.last_sent);
        let owed = self.received - self.acknowledged;
        let (length, bytes) = if unsent > 0 {
            let bytes = unsent.min(MAX_FRAME);
            (bytes as u16, bytes)
        } else if self.finish == Finish::Wanted && self.framed == self.data_end() {
            (END, 0)
        } else if owed >= ACK_BYTES || owed > 0 && (quiet >= ACK_DELAY || self.ended) || quiet >= KEEPALIVE {
            (0, 0)
        } else {
            return false;
        };
        self.out.extend_from_slice(&length.to_le_bytes());
        self.out.extend_from_slice(&(self.received as u32).to_le_bytes());
        let at = (self.framed - self.base) as usize;
        self.out.extend(self.kept.range(at.min(self.kept.len())..at.min(self.kept.len()) + bytes));
        self.framed += if length == END { 1 } else { bytes as u64 };
        self.acknowledged = self.received;
        self.last_sent = now;
        true
    }

    fn send(&mut self, watch: &LinkWatch) {
        while let Some(raw) = &mut self.raw {
            if self.out_done == self.out.len() {
                self.out.clear();
                self.out_done = 0;
                if !self.frame(Instant::now()) {
                    return;
                }
                continue;
            }
            match raw.write(&self.out[self.out_done..]) {
                Ok(0) => return self.lose(watch),
                Ok(count) => self.out_done += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if temporary(&error) => return,
                Err(_) => return self.lose(watch),
            }
        }
    }

    /// One read from the socket, waiting at most `wait`.
    fn receive(&mut self, wait: Option<Duration>, watch: &LinkWatch) {
        if self.inbox.len() >= MAX_INBOX {
            return;
        }
        let Some(raw) = &mut self.raw else { return };
        let mut chunk = [0; 16 * 1024];
        let read = match wait {
            None => match raw {
                PeerStream::Tcp(raw) => raw.read(&mut chunk),
                raw => raw.read(&mut chunk),
            },
            Some(wait) => (|| {
                raw.set_nonblocking(false)?;
                raw.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
                let read = raw.read(&mut chunk);
                raw.set_nonblocking(true)?;
                read
            })(),
        };
        match read {
            Ok(0) => self.lose(watch),
            Ok(count) => {
                watch.hear();
                self.partial.extend_from_slice(&chunk[..count]);
                if !self.unpack() {
                    self.lose(watch);
                }
            }
            Err(error) if temporary(&error) => {}
            Err(_) => self.lose(watch),
        }
    }

    /// Takes the complete frames out of `partial`. False when they make no sense.
    fn unpack(&mut self) -> bool {
        let mut at = 0;
        while let Some(head) = self.partial.get(at..at + HEAD) {
            let length = u16::from_le_bytes([head[0], head[1]]);
            let acknowledged = u32::from_le_bytes([head[2], head[3], head[4], head[5]]);
            let bytes = if length == END { 0 } else { usize::from(length) };
            if bytes > MAX_FRAME || self.ended && length != 0 {
                return false;
            }
            let Some(data) = self.partial.get(at + HEAD..at + HEAD + bytes) else { break };
            self.inbox.extend(data);
            self.received += if length == END { 1 } else { bytes as u64 };
            self.ended |= length == END;
            at += HEAD + bytes;
            if !self.acknowledge(u64::from(acknowledged.wrapping_sub(self.base as u32))) {
                return false;
            }
        }
        self.partial.drain(..at);
        true
    }

    /// Continues over `raw`, whose other end has received `count` bytes. False when that cannot be.
    fn attach(&mut self, raw: PeerStream, count: u64, watch: &LinkWatch) -> bool {
        self.lose(watch);
        let end = self.data_end() + u64::from(self.finish == Finish::Wanted);
        if count < self.base || count > end || raw.set_nonblocking(true).is_err() {
            return false;
        }
        let _ = raw.set_nodelay(true);
        // Everything up to `count` arrived, whether or not its acknowledgement did.
        self.framed = count;
        if !self.acknowledge(count - self.base) {
            return false;
        }
        if let (Ok(local), Ok(peer)) = (raw.local_addr(), raw.peer_addr()) {
            self.addresses = (local, peer);
        }
        self.raw = Some(raw);
        // Announces the way back at once, also when there is nothing to repeat.
        self.last_sent = Instant::now() - KEEPALIVE;
        watch.hear();
        watch.set(LinkState::Up);
        self.send(watch);
        true
    }

    /// The dialling end replaces a dead connection.
    fn redial(&mut self, link: &Link) {
        let watch = &link.watch;
        let Some(dial) = self.dial.clone() else { return };
        if self.ended || watch.state() == LinkState::Gone {
            return;
        }
        if self.raw.is_some() {
            // An owner that was busy for long first looks at what has come meanwhile.
            if watch.quiet_for() >= DEAD_AFTER {
                self.receive(None, watch);
            }
            if watch.quiet_for() < DEAD_AFTER && self.raw.is_some() {
                return;
            }
            self.lose(watch);
        }
        let Some(result) = &self.dialling else {
            let (dial, received, abandoned) = (dial, self.received, Arc::clone(&link.abandoned));
            let (send, receive) = mpsc::channel();
            let started = thread::Builder::new().name("d2-redial".into()).spawn(move || {
                let _ = send.send(search(&dial, received, &abandoned));
            });
            if started.is_ok() {
                self.dialling = Some(receive);
            }
            return;
        };
        let found = match result.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(found) => found,
            Err(TryRecvError::Disconnected) => None,
        };
        self.dialling = None;
        if found.is_some_and(|(raw, count)| self.attach(raw, count, watch)) {
            watch.0.returns.fetch_add(1, Ordering::AcqRel);
        } else {
            watch.set(LinkState::Gone);
        }
    }

    fn step(&mut self, wait: Option<Duration>, link: &Link) {
        self.redial(link);
        self.send(&link.watch);
        self.receive(wait, &link.watch);
        self.send(&link.watch);
    }
}

/// Dials until somebody has the stream, says it is gone, or the time is up.
fn search(dial: &Dial, received: u64, abandoned: &AtomicBool) -> Option<(PeerStream, u64)> {
    let until = Instant::now() + SEARCH_FOR;
    let mut pause = Duration::from_millis(250);
    while !abandoned.load(Ordering::Acquire) && Instant::now() < until {
        match dial(received) {
            Ok(found) => return Some(found),
            Err(DialError::Gone) => return None,
            Err(DialError::Retry(_)) => thread::sleep(pause),
        }
        pause = (pause * 2).min(Duration::from_secs(2));
    }
    None
}

/// An owner's handle. One thread reads; clones are for writing, closing and settings.
pub struct ResumableStream {
    link: Arc<Link>,
}

/// Holds a stream for its other end without owning it: finds it a new connection, and delivers the rest after the
/// last owner is gone.
#[derive(Clone)]
pub struct Keeper {
    link: Arc<Link>,
}

impl ResumableStream {
    /// Frames `raw`, which both ends must do at the same byte. With `dial` this end replaces a dead connection.
    pub fn new(raw: impl Into<PeerStream>, dial: Option<Dial>) -> io::Result<Self> {
        let raw = raw.into();
        let over_quic = raw.is_quic();
        let addresses = (raw.local_addr()?, raw.peer_addr()?);
        raw.set_nonblocking(true)?;
        raw.set_nodelay(true)?;
        let state = State {
            raw: Some(raw),
            addresses,
            nonblocking: false,
            read_timeout: None,
            write_timeout: None,
            kept: VecDeque::new(),
            base: 0,
            framed: 0,
            finish: Finish::Open,
            out: Vec::new(),
            out_done: 0,
            partial: Vec::new(),
            inbox: VecDeque::new(),
            received: 0,
            acknowledged: 0,
            ended: false,
            last_sent: Instant::now(),
            dial,
            dialling: None,
        };
        let link = Link {
            state: Mutex::new(state),
            watch: LinkWatch::new(),
            owners: AtomicUsize::new(1),
            writers: AtomicUsize::new(0),
            abandoned: Arc::default(),
            worth_keeping: AtomicBool::new(false),
            over_quic,
        };
        Ok(Self { link: Arc::new(link) })
    }

    pub fn keeper(&self) -> Keeper {
        Keeper { link: Arc::clone(&self.link) }
    }

    pub fn watch(&self) -> LinkWatch {
        self.link.watch.clone()
    }

    /// From here on the stream has something its other end must not lose, such as a character.
    pub fn keep_for_return(&self) {
        self.link.worth_keeping.store(true, Ordering::Release);
    }

    pub(crate) fn over_quic(&self) -> bool {
        self.link.over_quic
    }

    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.link.lock().addresses.0
    }

    pub(crate) fn peer_addr(&self) -> SocketAddr {
        self.link.lock().addresses.1
    }

    pub(crate) fn read_timeout(&self) -> Option<Duration> {
        self.link.lock().read_timeout
    }

    pub(crate) fn set_read_timeout(&self, timeout: Option<Duration>) {
        self.link.lock().read_timeout = timeout;
    }

    pub(crate) fn set_write_timeout(&self, timeout: Option<Duration>) {
        self.link.lock().write_timeout = timeout;
    }

    pub(crate) fn set_nonblocking(&self, nonblocking: bool) {
        self.link.lock().nonblocking = nonblocking;
    }

    /// Ends the sending side; what is kept still goes out.
    pub(crate) fn shutdown_write(&self) {
        self.link.lock().finish(&self.link.watch);
    }

    /// Drops the connection as a broken line would.
    pub fn cut(&self) {
        self.link.lock().lose(&self.link.watch);
    }

    /// Repeats `turn` until it has a result or the owner's patience ends.
    fn wait<T>(
        &self,
        reading: bool,
        patience: impl Fn(&State) -> Option<Duration>,
        mut turn: impl FnMut(&mut State, Option<Duration>) -> Option<io::Result<T>>,
    ) -> io::Result<T> {
        let start = Instant::now();
        loop {
            let mut state = self.link.lock();
            let left = patience(&state).map(|time| time.saturating_sub(start.elapsed()));
            let wait = (!state.nonblocking).then(|| left.unwrap_or(SLICE).min(SLICE));
            if let Some(result) = turn(&mut state, wait) {
                return result;
            }
            if state.nonblocking {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            if left.is_some_and(|left| left.is_zero()) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let down = state.raw.is_none();
            drop(state);
            if down {
                thread::sleep(DOWN_POLL);
            }
            while reading && self.link.writers.load(Ordering::Acquire) != 0 {
                thread::yield_now();
            }
        }
    }

    fn fetch(&self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.wait(true, |state| state.read_timeout, |state, wait| {
            if state.inbox.is_empty() && !state.ended {
                state.step(wait, &self.link);
            }
            if !state.inbox.is_empty() {
                let count = state.inbox.read(buffer);
                if state.inbox.is_empty() && state.inbox.capacity() > 64 * 1024 {
                    state.inbox = VecDeque::new();
                }
                // The owner may be busy for long: acknowledgements and keepalives do not wait for an empty inbox.
                state.send(&self.link.watch);
                return Some(count);
            }
            if state.ended {
                return Some(Ok(0));
            }
            (self.link.watch.state() == LinkState::Gone)
                .then(|| Err(io::Error::new(io::ErrorKind::ConnectionAborted, "the other end is gone")))
        })
    }

    fn put(&self, buffer: &[u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        self.link.writers.fetch_add(1, Ordering::AcqRel);
        let written = self.wait(false, |state| state.write_timeout, |state, wait| {
            if state.finish != Finish::Open || self.link.watch.state() == LinkState::Gone {
                return Some(Err(io::ErrorKind::BrokenPipe.into()));
            }
            if state.kept.len() >= MAX_KEPT {
                state.step(wait, &self.link);
            }
            let room = MAX_KEPT.saturating_sub(state.kept.len()).min(buffer.len());
            if room == 0 {
                return None;
            }
            state.kept.extend(&buffer[..room]);
            state.send(&self.link.watch);
            Some(Ok(room))
        });
        self.link.writers.fetch_sub(1, Ordering::AcqRel);
        written
    }
}

impl State {
    fn finish(&mut self, watch: &LinkWatch) {
        if self.finish == Finish::Open {
            self.finish = Finish::Wanted;
        }
        self.send(watch);
    }
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Keeper {
    pub fn watch(&self) -> LinkWatch {
        self.link.watch.clone()
    }

    pub fn peer_addr(&self) -> SocketAddr {
        self.link.lock().addresses.1
    }

    /// Closes the old connection and returns how much arrived over it.
    pub fn detach(&self) -> u64 {
        let mut state = self.link.lock();
        state.lose(&self.link.watch);
        state.received
    }

    /// Continues over `raw`; `count` is what its other end has received. Refuses a count that cannot be.
    pub fn attach(&self, raw: impl Into<PeerStream>, count: u64) -> bool {
        let attached = self.link.lock().attach(raw.into(), count, &self.link.watch);
        if attached {
            self.link.watch.0.returns.fetch_add(1, Ordering::AcqRel);
        }
        attached
    }

    /// Bytes the other end has not acknowledged.
    pub fn kept_bytes(&self) -> usize {
        self.link.lock().kept.len()
    }

    pub fn owned(&self) -> bool {
        self.link.owners.load(Ordering::Acquire) != 0
    }

    /// Moves a stream without an owner. True once the other end has all of it, or nothing was worth keeping.
    pub fn deliver(&self) -> bool {
        let mut state = self.link.lock();
        state.inbox.clear();
        state.step(None, &self.link);
        state.finish == Finish::Acknowledged || !self.link.worth_keeping.load(Ordering::Acquire)
    }
}

impl Clone for ResumableStream {
    fn clone(&self) -> Self {
        self.link.owners.fetch_add(1, Ordering::AcqRel);
        Self { link: Arc::clone(&self.link) }
    }
}

impl Drop for ResumableStream {
    fn drop(&mut self) {
        if self.link.owners.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.link.abandoned.store(true, Ordering::Release);
            let mut state = self.link.lock();
            state.dial = None;
            state.finish(&self.link.watch);
        }
    }
}

impl fmt::Debug for ResumableStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResumableStream").field("state", &self.link.watch.state()).finish_non_exhaustive()
    }
}

impl Read for ResumableStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.fetch(buffer)
    }
}

impl Write for ResumableStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.put(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.link.lock().send(&self.link.watch);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex as StdMutex;

    use super::*;

    fn pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (near, listener.accept().unwrap().0)
    }

    /// A client whose dial goes straight to the server's keeper.
    fn linked() -> (ResumableStream, ResumableStream) {
        let (near, far) = pair();
        let server = ResumableStream::new(far, None).unwrap();
        let keeper = server.keeper();
        let dial: Dial = Arc::new(move |received| {
            let (near, far) = pair();
            let theirs = keeper.detach();
            if keeper.attach(far, received) { Ok((near.into(), theirs)) } else { Err(DialError::Gone) }
        });
        let client = ResumableStream::new(near, Some(dial)).unwrap();
        for stream in [&client, &server] {
            stream.set_read_timeout(Some(Duration::from_millis(20)));
            stream.set_write_timeout(Some(Duration::from_secs(5)));
        }
        (client, server)
    }

    fn numbers(count: u32) -> Vec<u8> {
        (0..count).flat_map(u32::to_le_bytes).collect()
    }

    #[test]
    fn a_waiting_reader_lets_others_write() {
        let (client, mut server) = linked();
        client.set_read_timeout(None);
        let mut reader = client.clone();
        let reading = thread::spawn(move || reader.read(&mut [0; 8]));
        let mut writer = client;
        let start = Instant::now();
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(2));
            writer.write_all(b"x").unwrap();
        }
        assert!(start.elapsed() < Duration::from_secs(2), "{:?}", start.elapsed());
        server.write_all(b"end").unwrap();
        assert_eq!(reading.join().unwrap().unwrap(), 3);
    }

    #[test]
    fn every_byte_arrives_once_over_a_line_that_keeps_breaking() {
        let (client, server) = linked();
        let sent = numbers(300_000);
        let (up, down) = (sent.clone(), sent.clone());
        let cutter = client.clone();
        let running = Arc::new(AtomicBool::new(true));
        let cuts = {
            let running = Arc::clone(&running);
            thread::spawn(move || {
                let mut cuts = 0;
                while running.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(15));
                    cutter.cut();
                    cuts += 1;
                }
                cuts
            })
        };
        // Both directions at once, in pieces of odd sizes; each side also moves the other's bytes.
        let run = |mut stream: ResumableStream, data: Vec<u8>| {
            thread::spawn(move || {
                let (mut got, mut at) = (Vec::new(), 0);
                let mut buffer = [0; 4093];
                while got.len() < data.len() || at < data.len() {
                    if at < data.len() {
                        at += stream.write(&data[at..data.len().min(at + 4999)]).unwrap();
                        thread::sleep(Duration::from_micros(300));
                    }
                    match stream.read(&mut buffer) {
                        Ok(count) => got.extend_from_slice(&buffer[..count]),
                        Err(error) => assert!(temporary(&error), "{error}"),
                    }
                }
                (stream, got)
            })
        };
        let far = run(server, down);
        let near = run(client, up);
        let (_client, near) = near.join().unwrap();
        let (_server, far) = far.join().unwrap();
        running.store(false, Ordering::Relaxed);
        assert!(cuts.join().unwrap() > 5);
        assert!(near == sent && far == sent);
    }

    #[test]
    fn the_rest_is_delivered_after_the_owner_left() {
        let (mut client, mut server) = linked();
        server.keep_for_return();
        client.cut();
        server.write_all(b"your save").unwrap();
        let keeper = server.keeper();
        drop(server);
        assert!(!keeper.owned() && !keeper.deliver());
        let keep = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(5);
            while !keeper.deliver() {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(1));
            }
        });
        client.set_read_timeout(Some(Duration::from_secs(5)));
        let mut got = Vec::new();
        client.read_to_end(&mut got).unwrap();
        assert_eq!(got, b"your save");
        keep.join().unwrap();
    }

    #[test]
    fn a_stream_nobody_has_any_more_ends_with_an_error() {
        let (near, _far) = pair();
        let asked = Arc::new(StdMutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let dial: Dial = Arc::new(move |received| {
            log.lock().unwrap().push(received);
            Err(DialError::Gone)
        });
        let mut client = ResumableStream::new(near, Some(dial)).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5)));
        client.cut();
        assert_eq!(client.watch().state(), LinkState::Down);
        assert_eq!(client.read(&mut [0; 8]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(client.watch().state(), LinkState::Gone);
        assert_eq!(client.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(*asked.lock().unwrap(), [0]);
    }

    #[test]
    fn a_count_the_other_end_cannot_have_is_refused() {
        let (_client, mut server) = linked();
        server.write_all(b"four").unwrap();
        let keeper = server.keeper();
        let (_near, far) = pair();
        keeper.detach();
        assert!(!keeper.attach(far, 5));
        let (_near, far) = pair();
        assert!(keeper.attach(far, 4));
    }

    #[test]
    fn a_silent_line_is_replaced_and_a_quiet_one_is_kept_alive() {
        let (mut client, mut server) = linked();
        let alive = thread::spawn(move || {
            let until = Instant::now() + DEAD_AFTER + Duration::from_secs(1);
            while Instant::now() < until {
                let _ = server.read(&mut [0; 8]);
            }
            server
        });
        let until = Instant::now() + DEAD_AFTER + Duration::from_millis(500);
        while Instant::now() < until {
            assert!(temporary(&client.read(&mut [0; 8]).unwrap_err()));
        }
        assert_eq!(client.watch().returns(), 0);
        let mut server = alive.join().unwrap();
        // Now the server hangs: nothing is said, and the client brings a new connection.
        let until = Instant::now() + DEAD_AFTER * 2;
        while client.watch().returns() == 0 {
            assert!(Instant::now() < until);
            let _ = client.read(&mut [0; 8]);
        }
        server.write_all(b"back").unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5)));
        let mut got = [0; 4];
        client.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"back");
    }
}

//! The public list of hosted games, and the helper that tells a host whether its game can be reached from outside.
//! It runs on its own (`d2-gateway game-list`) and shares nothing with the realm. Every sender is a stranger: a
//! question has a size and a time, an address has a budget, a game that is not renewed leaves, and this service
//! only ever connects back to the address that asked.
use std::{
    collections::HashMap,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

use d2_mod::game_list::{self as wire, Answer, Ask, Filter, Game, Listed, Reach, Ticket};
use d2_transport::udp::canonical_ip;
use subtle::ConstantTimeEq;

use crate::host::StopHandle;

const TICK: Duration = Duration::from_millis(20);
const ASK_TIME: Duration = Duration::from_secs(5);
const ANSWER_TIME: Duration = Duration::from_secs(10);
const TRY_TIME: Duration = Duration::from_secs(3);
/// A listed game is tried again after this long.
const TRUST: Duration = Duration::from_secs(600);
/// Ports below belong to the services of a computer, not to games.
const FIRST_PORT: u16 = 1024;

/// What one address and all together may use.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub connections: usize,
    pub connections_each: usize,
    pub games: usize,
    pub games_each: usize,
    /// Questions and attempts to reach the asker, each at once and per minute.
    pub asks: u16,
    pub tries: u16,
    /// Addresses remembered.
    pub peers: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { connections: 128, connections_each: 6, games: 20_000, games_each: 8, asks: 40, tries: 8, peers: 100_000 }
    }
}

struct Entry {
    address: SocketAddrV4,
    game: Game,
    key: String,
    since: Instant,
    seen: Instant,
    reached: Instant,
}

/// Refills to its size within a minute.
struct Budget {
    left: f32,
    at: Instant,
}

impl Budget {
    fn take(&mut self, size: u16, now: Instant) -> bool {
        let size = f32::from(size);
        self.left = size.min(self.left + now.saturating_duration_since(self.at).as_secs_f32() / 60. * size);
        self.at = now;
        let enough = self.left >= 1.;
        if enough {
            self.left -= 1.;
        }
        enough
    }
}

struct Peer {
    asks: Budget,
    tries: Budget,
    open: usize,
}

struct Board {
    limits: Limits,
    games: HashMap<u64, Entry>,
    peers: HashMap<IpAddr, Peer>,
    open: usize,
    next: u64,
}

/// One budget for the whole network an IPv6 customer gets.
fn owner(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(ip) => Ipv6Addr::from_bits(ip.to_bits() & !(u128::from(u64::MAX))).into(),
        ip => ip,
    }
}

impl Board {
    fn new(limits: Limits) -> Self {
        Self { limits, games: HashMap::new(), peers: HashMap::new(), open: 0, next: 1 }
    }

    fn admit(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.open >= self.limits.connections || (self.peers.len() >= self.limits.peers && !self.peers.contains_key(&owner(ip))) {
            return false;
        }
        let full = |size: u16| Budget { left: size.into(), at: now };
        let (asks, tries) = (self.limits.asks, self.limits.tries);
        let peer = self.peers.entry(owner(ip)).or_insert_with(|| Peer { asks: full(asks), tries: full(tries), open: 0 });
        if peer.open >= self.limits.connections_each || !peer.asks.take(asks, now) {
            return false;
        }
        peer.open += 1;
        self.open += 1;
        true
    }

    fn leave(&mut self, ip: IpAddr) {
        self.open -= 1;
        if let Some(peer) = self.peers.get_mut(&owner(ip)) {
            peer.open -= 1;
        }
    }

    fn may_try(&mut self, ip: Ipv4Addr, now: Instant) -> bool {
        let size = self.limits.tries;
        self.peers.get_mut(&IpAddr::V4(ip)).is_some_and(|peer| peer.tries.take(size, now))
    }

    fn tidy(&mut self, now: Instant) {
        let age = |at: Instant| now.saturating_duration_since(at);
        self.games.retain(|_, game| age(game.seen) < Duration::from_secs(wire::EXPIRY_S));
        // A budget is full again after a minute.
        self.peers.retain(|_, peer| peer.open > 0 || age(peer.asks.at.max(peer.tries.at)) < Duration::from_secs(60));
    }

    /// The game this ticket stands for, offered from the same address.
    fn held(&mut self, ticket: &Ticket, ip: Ipv4Addr) -> Option<&mut Entry> {
        self.games.get_mut(&ticket.id).filter(|e| *e.address.ip() == ip && bool::from(e.key.as_bytes().ct_eq(ticket.key.as_bytes())))
    }

    fn list(&self, filter: Filter, now: Instant) -> Answer {
        let filter = filter.checked();
        let mut fitting: Vec<_> = self.games.values().filter(|e| filter.fits(&e.game)).collect();
        let total = fitting.len() as u32;
        // The newest first; a cut list keeps them.
        fitting.sort_unstable_by_key(|e| std::cmp::Reverse((e.since, e.address)));
        fitting.truncate(wire::LIST_MAX);
        let minutes = |e: &Entry| (now.saturating_duration_since(e.since).as_secs() / 60) as u32;
        let games = fitting.into_iter().map(|e| Listed { address: e.address, minutes: minutes(e), game: e.game.clone() }).collect();
        Answer::Games { games, total }
    }

    fn add(&mut self, address: SocketAddrV4, game: Game, key: String, now: Instant) -> Result<Ticket, &'static str> {
        // The same host again, for example after a crash: the old line goes.
        self.games.retain(|_, e| e.address != address);
        if self.games.len() >= self.limits.games {
            return Err("the list is full");
        }
        if self.games.values().filter(|e| e.address.ip() == address.ip()).count() >= self.limits.games_each {
            return Err("your address already lists as many games as it may");
        }
        let id = self.next;
        self.next += 1;
        self.games.insert(id, Entry { address, game, key: key.clone(), since: now, seen: now, reached: now });
        Ok(Ticket { id, key })
    }
}

fn locked(board: &Mutex<Board>) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn attempt(address: SocketAddrV4) -> Reach {
    match TcpStream::connect_timeout(&address.into(), TRY_TIME) {
        Ok(_) => Reach::Reached,
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Reach::Refused,
        Err(_) => Reach::Silent,
    }
}

fn refused(why: impl Into<String>) -> Answer {
    Answer::Refused { why: why.into() }
}

fn answer(board: &Mutex<Board>, from: IpAddr, ask: Ask) -> Answer {
    let now = Instant::now();
    let (ask, port) = match ask {
        Ask::List { filter } => return locked(board).list(filter, now),
        Ask::Withdraw { ticket } => {
            let IpAddr::V4(ip) = from else { return refused("unknown game") };
            let mut board = locked(board);
            return match board.held(&ticket, ip) {
                Some(_) => {
                    board.games.remove(&ticket.id);
                    Answer::Withdrawn
                }
                None => refused("unknown game"),
            };
        }
        Ask::Reach { port } | Ask::Offer { port, .. } => (ask, port),
    };
    let IpAddr::V4(ip) = from else { return refused("games need an IPv4 address, and you came with IPv6") };
    if port < FIRST_PORT {
        return refused(format!("the port must be {FIRST_PORT} or above"));
    }
    let address = SocketAddrV4::new(ip, port);
    let offer = match ask {
        Ask::Offer { game, ticket, .. } => match game.checked() {
            Ok(game) => Some((game, ticket)),
            Err(why) => return refused(why),
        },
        _ => None,
    };
    if let Some((game, Some(ticket))) = &offer
        && let Some(entry) = locked(board).held(ticket, ip)
        && entry.address == address
        && now.saturating_duration_since(entry.reached) < TRUST
    {
        entry.game = game.clone();
        entry.seen = now;
        return Answer::Offered { ticket: ticket.clone(), address };
    }
    if !locked(board).may_try(ip, now) {
        return refused("too many attempts, wait a minute");
    }
    let reach = attempt(address);
    let Some((game, ticket)) = offer else { return Answer::Reach { reach, address } };
    if reach != Reach::Reached {
        return refused(format!("the game cannot be reached at {address}"));
    }
    let mut board = locked(board);
    let now = Instant::now();
    if let Some(ticket) = ticket
        && let Some(entry) = board.held(&ticket, ip).filter(|e| e.address == address)
    {
        (entry.game, entry.seen, entry.reached) = (game, now, now);
        return Answer::Offered { ticket, address };
    }
    let mut key = [0; 16];
    if getrandom::fill(&mut key).is_err() {
        return refused("the list has no random numbers");
    }
    let key = key.iter().map(|b| format!("{b:02x}")).collect();
    match board.add(address, game, key, now) {
        Ok(ticket) => Answer::Offered { ticket, address },
        Err(why) => refused(why),
    }
}

fn talk(board: &Mutex<Board>, mut stream: TcpStream, from: IpAddr) -> io::Result<()> {
    let started = Instant::now();
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(ASK_TIME))?;
    stream.set_write_timeout(Some(ANSWER_TIME))?;
    let line = wire::read_line(&mut stream, wire::ASK_MAX, || started.elapsed() < ASK_TIME)?;
    let answer = match serde_json::from_str(&line) {
        Ok(ask) => answer(board, from, ask),
        Err(_) => refused("this list does not understand the question"),
    };
    let mut line = serde_json::to_vec(&answer)?;
    line.push(b'\n');
    // One slow reader must not keep a worker for long.
    let until = Instant::now() + ANSWER_TIME;
    for part in line.chunks(64 << 10) {
        if Instant::now() > until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.write_all(part)?;
    }
    Ok(())
}

/// Answers until `stop`.
pub fn serve(listener: TcpListener, limits: Limits, stop: &StopHandle) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let board = Arc::new(Mutex::new(Board::new(limits)));
    let mut tidied = Instant::now();
    while !stop.is_requested() {
        if tidied.elapsed() > Duration::from_secs(5) {
            tidied = Instant::now();
            locked(&board).tidy(tidied);
        }
        let (stream, from) = match listener.accept() {
            Ok(one) => one,
            // Also a peer that left at once.
            Err(_) => {
                thread::sleep(TICK);
                continue;
            }
        };
        let from = canonical_ip(from.ip());
        if !locked(&board).admit(from, Instant::now()) {
            continue;
        }
        let shared = Arc::clone(&board);
        let work = move || {
            struct Leave(Arc<Mutex<Board>>, IpAddr);
            impl Drop for Leave {
                fn drop(&mut self) {
                    locked(&self.0).leave(self.1);
                }
            }
            let place = Leave(shared, from);
            let _ = talk(&place.0, stream, from);
        };
        if thread::Builder::new().name("game-list".into()).spawn(work).is_err() {
            thread::sleep(TICK);
        }
    }
    Ok(())
}

/// The options of `d2-gateway game-list`: where it listens.
pub fn bind_address(mut args: impl Iterator<Item = std::ffi::OsString>) -> Result<SocketAddr, String> {
    let mut bind = None;
    while let Some(arg) = args.next() {
        let value = args.next().and_then(|v| v.into_string().ok());
        match (arg.to_str(), value) {
            (Some("--bind"), Some(value)) if bind.is_none() => {
                bind = Some(value.parse().map_err(|_| format!("--bind needs ADDR:PORT, not {value}"))?);
            }
            _ => return Err("usage: d2-gateway game-list [--bind ADDR:PORT]".into()),
        }
    }
    Ok(bind.unwrap_or_else(|| SocketAddrV4::new(Ipv4Addr::LOCALHOST, wire::DEFAULT_PORT).into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A running list on this computer, stopped at the end of the test.
    struct Running(SocketAddr, StopHandle, Option<thread::JoinHandle<io::Result<()>>>);

    impl Running {
        fn new(limits: Limits) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let (address, stop) = (listener.local_addr().unwrap(), StopHandle::default());
            let handle = stop.clone();
            Self(address, stop, Some(thread::spawn(move || serve(listener, limits, &handle))))
        }

        fn line(&self, line: &str) -> io::Result<Answer> {
            let mut stream = TcpStream::connect(self.0)?;
            stream.write_all(line.as_bytes())?;
            let text = wire::read_line(&mut stream, wire::ANSWER_MAX, || true)?;
            Ok(serde_json::from_str(&text)?)
        }

        fn ask(&self, ask: &Ask) -> Answer {
            self.line(&(serde_json::to_string(ask).unwrap() + "\n")).unwrap()
        }

        fn listed(&self) -> Vec<Listed> {
            let Answer::Games { games, .. } = self.ask(&Ask::List { filter: Filter::default() }) else { panic!() };
            games
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            self.1.request_stop();
            self.2.take().unwrap().join().unwrap().unwrap();
        }
    }

    fn game(host: &str) -> Game {
        Game { host: host.into(), seats: 8, players: 1, ..Game::default() }
    }

    fn many() -> Limits {
        Limits { asks: 1000, tries: 1000, ..Limits::default() }
    }

    #[test]
    fn a_reachable_game_is_listed_renewed_and_withdrawn() {
        let list = Running::new(many());
        let host = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = host.local_addr().unwrap().port();
        assert_eq!(list.ask(&Ask::Reach { port }), Answer::Reach { reach: Reach::Reached, address: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port) });
        let Answer::Offered { ticket, address } = list.ask(&Ask::Offer { port, game: game("Aria"), ticket: None }) else { panic!() };
        assert_eq!(address.port(), port);
        let full = Game { players: 8, ..game("Aria") };
        assert!(matches!(list.ask(&Ask::Offer { port, game: full.clone(), ticket: Some(ticket.clone()) }), Answer::Offered { ticket: t, .. } if t == ticket));
        assert_eq!(list.listed(), [Listed { address, minutes: 0, game: full }]);
        // Somebody else's key removes nothing.
        let forged = Ticket { key: "0".repeat(32), ..ticket.clone() };
        assert!(matches!(list.ask(&Ask::Withdraw { ticket: forged }), Answer::Refused { .. }));
        assert_eq!(list.listed().len(), 1);
        assert_eq!(list.ask(&Ask::Withdraw { ticket }), Answer::Withdrawn);
        assert!(list.listed().is_empty());
    }

    #[test]
    fn a_game_nobody_can_reach_is_not_listed() {
        let list = Running::new(many());
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        // Windows tries a closed port for a while, so the answer may also be silence.
        assert!(matches!(list.ask(&Ask::Reach { port }), Answer::Reach { reach: Reach::Refused | Reach::Silent, .. }));
        assert!(matches!(list.ask(&Ask::Offer { port, game: game("Aria"), ticket: None }), Answer::Refused { .. }));
        assert!(matches!(list.ask(&Ask::Reach { port: 80 }), Answer::Refused { .. }));
        assert!(list.listed().is_empty());
    }

    #[test]
    fn nonsense_long_lines_and_floods_change_nothing() {
        let list = Running::new(Limits { asks: 12, ..Limits::default() });
        for line in ["hello\n", "{}\n", "{\"ask\":\"offer\",\"port\":70000}\n", "{\"ask\":\"offer\",\"port\":4000,\"game\":{\"seats\":-1},\"ticket\":null}\n"] {
            assert!(matches!(list.line(line), Ok(Answer::Refused { .. })), "{line}");
        }
        assert!(list.line(&"x".repeat(wire::ASK_MAX * 2)).is_err());
        let answered = (0..30).filter(|_| list.line("{\"ask\":\"list\",\"filter\":{}}\n").is_ok()).count();
        assert!((1..=12).contains(&answered), "{answered}");
    }

    #[test]
    fn budgets_seats_and_expiry_hold() {
        let start = Instant::now();
        let mut board = Board::new(Limits { connections: 3, connections_each: 2, games: 5, games_each: 2, asks: 4, tries: 1, peers: 3 });
        let ip = |n| Ipv4Addr::new(192, 0, 2, n);
        assert!(board.admit(ip(1).into(), start) && board.admit(ip(1).into(), start));
        assert!(!board.admit(ip(1).into(), start), "two connections each");
        assert!(board.admit(ip(2).into(), start) && !board.admit(ip(3).into(), start), "three in all");
        board.leave(ip(1).into());
        assert!(board.may_try(ip(1), start) && !board.may_try(ip(1), start));
        assert!(board.may_try(ip(1), start + Duration::from_secs(61)));
        // One IPv6 customer has one budget.
        let v6 = |n: u128| IpAddr::V6(Ipv6Addr::from_bits((0x2001_0db8 << 96) + n));
        assert_eq!(owner(v6(1)), owner(v6(2)));
        let mut add = |n, port| board.add(SocketAddrV4::new(ip(n), port), game("Aria"), "k".into(), start);
        assert!(add(1, 4000).is_ok() && add(1, 4001).is_ok() && add(1, 4000).is_ok(), "the same address takes its old place");
        assert!(add(1, 4002).is_err(), "two games each");
        assert!(add(2, 4000).is_ok() && add(2, 4001).is_ok() && add(3, 4000).is_ok() && add(3, 4001).is_err(), "five in all");
        board.tidy(start + Duration::from_secs(wire::EXPIRY_S - 1));
        assert_eq!(board.games.len(), 5);
        board.tidy(start + Duration::from_secs(wire::EXPIRY_S));
        assert!(board.games.is_empty());
        assert_eq!(board.peers.len(), 2, "those with an open connection stay");
    }

    #[test]
    fn a_full_list_fits_one_answer() {
        let mut board = Board::new(Limits { games_each: 2, ..Limits::default() });
        let text = |n: usize| "\"".repeat(n);
        let widest = Game { host: text(24), description: text(60), mod_name: text(40), version: text(24), ..game("x") };
        for n in 0..wire::LIST_MAX as u32 + 5 {
            board.add(SocketAddrV4::new(Ipv4Addr::from_bits(0x0100_0000 + n), 40_000), widest.clone(), "k".into(), Instant::now()).unwrap();
        }
        let answer = board.list(Filter::default(), Instant::now());
        assert!(matches!(&answer, Answer::Games { games, total } if games.len() == wire::LIST_MAX && *total as usize == wire::LIST_MAX + 5));
        assert!(serde_json::to_vec(&answer).unwrap().len() < wire::ANSWER_MAX);
    }

    #[test]
    fn the_list_listens_on_this_computer_unless_told() {
        let parse = |args: &[&str]| bind_address(args.iter().map(std::ffi::OsString::from));
        assert_eq!(parse(&[]).unwrap(), "127.0.0.1:6114".parse().unwrap());
        assert_eq!(parse(&["--bind", "0.0.0.0:7000"]).unwrap(), "0.0.0.0:7000".parse().unwrap());
        assert!(parse(&["--bind"]).is_err() && parse(&["--bind", "x"]).is_err() && parse(&["--other", "1"]).is_err());
    }
}

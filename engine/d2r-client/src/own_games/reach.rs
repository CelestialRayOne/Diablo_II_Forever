//! Whether players can reach the game this client hosts, and what is in the way: the game itself, the firewall of this
//! computer, the router or the provider. This computer and the router are asked directly. Whether a call from outside
//! really arrives only somebody outside can tell; the game list of the player does that when they named one. Without it
//! the answer stays "unknown", and says so.
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use d2_mod::game_list::{Answer, Ask, Game, REPEAT_S, Reach, Ticket};
use d2r_ui::party_reach::{Colour, Light};

use super::firewall::{self, Firewall};
use super::{game_list, router};
use crate::notices::{Level, tell};

/// How long the router may take before the game is judged without it.
const ROUTER_TIME: Duration = Duration::from_secs(30);
/// A game known to be reachable is tried again after this long.
const TRUST: Duration = Duration::from_secs(600);

/// The router's part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Router {
    /// The player does not want the router asked.
    NotAsked,
    Closed(String),
    /// Players call this address.
    Open(SocketAddrV4),
}

/// Everything known about the way to the game.
#[derive(Clone, Debug)]
struct Facts {
    port: u16,
    /// The game answers on this computer.
    runs: bool,
    firewall: Firewall,
    router: Router,
    /// What somebody outside saw. None: nobody was asked.
    outside: Option<Result<(Reach, SocketAddrV4), String>>,
}

fn red(text: String) -> Light {
    Light { colour: Colour::Red, text }
}

fn judge(facts: &Facts) -> Light {
    let Facts { port, runs, firewall, router, outside } = facts;
    if !runs {
        return red(format!("Program: the game does not answer on port {port} of this computer."));
    }
    let held = format!("Firewall: Windows holds back players on port {port}. Allow the game server in the settings of the firewall.");
    let behind = |ip: &Ipv4Addr| format!("Router: {ip} is not an address of the internet, so a second router or your provider is in front. Players outside cannot call it.");
    let (reached, unsure) = match outside {
        Some(Ok((Reach::Reached, at))) if router::reachable(*at.ip()) => {
            return Light { colour: Colour::Green, text: format!("Players on the internet reach your game at {at}.") };
        }
        // Somebody in the same network cannot speak for the internet.
        Some(Ok((reach, at))) if !router::reachable(*at.ip()) => {
            let seen = if *reach == Reach::Reached { "reached" } else { "did not reach" };
            (None, format!("The game list is in your own network and {seen} the game."))
        }
        Some(Ok((reach, at))) => (Some((*reach, *at)), String::new()),
        Some(Err(why)) => (None, why.clone()),
        None => (None, "Nobody outside has tried it.".to_owned()),
    };
    match (firewall, router, reached) {
        (Firewall::Held, ..) => red(held),
        (_, Router::Open(at), _) if !router::reachable(*at.ip()) => red(behind(at.ip())),
        (Firewall::Only(kind), _, Some(_)) => red(format!("Firewall: Windows lets players in only in {} networks. Check which kind yours is.", kind.to_lowercase())),
        (_, Router::Open(at), Some((_, seen))) if at.ip() != seen.ip() => {
            red(format!("Router: it speaks for {}, but you go out as {}. A second router, your provider or a VPN is in between.", at.ip(), seen.ip()))
        }
        (_, Router::Open(at), Some(_)) => red(format!("Port: this computer and the router let players in, but nothing arrives at {at}. Another firewall or your provider holds it back.")),
        (_, Router::Closed(why), Some(_)) => red(format!("Router: it does not pass port {port} on. Forward TCP port {port} to this computer in its settings. ({why})")),
        (_, Router::NotAsked, Some(_)) => red(format!("Router: it does not pass port {port} on. Forward TCP port {port} to this computer, or let the game ask the router on the Extras page.")),
        (firewall, router, None) => {
            let firewall = match firewall {
                Firewall::Open => "The firewall lets players in",
                Firewall::Only("Private") => "The firewall lets players in only in private networks",
                Firewall::Only(_) => "The firewall lets players in only in public networks",
                _ => "The firewall could not be read",
            };
            let router = match router {
                Router::Open(at) => format!("the router opened {at}"),
                Router::Closed(_) => format!("the router did not open port {port}"),
                Router::NotAsked => "the router was not asked".to_owned(),
            };
            Light { colour: Colour::Grey, text: format!("Unknown whether players outside can join. {unsure} {firewall}, {router}.") }
        }
    }
}

/// The state of the open game, for the screen. None: no public game.
static LIGHT: Mutex<Option<Light>> = Mutex::new(None);
/// How many players are in the open game.
static PLAYERS: AtomicU8 = AtomicU8::new(0);

fn shown() -> MutexGuard<'static, Option<Light>> {
    LIGHT.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn light() -> Option<Light> {
    shown().clone()
}

pub fn set_players(count: usize) {
    PLAYERS.store(count.try_into().unwrap_or(u8::MAX), Ordering::Relaxed);
}

/// What the watch needs to know about the game.
pub struct Hosted {
    pub port: u16,
    /// The program that answers the players.
    pub program: PathBuf,
    /// Whether the router's answer comes through the channel of [`Watch::start`].
    pub asks_router: bool,
    /// The address of the game list, if the player named one.
    pub list: Option<String>,
    /// What the list shows. None: the game is not listed.
    pub game: Option<Game>,
}

/// Looks after the way into one public game while it runs. Dropping it takes the game off the list.
pub struct Watch {
    stop: Option<mpsc::Sender<()>>,
    done: mpsc::Receiver<()>,
}

impl Watch {
    pub fn start(hosted: Hosted, router: mpsc::Receiver<Router>) -> Option<Self> {
        let (stop, stopped) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let run = move || {
            let _finished = finished;
            watch(&hosted, &router, &stopped);
            *shown() = None;
        };
        *shown() = Some(Light { colour: Colour::Amber, text: "Looking whether players can reach your game.".into() });
        std::thread::Builder::new().name("own-games-reach".into()).spawn(run).ok()?;
        Some(Self { stop: Some(stop), done })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop = None;
        let _ = self.done.recv_timeout(Duration::from_secs(5));
    }
}

fn watch(hosted: &Hosted, answers: &mpsc::Receiver<Router>, stopped: &mpsc::Receiver<()>) {
    // The router thread ends without an answer when the game closes at once.
    let router = if hosted.asks_router {
        answers.recv_timeout(ROUTER_TIME).unwrap_or_else(|_| Router::Closed("no answer".into()))
    } else {
        Router::NotAsked
    };
    let port = if let Router::Open(at) = &router { at.port() } else { hosted.port };
    let mut listing = Listing { ticket: None, failed: false };
    let mut looked: Option<Instant> = None;
    let mut told = None;
    loop {
        let green = shown().as_ref().is_some_and(|l| l.colour == Colour::Green);
        if looked.is_none_or(|at| !green || at.elapsed() >= TRUST) {
            looked = Some(Instant::now());
            let outside = hosted.list.as_ref().map(|server| match game_list::ask(server, &Ask::Reach { port })? {
                Answer::Reach { reach, address } => Ok((reach, address)),
                _ => Err("The game list gave another answer than asked for.".to_owned()),
            });
            let runs = TcpStream::connect_timeout(&SocketAddrV4::new(Ipv4Addr::LOCALHOST, hosted.port).into(), Duration::from_secs(2)).is_ok();
            let light = judge(&Facts { port: hosted.port, runs, firewall: firewall::of(&hosted.program, hosted.port), router: router.clone(), outside });
            if told.replace(light.text.clone()).as_ref() != Some(&light.text) {
                tell(if light.colour == Colour::Red { Level::Warning } else { Level::Info }, light.text.clone());
            }
            *shown() = Some(light);
        }
        if let (Some(server), Some(game)) = (&hosted.list, &hosted.game) {
            listing.offer(server, port, game);
        }
        if stopped.recv_timeout(Duration::from_secs(REPEAT_S)) != Err(mpsc::RecvTimeoutError::Timeout) {
            break;
        }
    }
    if let (Some(server), Some(ticket)) = (&hosted.list, listing.ticket) {
        let _ = game_list::ask(server, &Ask::Withdraw { ticket });
    }
}

/// The game's place in the list.
struct Listing {
    ticket: Option<Ticket>,
    failed: bool,
}

impl Listing {
    fn offer(&mut self, server: &str, port: u16, game: &Game) {
        let game = Game { players: PLAYERS.load(Ordering::Relaxed).clamp(1, game.seats.max(1)), ..game.clone() };
        match game_list::ask(server, &Ask::Offer { port, game, ticket: self.ticket.clone() }) {
            Ok(Answer::Offered { ticket, address }) => {
                if self.ticket.is_none() {
                    tell(Level::Info, format!("Your game is in the public list. Everyone who reads it sees the address {address}."));
                }
                (self.ticket, self.failed) = (Some(ticket), false);
            }
            other => {
                let why = other.err().unwrap_or_else(|| "The game list gave another answer than asked for.".into());
                if !std::mem::replace(&mut self.failed, true) {
                    tell(Level::Warning, format!("Your game is not in the public list. {why}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { port: 4000, runs: true, firewall: Firewall::Open, router: Router::Open("8.8.4.4:4000".parse().unwrap()), outside: None }
    }

    #[test]
    fn each_cause_is_named_and_a_guess_is_called_unknown() {
        let seen = |reach, at: &str| Some(Ok((reach, at.parse().unwrap())));
        let silent = || seen(Reach::Silent, "8.8.4.4:4000");
        let cases = [
            (Facts { runs: false, outside: silent(), ..facts() }, Colour::Red, "Program:"),
            (Facts { outside: seen(Reach::Reached, "8.8.4.4:4000"), ..facts() }, Colour::Green, "Players on the internet"),
            (Facts { firewall: Firewall::Held, outside: silent(), ..facts() }, Colour::Red, "Firewall:"),
            (Facts { firewall: Firewall::Held, ..facts() }, Colour::Red, "Firewall:"),
            (Facts { firewall: Firewall::Only("Private"), outside: silent(), ..facts() }, Colour::Red, "Firewall:"),
            (Facts { router: Router::Open("100.70.1.1:4000".parse().unwrap()), ..facts() }, Colour::Red, "Router: 100.70.1.1"),
            (Facts { outside: seen(Reach::Refused, "1.1.1.1:4000"), ..facts() }, Colour::Red, "Router: it speaks for 8.8.4.4"),
            (Facts { router: Router::Closed("off".into()), outside: silent(), ..facts() }, Colour::Red, "Router: it does not pass"),
            (Facts { router: Router::NotAsked, outside: silent(), ..facts() }, Colour::Red, "Router: it does not pass"),
            (Facts { outside: silent(), ..facts() }, Colour::Red, "Port:"),
            (facts(), Colour::Grey, "Unknown"),
            (Facts { outside: Some(Err("no answer".into())), ..facts() }, Colour::Grey, "Unknown"),
            (Facts { outside: seen(Reach::Reached, "127.0.0.1:4000"), ..facts() }, Colour::Grey, "Unknown"),
        ];
        for (facts, colour, start) in cases {
            let light = judge(&facts);
            assert!(light.colour == colour && light.text.starts_with(start), "{facts:?}: {light:?}");
        }
    }

    /// The whole way: the helper is asked, the game is offered, and it leaves the list with the game.
    #[test]
    fn a_public_game_is_offered_and_withdrawn() {
        let game = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = game.local_addr().unwrap().port();
        let (server, asked) = game_list::tests::list_of(vec![
            format!(r#"{{"answer":"reach","reach":"reached","address":"127.0.0.1:{port}"}}"#),
            format!(r#"{{"answer":"offered","ticket":{{"id":7,"key":"k"}},"address":"127.0.0.1:{port}"}}"#),
            r#"{"answer":"withdrawn"}"#.into(),
        ]);
        let hosted = Hosted {
            port, program: "none.exe".into(), asks_router: false, list: Some(server),
            game: Some(Game { host: "Aria".into(), seats: 8, ..Game::default() }),
        };
        set_players(3);
        let watch = Watch::start(hosted, mpsc::channel().1).unwrap();
        assert!(light().is_some());
        drop(watch);
        assert_eq!(light(), None);
        let asked = asked.join().unwrap();
        assert_eq!(asked[0], Ask::Reach { port });
        assert!(matches!(&asked[1], Ask::Offer { port: p, game, ticket: None } if *p == port && game.players == 3));
        assert_eq!(asked[2], Ask::Withdraw { ticket: Ticket { id: 7, key: "k".into() } });
    }
}

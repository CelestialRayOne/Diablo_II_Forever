//! Talks to the game list of a gateway: the player names its address, without one nothing is ever asked.
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use d2_mod::game_list::{self as wire, Answer, Ask, Filter, Listed};
use d2r_ui::options::store;

const CONNECT: Duration = Duration::from_secs(4);
/// The list itself tries a host for up to three seconds.
const PATIENCE: Duration = Duration::from_secs(12);

/// The address of the list, if the player named one.
pub fn server() -> Option<String> {
    let text = store::get_word(store::online::ids::GAME_LIST)?;
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

fn resolve(server: &str) -> Result<SocketAddrV4, String> {
    let (host, port) = match server.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().map_err(|_| format!("{port} is not a port."))?),
        None => (server, wire::DEFAULT_PORT),
    };
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(SocketAddrV4::new(ip, port));
    }
    let found = (host, port).to_socket_addrs().ok().and_then(|mut all| {
        all.find_map(|a| if let std::net::SocketAddr::V4(a) = a { Some(a) } else { None })
    });
    found.ok_or_else(|| format!("No computer named {host} was found."))
}

/// Asks one question. Err: why there is no answer, for the player.
pub fn ask(server: &str, ask: &Ask) -> Result<Answer, String> {
    let address = resolve(server)?;
    let talk = || -> std::io::Result<Answer> {
        let started = Instant::now();
        let mut stream = TcpStream::connect_timeout(&address.into(), CONNECT)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(CONNECT))?;
        stream.write_all((serde_json::to_string(ask)? + "\n").as_bytes())?;
        Ok(serde_json::from_str(&wire::read_line(&mut stream, wire::ANSWER_MAX, || started.elapsed() < PATIENCE)?)?)
    };
    match talk() {
        // The list may be anybody's, so its words are cleaned as well.
        Ok(Answer::Refused { why }) => Err(format!("The game list says: {}.", wire::clean(&why, 160))),
        Ok(answer) => Ok(answer),
        Err(e) => Err(format!("The game list at {address} did not answer: {e}")),
    }
}

/// The games that fit, with everything a stranger wrote cleaned.
fn games(server: &str, filter: Filter) -> Result<(Vec<Listed>, u32), String> {
    match ask(server, &Ask::List { filter })? {
        Answer::Games { games, total } => {
            let clean = |one: Listed| Some(Listed { game: one.game.checked().ok()?, ..one });
            Ok((games.into_iter().take(wire::LIST_MAX).filter_map(clean).collect(), total))
        }
        _ => Err("The game list gave another answer than asked for.".into()),
    }
}

type Found = Result<(Vec<Listed>, u32), String>;

/// A question to the list that runs beside the screen.
pub struct Search(mpsc::Receiver<Found>);

impl Search {
    pub fn start(server: String, filter: Filter) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("game-list".into()).spawn(move || tx.send(games(&server, filter)));
        Self(rx)
    }

    /// The answer, once.
    pub fn take(&self) -> Option<Found> {
        self.0.try_recv().ok()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::io::BufRead;

    /// Answers each question with the next of `answers`, and gives the questions back.
    pub fn list_of(answers: Vec<String>) -> (String, std::thread::JoinHandle<Vec<Ask>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let answer = move || {
            let one = |answer: String| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                std::io::BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
                stream.write_all((answer + "\n").as_bytes()).unwrap();
                serde_json::from_str(&line).unwrap()
            };
            answers.into_iter().map(one).collect()
        };
        (address, std::thread::spawn(answer))
    }

    #[test]
    fn games_of_the_list_are_cleaned_and_refusals_are_told() {
        let listed = r#"{"address":"192.0.2.7:4000","minutes":3,"host":"\u00ffc1Aria","seats":8,"players":2,"description":"a\u202eb"}"#;
        let bad = r#"{"address":"192.0.2.8:4000","minutes":3,"host":"","seats":8}"#;
        let (server, asked) = list_of(vec![
            format!(r#"{{"answer":"games","games":[{listed},{bad}],"total":2}}"#),
            r#"{"answer":"refused","why":"no"}"#.into(),
            "nonsense".into(),
        ]);
        let search = Search::start(server.clone(), Filter { free: true, ..Filter::default() });
        let (games, total) = search.0.recv().unwrap().unwrap();
        assert_eq!((games.len(), total, games[0].game.host.as_str(), games[0].game.description.as_str()), (1, 2, "Aria", "ab"));
        assert_eq!(super::games(&server, Filter::default()).unwrap_err(), "The game list says: no.");
        assert!(super::games(&server, Filter::default()).unwrap_err().contains("did not answer"));
        assert_eq!(asked.join().unwrap()[0], Ask::List { filter: Filter { free: true, ..Filter::default() } });
    }

    #[test]
    fn an_address_may_leave_out_the_port() {
        assert_eq!(resolve("127.0.0.1").unwrap(), SocketAddrV4::new(Ipv4Addr::LOCALHOST, wire::DEFAULT_PORT));
        assert_eq!(resolve("127.0.0.1:7000").unwrap().port(), 7000);
        assert!(resolve("127.0.0.1:x").is_err());
    }
}

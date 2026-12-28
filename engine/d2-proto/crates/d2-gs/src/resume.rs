//! Coming back to a game over a new connection. When the session begins both ends agree on a secret (X25519, so a
//! listener on the line learns nothing) that never crosses the line again. The end that returns names the session and
//! proves the secret over a challenge of the other end, which proves it in turn. Inside TLS or QUIC both proofs also
//! cover the channel binding, so nobody can sit between two encrypted lines and pass them on.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use d2_transport::PeerStream;
use d2_transport::resume::{Dial, DialError, Keeper, ResumableStream};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use x25519_dalek::{X25519_BASEPOINT_BYTES, x25519};

use crate::d2r::Profile;

const ACCEPTED: u8 = 1;
const UNKNOWN: u8 = 0;
/// How long one attempt to return may take.
pub const DIAL: Duration = Duration::from_secs(4);
/// How long a session whose owner is done waits for the player to fetch the rest: the last save above all.
const KEEP_REST: Duration = Duration::from_secs(600);
/// Streams without an owner that are kept at once, and the bytes they may hold together.
const MAX_RESTS: usize = 1024;
const MAX_REST_BYTES: usize = 128 * 1024 * 1024;
const SWEEP: Duration = Duration::from_millis(20);

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(bytes)
}

fn receive<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn refused(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason)
}

/// The name and the secret of one session.
#[derive(Clone)]
pub struct Secret {
    id: [u8; 16],
    key: [u8; 32],
}

impl Secret {
    fn new(id: [u8; 16], shared: [u8; 32], server: &[u8; 32], client: &[u8; 32]) -> io::Result<Self> {
        if shared == [0; 32] {
            return Err(refused("unusable session key"));
        }
        let mac = Hmac::<Sha256>::new_from_slice(&shared).expect("any key length")
            .chain_update(b"session").chain_update(id).chain_update(server).chain_update(client);
        Ok(Self { id, key: mac.finalize().into_bytes().into() })
    }

    fn proof(&self, role: &[u8], nonces: &[[u8; 16]; 2], received: u64, binding: &[u8]) -> Hmac<Sha256> {
        Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length")
            .chain_update(role).chain_update(nonces[0]).chain_update(nonces[1]).chain_update(received.to_le_bytes())
            .chain_update(binding)
    }

    /// The server's half, after it accepted the profile.
    pub(crate) fn offer(stream: &mut (impl Read + Write)) -> io::Result<Self> {
        let (private, id) = (random()?, random()?);
        let public = x25519(private, X25519_BASEPOINT_BYTES);
        stream.write_all(&public)?;
        stream.write_all(&id)?;
        stream.flush()?;
        let theirs = receive(stream)?;
        Self::new(id, x25519(private, theirs), &public, &theirs)
    }

    pub(crate) fn accept(stream: &mut (impl Read + Write)) -> io::Result<Self> {
        let (theirs, id) = (receive(stream)?, receive(stream)?);
        let private = random()?;
        let public = x25519(private, X25519_BASEPOINT_BYTES);
        stream.write_all(&public)?;
        stream.flush()?;
        Self::new(id, x25519(private, theirs), &theirs, &public)
    }
}

/// The client's side of one attempt, after the server's hello. `binding` is the channel binding of an encrypted line,
/// and empty on plain TCP. Returns how much the server has received.
pub fn come_back(
    stream: &mut (impl Read + Write),
    secret: &Secret,
    profile: Profile,
    binding: &[u8],
    received: u64,
) -> Result<u64, DialError> {
    let retry = DialError::Retry;
    let block = profile.come_back(&crate::d2r::receive(stream).map_err(retry)?).map_err(retry)?;
    let mine = random().map_err(retry)?;
    stream.write_all(&[&block[..], &secret.id, &mine].concat()).map_err(retry)?;
    let nonces = [mine, receive(stream).map_err(retry)?];
    let proof = secret.proof(b"client", &nonces, received, binding).finalize().into_bytes();
    stream.write_all(&received.to_le_bytes()).map_err(retry)?;
    stream.write_all(&proof).map_err(retry)?;
    if receive::<1>(stream).map_err(retry)? != [ACCEPTED] {
        return Err(DialError::Gone);
    }
    let theirs = u64::from_le_bytes(receive(stream).map_err(retry)?);
    let proof = receive::<32>(stream).map_err(retry)?;
    // Somebody else at the server's address: the real one may answer the next time.
    secret.proof(b"server", &nonces, theirs, binding).verify_slice(&proof)
        .map_err(|_| retry(refused("the server did not prove the session")))?;
    Ok(theirs)
}

/// The client's stream: it finds its way back to `address` by itself.
pub fn client_stream(raw: TcpStream, address: SocketAddr, secret: Secret, profile: Profile) -> io::Result<PeerStream> {
    let dial: Dial = Arc::new(move |received| {
        let mut raw = TcpStream::connect_timeout(&address, DIAL).map_err(DialError::Retry)?;
        raw.set_read_timeout(Some(DIAL)).and_then(|()| raw.set_write_timeout(Some(DIAL))).map_err(DialError::Retry)?;
        let theirs = come_back(&mut raw, &secret, profile, &[], received)?;
        Ok((raw.into(), theirs))
    });
    client_stream_over(raw, dial)
}

/// [`client_stream`] for any line; `dial` opens a new one and calls [`come_back`] on it.
pub fn client_stream_over(raw: impl Into<PeerStream>, dial: Dial) -> io::Result<PeerStream> {
    ResumableStream::new(raw, Some(dial)).map(PeerStream::Resumable)
}

/// Asked at each return and while a session waits for its player.
pub type Barred = Arc<dyn Fn() -> bool + Send + Sync>;

impl Entry {
    fn barred(&self) -> bool {
        self.barred.as_ref().is_some_and(|barred| barred())
    }
}

struct Entry {
    secret: Secret,
    keeper: Keeper,
    /// Where the player is; a line may end at a local bridge.
    address: IpAddr,
    /// Whether the player may not return any more, for example after a ban.
    barred: Option<Barred>,
    /// When the owner was first seen gone.
    alone: Option<Instant>,
}

/// A player who proved a session, before the new line takes over.
pub struct Returning {
    id: [u8; 16],
    keeper: Keeper,
    received: u64,
}

/// The sessions of one listener that a player may return to.
#[derive(Default)]
pub struct Sessions {
    entries: Mutex<BTreeMap<[u8; 16], Entry>>,
    swept: Mutex<Option<Instant>>,
}

impl Sessions {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<[u8; 16], Entry>> {
        self.entries.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The server's stream of a session that may be returned to.
    pub fn keep(&self, raw: impl Into<PeerStream>, address: IpAddr, secret: Secret, barred: Option<Barred>) -> io::Result<PeerStream> {
        let stream = ResumableStream::new(raw, None)?;
        self.lock().insert(secret.id, Entry { secret, keeper: stream.keeper(), address, barred, alone: None });
        Ok(PeerStream::Resumable(stream))
    }

    /// Serves a returning player up to the point where the session goes on with [`Self::attach`]. `binding` is the
    /// channel binding of an encrypted line. An unknown name is answered only after its proof, so that names cannot be
    /// tried out.
    pub fn recognise(&self, stream: &mut (impl Read + Write), binding: &[u8]) -> io::Result<Returning> {
        let (id, theirs) = (receive::<16>(stream)?, receive::<16>(stream)?);
        let nonces = [theirs, random()?];
        stream.write_all(&nonces[1])?;
        stream.flush()?;
        let received = u64::from_le_bytes(receive(stream)?);
        let proof = receive::<32>(stream)?;
        let known = self.lock().get(&id).filter(|entry| !entry.barred()).map(|entry| (entry.secret.clone(), entry.keeper.clone()));
        let Some((secret, keeper)) = known.filter(|(secret, _)| secret.proof(b"client", &nonces, received, binding).verify_slice(&proof).is_ok()) else {
            stream.write_all(&[UNKNOWN])?;
            stream.flush()?;
            return Err(refused("no such session"));
        };
        // Only now the old connection goes: nobody can break it without the secret.
        let mine = keeper.detach();
        stream.write_all(&[ACCEPTED])?;
        stream.write_all(&mine.to_le_bytes())?;
        stream.write_all(&secret.proof(b"server", &nonces, mine, binding).finalize().into_bytes())?;
        stream.flush()?;
        Ok(Returning { id, keeper, received })
    }

    /// The session goes on over `raw`, whose player is at `address`.
    pub fn attach(&self, returning: Returning, raw: impl Into<PeerStream>, address: IpAddr) -> io::Result<()> {
        if !returning.keeper.attach(raw, returning.received) {
            return Err(refused("impossible session position"));
        }
        if let Some(entry) = self.lock().get_mut(&returning.id) {
            entry.address = address;
        }
        Ok(())
    }

    /// Delivers what sessions without an owner still hold, and forgets those that are done. Call it often.
    pub fn sweep(&self) {
        self.sweep_at(Instant::now());
    }

    fn sweep_at(&self, now: Instant) {
        {
            let mut swept = self.swept.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if swept.is_some_and(|at| now < at + SWEEP) {
                return;
            }
            *swept = Some(now);
        }
        let mut entries = self.lock();
        entries.retain(|_, entry| {
            if entry.keeper.owned() {
                return true;
            }
            if entry.barred() {
                return false;
            }
            let alone = *entry.alone.get_or_insert(now);
            !entry.keeper.deliver() && now < alone + KEEP_REST
        });
        let rests = entries.iter().filter_map(|(id, entry)| {
            Some(Rest { alone: entry.alone?, id: *id, address: entry.address, bytes: entry.keeper.kept_bytes() })
        });
        for id in surplus(rests.collect(), MAX_RESTS, MAX_REST_BYTES) {
            entries.remove(&id);
        }
    }

    /// Whether a session without an owner still has something for its player.
    pub fn has_rests(&self) -> bool {
        self.lock().values().any(|entry| !entry.keeper.owned())
    }
}

struct Rest {
    alone: Instant,
    id: [u8; 16],
    address: IpAddr,
    bytes: usize,
}

/// The rests to give up so that at most `count` with `bytes` remain. The address with the most loses its oldest, so
/// that nobody can push out the saves of others.
fn surplus(mut rests: Vec<Rest>, count: usize, bytes: usize) -> Vec<[u8; 16]> {
    let mut held: usize = rests.iter().map(|rest| rest.bytes).sum();
    if rests.len() <= count && held <= bytes {
        return Vec::new();
    }
    rests.sort_unstable_by_key(|rest| (rest.alone, rest.id));
    let mut of: BTreeMap<IpAddr, usize> = BTreeMap::new();
    for rest in &rests {
        *of.entry(rest.address).or_default() += 1;
    }
    let mut given_up = Vec::new();
    while rests.len() > count || held > bytes {
        let most = of.values().copied().max().unwrap_or(0);
        let Some(at) = rests.iter().position(|rest| of[&rest.address] == most) else { break };
        let rest = rests.remove(at);
        held -= rest.bytes;
        of.entry(rest.address).and_modify(|count| *count -= 1);
        given_up.push(rest.id);
    }
    given_up
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    use d2_tables::DataProfile;

    use super::*;
    use crate::d2r::{ALL_CAPABILITIES, ModManifest, Opening, negotiate_client_kept, negotiate_server_opening};

    const PROFILE: Profile = Profile::for_data_profile(95032, ALL_CAPABILITIES, DataProfile::D2rLoader);

    const HERE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    /// A listener that serves sessions and hands their streams out.
    fn listen() -> (SocketAddr, Arc<Sessions>, std::sync::mpsc::Receiver<PeerStream>, Arc<AtomicBool>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let sessions = Arc::new(Sessions::default());
        let (send, receive) = std::sync::mpsc::channel();
        let open = Arc::new(AtomicBool::new(true));
        let (kept, serving) = (Arc::clone(&sessions), Arc::clone(&open));
        thread::spawn(move || {
            for raw in listener.incoming() {
                let mut raw = raw.unwrap();
                if !serving.load(Ordering::Relaxed) {
                    continue;
                }
                raw.set_read_timeout(Some(DIAL)).unwrap();
                match negotiate_server_opening(&mut raw, PROFILE, &ModManifest::default()) {
                    Ok(Opening::Kept(secret)) => send.send(kept.keep(raw, HERE, secret, None).unwrap()).unwrap(),
                    Ok(Opening::Return) => {
                        let again = raw.try_clone().unwrap();
                        let _ = kept.recognise(&mut raw, &[]).and_then(|player| kept.attach(player, again, HERE));
                    }
                    Ok(Opening::Plain) => panic!("a plain session"),
                    Err(_) => {}
                }
            }
        });
        (address, sessions, receive, open)
    }

    fn join(address: SocketAddr) -> (PeerStream, Secret) {
        let mut raw = TcpStream::connect(address).unwrap();
        let (_, secret) = negotiate_client_kept(&mut raw, PROFILE, &[]).unwrap();
        (client_stream(raw, address, secret.clone(), PROFILE).unwrap(), secret)
    }

    fn cut(stream: &PeerStream) {
        let PeerStream::Resumable(stream) = stream else { panic!("not resumable") };
        stream.cut();
    }

    #[test]
    fn a_player_returns_and_only_with_the_secret() {
        let (address, sessions, streams, _open) = listen();
        let (mut client, secret) = join(address);
        let mut server = streams.recv().unwrap();
        server.write_all(b"before").unwrap();
        cut(&client);
        client.set_read_timeout(Some(DIAL)).unwrap();
        let mut got = [0; 6];
        client.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"before");
        assert_eq!(client.link_watch().unwrap().returns(), 1);

        // Knowing the name is not enough, and the attempt leaves the player's connection alone.
        let thief = Secret { id: secret.id, key: [7; 32] };
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &thief, PROFILE, &[], 6), Err(DialError::Gone)));
        let stranger = Secret { id: [1; 16], key: secret.key };
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &stranger, PROFILE, &[], 6), Err(DialError::Gone)));
        server.write_all(b"after!").unwrap();
        client.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"after!");
        assert_eq!(client.link_watch().unwrap().returns(), 1);
        assert!(!sessions.has_rests());
    }

    #[test]
    fn an_overheard_return_cannot_be_repeated() {
        let (address, sessions, streams, _open) = listen();
        let (client, secret) = join(address);
        let _server = streams.recv().unwrap();
        // A line that records what the player sends.
        struct Tap(TcpStream, Vec<u8>);
        impl Read for Tap {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.0.read(buffer)
            }
        }
        impl Write for Tap {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.1.extend_from_slice(bytes);
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let mut tap = Tap(TcpStream::connect(address).unwrap(), Vec::new());
        come_back(&mut tap, &secret, PROFILE, &[], 0).unwrap();
        let mut raw = TcpStream::connect(address).unwrap();
        raw.set_read_timeout(Some(DIAL)).unwrap();
        crate::d2r::receive(&mut raw).unwrap();
        raw.write_all(&tap.1).unwrap();
        receive::<16>(&mut raw).unwrap();
        assert_eq!(receive::<1>(&mut raw).unwrap(), [UNKNOWN]);
        drop((client, sessions));
    }

    #[test]
    fn one_session_does_not_open_another() {
        let (address, _sessions, streams, _open) = listen();
        let (_one, first) = join(address);
        let mut server = streams.recv().unwrap();
        let (mut two, second) = join(address);
        let mut other = streams.recv().unwrap();
        assert_ne!((first.id, first.key), (second.id, second.key));
        let mixed = Secret { id: second.id, key: first.key };
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &mixed, PROFILE, &[], 0), Err(DialError::Gone)));
        // The proof of the right session with another position than the one it was made for.
        let mut raw = TcpStream::connect(address).unwrap();
        raw.set_read_timeout(Some(DIAL)).unwrap();
        let block = PROFILE.come_back(&crate::d2r::receive(&mut raw).unwrap()).unwrap();
        raw.write_all(&[&block[..], &second.id, &[3; 16]].concat()).unwrap();
        let nonces = [[3; 16], receive(&mut raw).unwrap()];
        raw.write_all(&1_u64.to_le_bytes()).unwrap();
        raw.write_all(&second.proof(b"client", &nonces, 0, &[]).finalize().into_bytes()).unwrap();
        assert_eq!(receive::<1>(&mut raw).unwrap(), [UNKNOWN]);
        server.write_all(b"one").unwrap();
        other.write_all(b"two").unwrap();
        two.set_read_timeout(Some(DIAL)).unwrap();
        let mut got = [0; 3];
        two.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"two");
        assert_eq!(two.link_watch().unwrap().returns(), 0);
    }

    #[test]
    fn a_return_through_the_line_of_somebody_else_fails() {
        let (address, _sessions, streams, _open) = listen();
        let (_client, secret) = join(address);
        let _server = streams.recv().unwrap();
        // The player proves the session over one encrypted line, and whoever ends it passes everything on.
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &secret, PROFILE, &[9; 32], 0), Err(DialError::Gone)));
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(come_back(&mut raw, &secret, PROFILE, &[], 0).is_ok());
    }

    #[test]
    fn a_session_is_kept_only_for_a_time() {
        let (address, sessions, streams, _open) = listen();
        // Without a character there is nothing to come back for.
        let (client, secret) = join(address);
        drop(streams.recv().unwrap());
        sessions.sweep();
        assert!(!sessions.has_rests());
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &secret, PROFILE, &[], 0), Err(DialError::Gone)));
        drop(client);

        let mut raw = TcpStream::connect(address).unwrap();
        let (_, secret) = negotiate_client_kept(&mut raw, PROFILE, &[]).unwrap();
        let mut server = streams.recv().unwrap();
        server.write_all(b"last save").unwrap();
        let PeerStream::Resumable(stream) = &server else { panic!("not resumable") };
        stream.keep_for_return();
        drop(server);
        let start = Instant::now();
        sessions.sweep_at(start + SWEEP);
        sessions.sweep_at(start + KEEP_REST - SWEEP);
        assert!(sessions.has_rests());
        sessions.sweep_at(start + KEEP_REST + SWEEP * 2);
        assert!(!sessions.has_rests());
        let mut raw = TcpStream::connect(address).unwrap();
        assert!(matches!(come_back(&mut raw, &secret, PROFILE, &[], 0), Err(DialError::Gone)));
    }

    #[test]
    fn one_address_cannot_push_out_the_saves_of_others() {
        let start = Instant::now();
        let rest = |id: u8, address: u8, bytes| Rest {
            alone: start + Duration::from_secs(u64::from(id)),
            id: [id; 16],
            address: IpAddr::from([10, 0, 0, address]),
            bytes,
        };
        let rests = || vec![rest(4, 2, 10), rest(1, 1, 10), rest(3, 2, 10), rest(2, 2, 10)];
        assert!(surplus(rests(), 4, 40).is_empty());
        assert_eq!(surplus(rests(), 3, 40), [[2; 16]]);
        assert_eq!(surplus(rests(), 4, 25), [[2; 16], [3; 16]]);
        assert_eq!(surplus(rests(), 0, 40).len(), 4);
    }

    #[test]
    fn a_finished_session_waits_for_its_player() {
        let (address, sessions, streams, open) = listen();
        let (mut client, _) = join(address);
        let mut server = streams.recv().unwrap();
        open.store(false, Ordering::Relaxed);
        cut(&client);
        server.write_all(b"last save").unwrap();
        let PeerStream::Resumable(stream) = &server else { panic!("not resumable") };
        stream.keep_for_return();
        drop(server);
        sessions.sweep();
        assert!(sessions.has_rests());
        open.store(true, Ordering::Relaxed);
        client.set_read_timeout(Some(DIAL)).unwrap();
        let sweeping = {
            let sessions = Arc::clone(&sessions);
            thread::spawn(move || {
                let until = Instant::now() + DIAL * 3;
                while sessions.has_rests() {
                    assert!(Instant::now() < until);
                    sessions.sweep();
                    thread::sleep(Duration::from_millis(2));
                }
            })
        };
        let mut got = Vec::new();
        while let Err(error) = client.read_to_end(&mut got) {
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        assert_eq!(got, b"last save");
        sweeping.join().unwrap();
    }
}

//! Players of encrypted realm lines (TLS over TCP, and QUIC) come back to their session after the line died.

use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use d2_gs::{
    d2gs::{Command, GameLogon, Position, Session, Upload},
    d2gs_messages::{ClientMessage, ServerMessage, c2s, s2c},
    d2r::{
        ALL_CAPABILITIES, MACHINE_HASH_SIZE, PROOF_SIZE, Profile, ProofAndModsError, ProofNegotiationError,
        ProofPresentation, ProofStatus, REALM_PROOF_ALPN, negotiate_client_proof_kept,
    },
    movement::MoveCommand,
    resume::{DIAL, Secret, client_stream_over, come_back},
};
use d2_realm_tls::{
    EphemeralServerIdentity, build_tls_client_config, build_tls_server_config, export_client_channel_binding, server_name,
};
use d2_server::{
    host::StopHandle,
    multi_peer::{
        AuthorizedPeer, ConnectionId, MultiPeerApplication, Peer, PeerIdentity, PeerInput, PeerReply, RealmClaim,
        RealmLogon, route_realm_logons_with_proof, run_realm_routed,
    },
    realm_proof::{
        BanList, DEFAULT_CHALLENGE_TTL_SECS, RealmProofGate, RealmProofVerifier, SessionRegistry, VerifiedLogin,
    },
    session::{ApplicationLoad, JoinTicket},
    transport::Compression,
};
use d2_tables::DataProfile;
use d2_transport::{
    PeerListener, PeerStream,
    resume::{Dial, DialError, LinkState},
};
use rustls::{ClientConfig, ClientConnection, StreamOwned};

const WAIT: Duration = Duration::from_secs(20);
const HERO: &str = "Returner";
const GAME: u16 = 42;
/// The number of the first connection.
const FIRST: u64 = 1;

fn profile() -> Profile {
    Profile::for_data_profile(95032, ALL_CAPABILITIES, DataProfile::D2rLoader)
}

/// Accepts every proof as the login that the token begins with.
#[derive(Default)]
struct Verifier {
    proofs: AtomicUsize,
}

impl RealmProofVerifier for Verifier {
    fn run_challenge(
        &self,
        _exporter: [u8; 32],
        _ttl: Duration,
        exchange: &mut dyn FnMut(
            [u8; 32],
            &mut dyn FnMut(&[u8], &[u8], &[u8]) -> Result<VerifiedLogin, u32>,
        ) -> io::Result<()>,
    ) -> io::Result<()> {
        exchange([7; 32], &mut |_, token, _| {
            self.proofs.fetch_add(1, Ordering::SeqCst);
            Ok(VerifiedLogin { entitlements: 5, user_hash: [token[0]; 32] })
        })
    }
}

/// What the game saw, in order.
#[derive(Clone, Debug, PartialEq)]
enum Seen {
    Load(u64),
    Step(u64, u16),
    Save(u64),
}

#[derive(Default)]
struct Game {
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl MultiPeerApplication for Game {
    fn claim_realm(&mut self, _: ConnectionId, _: &c2s::JoinGame, available: &[PeerIdentity]) -> io::Result<RealmClaim> {
        let Some(&identity) = available.first() else { return Ok(RealmClaim::Deferred) };
        Ok(RealmClaim::Accepted(AuthorizedPeer { identity, ticket: JoinTicket::for_character(0, GAME, HERO, 1)? }))
    }

    fn game_flags(&self, _: Peer) -> s2c::GameFlags {
        s2c::GameFlags::default()
    }

    fn load(&mut self, peer: Peer) -> io::Result<ApplicationLoad> {
        self.seen.lock().unwrap().push(Seen::Load(peer.connection.0));
        Ok(ApplicationLoad::Ready(vec![ServerMessage::LoadComplete(s2c::LoadComplete {})]))
    }

    fn advance(&mut self, _: u32, inputs: &[PeerInput]) -> io::Result<Vec<PeerReply>> {
        for input in inputs {
            if let ClientMessage::Move(MoveCommand::Walk(to)) = &input.message {
                self.seen.lock().unwrap().push(Seen::Step(input.peer.connection.0, to.x));
            }
        }
        Ok(Vec::new())
    }

    fn save(&mut self, peer: Peer) -> io::Result<()> {
        self.seen.lock().unwrap().push(Seen::Save(peer.connection.0));
        Ok(())
    }
}

#[derive(Clone)]
enum Way {
    Tls(Arc<ClientConfig>),
    #[cfg(feature = "quic")]
    Quic(Arc<d2_transport::quic::QuicEndpoint>, d2_transport::ServerTrust),
}

trait Raw: Read + Write + Send {
    /// The line for the session, after everything was negotiated on it.
    fn carry(self: Box<Self>) -> PeerStream;
}

#[cfg(feature = "quic")]
impl Raw for PeerStream {
    fn carry(self: Box<Self>) -> PeerStream {
        *self
    }
}

impl Raw for StreamOwned<ClientConnection, TcpStream> {
    fn carry(self: Box<Self>) -> PeerStream {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut far = listener.accept().unwrap().0;
        let mut tls = *self;
        far.set_nonblocking(true).unwrap();
        tls.sock.set_nonblocking(true).unwrap();
        thread::spawn(move || {
            let mut bytes = [0; 8192];
            let ended = |error: &io::Error| error.kind() != io::ErrorKind::WouldBlock;
            loop {
                match tls.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => if far.write_all(&bytes[..count]).is_err() { break },
                    Err(error) if ended(&error) => break,
                    Err(_) => {}
                }
                match far.read(&mut bytes) {
                    Ok(0) => break,
                    Ok(count) => if tls.write_all(&bytes[..count]).is_err() { break },
                    Err(error) if ended(&error) => break,
                    Err(_) => {}
                }
                if tls.flush().is_err_and(|error| ended(&error)) {
                    break;
                }
                thread::sleep(Duration::from_millis(1));
            }
            let _ = tls.sock.shutdown(std::net::Shutdown::Both);
        });
        near.into()
    }
}

/// A realm game on this PC and the way to it.
struct Realm {
    way: Way,
    address: SocketAddr,
    verifier: Arc<Verifier>,
    bans: Arc<BanList>,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: StopHandle,
    threads: Vec<thread::JoinHandle<io::Result<()>>>,
}

impl Realm {
    fn tls(seats: u16) -> Self {
        let identity = EphemeralServerIdentity::generate("localhost").unwrap();
        let server = build_tls_server_config(vec![identity.cert_der.clone()], identity.private_key_der()).unwrap();
        let client = build_tls_client_config(std::slice::from_ref(&identity.cert_der), &[REALM_PROOF_ALPN]).unwrap();
        let verifier = Arc::<Verifier>::default();
        let gate = RealmProofGate::with_verifier(
            server, Arc::clone(&verifier) as _, Arc::new(SessionRegistry::new()), Arc::new(BanList::new()), false,
            DEFAULT_CHALLENGE_TTL_SECS,
        ).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        Self::serve(listener.into(), address, Way::Tls(client), gate, verifier, seats)
    }

    #[cfg(feature = "quic")]
    fn quic(seats: u16) -> Self {
        use d2_transport::quic::{ALPN_GS, ClientEndpointConfig, Identity, QuicEndpoint, ServerEndpointConfig};
        let here = || "127.0.0.1:0".parse().unwrap();
        let identity = Identity::generate_self_signed(&["node.test".to_owned()]).unwrap();
        let (server, listener) =
            QuicEndpoint::server(ServerEndpointConfig::new(here(), identity.clone(), vec![ALPN_GS.to_vec()])).unwrap();
        let client = QuicEndpoint::client(ClientEndpointConfig { bind_addr: Some(here()), ..Default::default() }).unwrap();
        let verifier = Arc::<Verifier>::default();
        let gate = RealmProofGate::quic_with_verifier(
            Arc::clone(&verifier) as _, Arc::new(SessionRegistry::new()), Arc::new(BanList::new()), false,
            DEFAULT_CHALLENGE_TTL_SECS,
        ).unwrap();
        let trust = d2_transport::ServerTrust::Pinned { fingerprint: identity.fingerprint() };
        let address = server.local_addr().unwrap();
        Self::serve(listener.into(), address, Way::Quic(client, trust), gate, verifier, seats)
    }

    fn serve(listener: PeerListener, address: SocketAddr, way: Way, gate: RealmProofGate, verifier: Arc<Verifier>, seats: u16) -> Self {
        let stop = StopHandle::default();
        let bans = Arc::clone(gate.bans());
        let (send, logons) = mpsc::channel::<RealmLogon>();
        let mut game = Game::default();
        let seen = Arc::clone(&game.seen);
        let (routing, playing) = (stop.clone(), stop.clone());
        let threads = vec![
            thread::spawn(move || {
                let mut route = |logon| send.send(logon).map_err(|error| error.0);
                let profile = Some(profile().with_realm_proof());
                route_realm_logons_with_proof(listener, Compression::Raw, None, 8, &routing, profile, Some(Arc::new(gate)), &mut route)
            }),
            thread::spawn(move || {
                let seats: Vec<_> = (1..=seats).map(PeerIdentity).collect();
                run_realm_routed(logons, Compression::Raw, seats, &mut game, &playing)
            }),
        ];
        Self { way, address, verifier, bans, seen, stop, threads }
    }

    fn door(&self) -> Door {
        Door { way: self.way.clone(), address: self.address, shut: Arc::default() }
    }

    fn proofs(&self) -> usize {
        self.verifier.proofs.load(Ordering::SeqCst)
    }

    fn saw(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn wait_for(&self, what: &str, done: impl Fn(&[Seen]) -> bool) {
        let until = Instant::now() + WAIT;
        while !done(&self.saw()) {
            assert!(Instant::now() < until, "{what}: {:?}", self.saw());
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Realm {
    fn drop(&mut self) {
        self.stop.request_stop();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// How a player reaches the realm.
#[derive(Clone)]
struct Door {
    way: Way,
    address: SocketAddr,
    /// The player's PC has no network, or is off.
    shut: Arc<AtomicBool>,
}

impl Door {
    fn open(&self) -> io::Result<(Box<dyn Raw>, [u8; 32])> {
        if self.shut.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::HostUnreachable.into());
        }
        match &self.way {
            Way::Tls(config) => {
                let socket = TcpStream::connect_timeout(&self.address, DIAL)?;
                socket.set_read_timeout(Some(WAIT))?;
                let connection = ClientConnection::new(Arc::clone(config), server_name("localhost").unwrap()).unwrap();
                let mut stream = StreamOwned::new(connection, socket);
                while stream.conn.is_handshaking() {
                    stream.conn.complete_io(&mut stream.sock)?;
                }
                let binding = export_client_channel_binding(&stream.conn)?;
                Ok((Box::new(stream), binding))
            }
            #[cfg(feature = "quic")]
            Way::Quic(endpoint, trust) => {
                let line = endpoint.connect(self.address, d2_transport::quic::ALPN_GS, trust, None)?;
                let mut stream = PeerStream::from(line.open_bi()?);
                stream.set_read_timeout(Some(WAIT))?;
                d2_gs::d2gs::write_gs_preface(&mut stream, None)?;
                Ok((Box::new(stream), line.channel_binding()?))
            }
        }
    }

    fn return_with(&self, secret: &Secret, received: u64) -> Result<u64, DialError> {
        let (mut line, binding) = self.open().map_err(DialError::Retry)?;
        come_back(&mut line, secret, profile().with_realm_proof(), &binding, received)
    }

    /// Joins as the login `who`.
    fn join(&self, who: u8) -> Result<Player, ProofAndModsError> {
        let (mut line, _) = self.open()?;
        let wire = profile().with_realm_proof();
        let proof = |_: &_| Ok(ProofPresentation::new(vec![1; PROOF_SIZE], vec![who; 64], [2; MACHINE_HASH_SIZE]));
        let (outcome, secret) = negotiate_client_proof_kept(&mut line, wire, &[], proof)?;
        let (door, key) = (self.clone(), secret.clone());
        let dial: Dial = Arc::new(move |received| {
            let (mut line, binding) = door.open().map_err(DialError::Retry)?;
            let theirs = come_back(&mut line, &key, wire, &binding, received)?;
            Ok((line.carry(), theirs))
        });
        let stream = client_stream_over(line.carry(), dial)?;
        stream.set_read_timeout(Some(WAIT))?;
        let line = stream.try_clone()?;
        let logon = GameLogon { game_hash: 0, game_token: GAME, character_class: 1, locale: 0, character_name: HERO };
        let session = Session::enter(stream, &logon, Upload::None, outcome.base_profile, outcome.manifest_accepted)?;
        session.set_read_timeout(Duration::from_millis(5))?;
        Ok(Player { session, line, secret })
    }
}

struct Player {
    session: Session,
    line: PeerStream,
    secret: Secret,
}

impl Player {
    fn cut(&self) {
        let PeerStream::Resumable(line) = &self.line else { panic!("no way back") };
        line.cut();
    }

    fn returns(&self) -> u64 {
        self.line.link_watch().unwrap().returns()
    }

    fn step(&mut self, x: u16) {
        self.session.send_move(&MoveCommand::Walk(Position { x, y: 1 })).unwrap();
        self.listen();
    }

    /// One look at what the server says; it also moves the line.
    fn listen(&mut self) {
        match self.session.next_world_event() {
            Ok(event) => assert!(event.is_some(), "the server ended the session"),
            Err(error) => assert!(matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock), "{error}"),
        }
    }

    fn wait_return(&mut self, returns: u64) {
        let until = Instant::now() + WAIT;
        while self.returns() < returns {
            assert!(Instant::now() < until, "the player is not back");
            self.listen();
        }
    }
}

fn realms(seats: u16) -> Vec<Realm> {
    vec![
        Realm::tls(seats),
        #[cfg(feature = "quic")]
        Realm::quic(seats),
    ]
}

#[test]
fn a_player_returns_and_nothing_happens_twice() {
    for realm in realms(1) {
        let mut player = realm.door().join(3).unwrap();
        for x in 1..=60 {
            player.step(x);
            if x % 20 == 0 {
                player.cut();
                player.wait_return(u64::from(x / 20));
            }
        }
        realm.wait_for("the last step", |seen| seen.contains(&Seen::Step(FIRST, 60)));
        let expected: Vec<_> = [Seen::Load(FIRST)].into_iter().chain((1..=60).map(|x| Seen::Step(FIRST, x))).collect();
        assert_eq!(realm.saw(), expected, "one hero, each step once, no save");
        assert_eq!(realm.proofs(), 1, "the secret alone leads back");
        // The end of the game still ends it.
        player.session.send(Command::Leave).unwrap();
        realm.wait_for("the save", |seen| seen.last() == Some(&Seen::Save(FIRST)));
    }
}

#[test]
fn nobody_else_gets_the_session() {
    for realm in realms(2) {
        let door = realm.door();
        let mut player = door.join(3).unwrap();
        player.step(1);
        let gone = |result| matches!(result, Err(DialError::Gone));
        // A secret this server never agreed on.
        let stranger = match &realm.way {
            Way::Tls(_) => Realm::tls(1),
            #[cfg(feature = "quic")]
            Way::Quic(..) => Realm::quic(1),
        };
        let other = stranger.door().join(3).unwrap();
        assert!(gone(door.return_with(&other.secret, 0)));
        // The right secret, but proven on another line than the one it arrives on.
        let (mut line, _) = door.open().unwrap();
        assert!(gone(come_back(&mut line, &player.secret, profile().with_realm_proof(), &[9; 32], 0)));
        // What the player said on one line, said again on another.
        struct Tap(Box<dyn Raw>, Vec<u8>);
        impl Read for Tap {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.0.read(bytes)
            }
        }
        impl Write for Tap {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let count = self.0.write(bytes)?;
                self.1.extend_from_slice(&bytes[..count]);
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        for x in 2..5 {
            player.step(x);
        }
        assert_eq!(player.returns(), 0, "a failed attempt leaves the line of the player alone");
        let (line, binding) = door.open().unwrap();
        let mut tap = Tap(line, Vec::new());
        assert!(come_back(&mut tap, &player.secret, profile().with_realm_proof(), &binding, 0).is_ok());
        let (mut line, _) = door.open().unwrap();
        line.write_all(&tap.1).unwrap();
        line.flush().unwrap();
        // Hello, the server's number, and the refusal.
        let mut answer = vec![0; d2_gs::d2r::PROFILE_LEN + 16 + 1];
        line.read_exact(&mut answer).unwrap();
        assert_eq!(answer.last(), Some(&0));
        assert_eq!(realm.proofs(), 1);
    }
}

#[test]
fn a_new_login_ends_a_session_only_when_its_line_is_dead() {
    for realm in realms(1) {
        let door = realm.door();
        let mut first = door.join(3).unwrap();
        first.step(1);
        let refused = Instant::now();
        let Err(ProofAndModsError::Proof(ProofNegotiationError::Rejected(result))) = realm.door().join(3) else {
            panic!("a second session beside a living one");
        };
        assert_eq!(result.status, ProofStatus::DuplicateIdentity);
        assert!(refused.elapsed() < Duration::from_secs(3), "refused at once");
        for x in 2..5 {
            first.step(x);
        }
        // The first PC is gone for good.
        door.shut.store(true, Ordering::SeqCst);
        first.cut();
        let mut second = None;
        for _ in 0..3 {
            second = realm.door().join(3).ok();
            if second.is_some() {
                break;
            }
        }
        let mut second = second.expect("the player starts anew");
        second.step(9);
        let last = |seen: &[Seen]| matches!(seen.last(), Some(Seen::Step(_, 9)));
        realm.wait_for("the new session", last);
        let seen = realm.saw();
        let saved = seen.iter().position(|seen| *seen == Seen::Save(FIRST)).expect("the old hero was saved");
        let loaded = seen.iter().rposition(|seen| matches!(seen, Seen::Load(_))).unwrap();
        assert!(saved < loaded, "never two heroes: {seen:?}");
        assert_eq!(seen.iter().filter(|seen| matches!(seen, Seen::Load(_))).count(), 2);
        // The first PC comes back too late.
        door.shut.store(false, Ordering::SeqCst);
        let until = Instant::now() + WAIT;
        while first.line.link_watch().unwrap().state() != LinkState::Gone && first.session.next_world_event().is_ok_and(|e| e.is_some()) {
            assert!(Instant::now() < until);
        }
        second.step(10);
        assert_eq!(second.returns(), 0);
    }
}

#[test]
fn a_banned_player_does_not_return() {
    for realm in realms(1) {
        let door = realm.door();
        let mut player = door.join(3).unwrap();
        player.step(1);
        player.cut();
        player.wait_return(1);
        realm.wait_for("the step", |seen| seen.contains(&Seen::Step(FIRST, 1)));
        // The ban comes while the player is away.
        door.shut.store(true, Ordering::SeqCst);
        player.cut();
        realm.bans.ban([3; 32]);
        assert!(matches!(realm.door().return_with(&player.secret, 0), Err(DialError::Gone)));
        realm.wait_for("the end of the session", |seen| seen.last() == Some(&Seen::Save(FIRST)));
        door.shut.store(false, Ordering::SeqCst);
        let until = Instant::now() + WAIT;
        while player.line.link_watch().unwrap().state() != LinkState::Gone && player.session.next_world_event().is_ok_and(|e| e.is_some()) {
            assert!(Instant::now() < until);
        }
        assert!(realm.door().join(3).is_err(), "nor by a new login");
        // The seat is free for others.
        let mut other = realm.door().join(4).unwrap();
        other.step(2);
        realm.wait_for("the other player", |seen| matches!(seen.last(), Some(Seen::Step(_, 2))));
    }
}

#[test]
fn a_ban_ends_the_game_of_a_connected_player() {
    for realm in realms(2) {
        let mut player = realm.door().join(3).unwrap();
        player.step(1);
        let mut other = realm.door().join(4).unwrap();
        other.step(2);
        realm.wait_for("both steps", |seen| seen.contains(&Seen::Step(FIRST, 1)) && matches!(seen.last(), Some(Seen::Step(id, 2)) if *id != FIRST));
        realm.bans.ban([3; 32]);
        let until = Instant::now() + WAIT;
        let mut raw = Vec::new();
        while raw.first() != Some(&0xB4) {
            assert!(Instant::now() < until, "no reason arrived");
            match player.session.next_world_frame(&mut raw) {
                Ok(event) => assert!(event.is_some(), "the session ended without a reason"),
                Err(error) => {
                    assert!(matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock), "{error}");
                    raw.clear();
                }
            }
        }
        assert_eq!(raw[1..5], d2_gs::system_error::code::BANNED.to_le_bytes());
        realm.wait_for("the save", |seen| seen.contains(&Seen::Save(FIRST)));
        assert!(matches!(realm.door().return_with(&player.secret, 0), Err(DialError::Gone)));
        assert!(realm.door().join(3).is_err());
        other.step(5);
        realm.wait_for("the other player", |seen| matches!(seen.last(), Some(Seen::Step(_, 5))));
        let saves = realm.saw().iter().filter(|seen| matches!(seen, Seen::Save(_))).count();
        assert_eq!(saves, 1, "one save, and only his");
    }
}

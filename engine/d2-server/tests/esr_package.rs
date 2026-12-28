//! Eastern Sun Resurrected, booted and played over the wire by a scripted client without graphics.
//!
//! Needs `D2_SERVER_TEST_DATA_D2R` (the retail install) and `D2_SERVER_ESR_MODS_DIR` (the mods folder that holds
//! the `esr` package). Run with `--ignored --nocapture`; each check prints one `ESR PASS|FAIL` line.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use d2_gs::stash::{Inbox, Snapshot, Update};
use d2_gs::{
    d2gs::Position,
    d2gs_compression::Inbound,
    d2gs_messages::{ClientMessage, FrameLen, ServerMessage, c2s, s2c_frame_len_for_profile},
    d2r::{self, ALL_CAPABILITIES, Profile},
    d2rloader_frames::WideVitals,
    movement::MoveCommand,
    skill_casts::{CastCommand, CastHand, CastRepeat, CastTarget},
    open_game::{self, ReturnAssembler},
};
use d2_items::{
    d2r_item_codec::{D2rItemData, d2r_from_item, item_from_d2r},
    item_codec::{Extended, F_IDENTIFIED, Item, MODE_EQUIP, MODE_STORED, Quality, Stat},
};
use d2_save::{
    d2r::{D2RLOADER_VERSION, D2rSave},
    layout::d2r_item_lists::Record,
};
use d2_server::{
    DataProfile,
    character::{native_load::NativeTables, native_starter},
    data_source::DataRoot,
    mods::init_server_mods,
};
use d2_tables::table::Table;
use d2_transport::PeerStream;
use serde_json::{Value, json};

#[path = "support/esr_play.rs"]
mod play;
#[path = "support/esr_reconnect.rs"]
mod reconnect;
#[path = "support/esr_quests.rs"]
mod quests;

const PROFILE: DataProfile = DataProfile::D2rLoader;
const BUILD: u32 = 95032;
const TIMEOUT: Duration = Duration::from_secs(40);
const LOAD: Duration = Duration::from_secs(120);
const EXPANSION: u32 = 0x0010_0004;
const CLASSES: [&str; 8] = ["Amazon", "Sorceress", "Necromancer", "Paladin", "Barbarian", "Druid", "Assassin", "Warlock"];

fn required(name: &str) -> PathBuf {
    PathBuf::from(env::var_os(name).unwrap_or_else(|| panic!("set {name}")))
}

#[derive(Clone, Debug)]
enum Msg {
    Server(ServerMessage),
    /// A frame the client's typed decoder has no form for, with its bytes.
    Raw(Vec<u8>),
    Closed(String),
}

fn read_frame(inbound: &mut Inbound<PeerStream>) -> Result<Msg, String> {
    let mut buffer = Vec::new();
    loop {
        let mut byte = [0];
        inbound.read_exact(&mut byte).map_err(|e| format!("{e} after {buffer:02x?}"))?;
        buffer.push(byte[0]);
        if matches!(buffer[0], d2_gs::stash::CHUNK | d2_gs::stash::CONTROL) {
            if d2_gs::stash::frame_len(&buffer).map_err(|e| e.to_string())? == Some(buffer.len()) {
                return Ok(Msg::Raw(buffer));
            }
            continue;
        }
        if matches!(buffer[0], d2r::TERROR_ZONE | d2r::WARLOCK_STATE | d2r::WARLOCK_SKILL_SUCCESS | d2r::MONSTER_STATUS | d2r::HIRELING_SPEEDS | d2r::DIFFICULTY_SCALING | d2r::MONSTER_DETAILS | d2r::SHEET_HANDS | d2r::CHEAT_RIGHT | d2r::DEBUG_LINES | d2r::MOD_MESSAGE) {
            if d2r::frame_len(&buffer).map_err(|e| e.to_string())?.is_some() {
                return d2r::Event::decode(&buffer).map(|_| Msg::Raw(buffer)).map_err(|e| e.to_string());
            }
            continue;
        }
        match s2c_frame_len_for_profile(&buffer, PROFILE) {
            FrameLen::Complete(size) if buffer.len() == size => {
                return Ok(ServerMessage::decode_for_profile(&buffer, PROFILE).map_or(Msg::Raw(buffer), Msg::Server));
            }
            FrameLen::Unsupported => return Err(format!("unsupported frame {buffer:02x?}")),
            _ => {}
        }
    }
}

struct Wire {
    writer: Arc<Mutex<PeerStream>>,
    inbox: Receiver<Msg>,
    seen: VecDeque<Msg>,
    pinging: Arc<AtomicBool>,
}

impl Wire {
    fn connect(address: SocketAddr) -> Self {
        Self::connect_with(address, ALL_CAPABILITIES)
    }

    fn connect_with(address: SocketAddr, capabilities: u32) -> Self {
        let mut socket = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
        socket.set_nodelay(true).unwrap();
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let accept = |manifest: &d2r::ModManifest| d2r::ModHandshake {
            mods: manifest.mods.iter().map(|e| d2r::ClientModEntry { mod_id: e.mod_id.clone(), version: e.min_version.clone() }).collect(),
            refusal_reason: None,
        };
        d2r::exchange_client_mods(&mut socket, Profile::for_data_profile(BUILD, capabilities, PROFILE), accept).unwrap();
        Self::over(socket.into())
    }

    fn over(socket: PeerStream) -> Self {
        let writer = Arc::new(Mutex::new(socket.try_clone().unwrap()));
        let mut inbound = Inbound::new(socket);
        let mut greeting = [0; 2];
        inbound.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting, open_game::GREETING);
        inbound.apply_compression_info(&greeting, &mut Vec::new());
        inbound.get_ref().set_read_timeout(None).unwrap();
        let (sender, inbox) = mpsc::channel();
        thread::spawn(move || {
            let mut trail: VecDeque<Msg> = VecDeque::new();
            loop {
                let frame = read_frame(&mut inbound).unwrap_or_else(|e| {
                    // Written out only here: a full character joins with tens of thousands of frames.
                    let trail: Vec<String> = trail.iter().map(|m| format!("{m:02x?}").chars().take(1500).collect()).collect();
                    Msg::Closed(format!("{e}; frames before it: {trail:#?}"))
                });
                // Zero bytes read as 0x00 frames after a frame of the wrong length: keep what came before them.
                if !matches!(frame, Msg::Server(ServerMessage::GameLoading(_) | ServerMessage::Motion(_))) {
                    trail.push_back(frame.clone());
                }
                if trail.len() > 48 {
                    trail.pop_front();
                }
                let closed = matches!(frame, Msg::Closed(_));
                if sender.send(frame).is_err() || closed {
                    return;
                }
            }
        });
        let pinging = Arc::new(AtomicBool::new(false));
        let (ping_writer, active) = (Arc::clone(&writer), Arc::clone(&pinging));
        thread::spawn(move || {
            let started = Instant::now();
            while Arc::strong_count(&active) > 1 {
                thread::sleep(Duration::from_millis(500));
                let ping = ClientMessage::Move(MoveCommand::Ping { tick: started.elapsed().as_millis() as u32, delay: 0 }).encode();
                if active.load(Ordering::Acquire) && ping_writer.lock().unwrap().write_all(&ping).is_err() {
                    return;
                }
            }
        });
        Self { writer, inbox, seen: VecDeque::new(), pinging }
    }

    fn send(&self, message: ClientMessage) {
        self.writer.lock().unwrap().write_all(&message.encode()).unwrap();
    }

    fn server<T>(&mut self, what: &str, wanted: impl Fn(&ServerMessage) -> Option<T>) -> T {
        let deadline = Instant::now() + TIMEOUT;
        let mut scanned = 0;
        let pick = |m: &Msg| if let Msg::Server(s) = m { wanted(s) } else { None };
        loop {
            if let Some(at) = self.seen.iter().skip(scanned).position(|m| pick(m).is_some()) {
                return pick(&self.seen.remove(scanned + at).unwrap()).unwrap();
            }
            scanned = self.seen.len();
            if let Some(Msg::Closed(reason)) = self.seen.back() {
                panic!("closed ({reason}) while waiting for {what}");
            }
            let left = deadline.checked_duration_since(Instant::now()).unwrap_or_else(|| {
                let tail: Vec<String> = self.seen.iter().rev().take(8).map(|m| format!("{m:?}").chars().take(110).collect()).collect();
                panic!("no {what} within {TIMEOUT:?}; latest {tail:?}")
            });
            if let Ok(message) = self.inbox.recv_timeout(left.min(Duration::from_millis(50))) {
                self.seen.push_back(message);
            }
        }
    }

    /// Takes in everything that arrives within `wait`; the host must stay connected.
    fn settle(&mut self, wait: Duration) {
        let deadline = Instant::now() + wait;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            if let Ok(message) = self.inbox.recv_timeout(left) {
                self.seen.push_back(message);
            }
        }
        if let Some(Msg::Closed(reason)) = self.seen.back() {
            panic!("the host closed the connection: {reason}");
        }
    }

    /// The first client creates the game; later ones join it.
    fn join(&mut self, name: &str, class: u8, save: &[u8], first: bool) -> u32 {
        let parts = open_game::upload_parts_d2r(save).unwrap();
        self.join_with(name, class, parts.into_iter().map(|part| ClientMessage::SaveUpload(part).encode()).collect(), first)
    }

    fn join_with(&mut self, name: &str, class: u8, upload: Vec<Vec<u8>>, first: bool) -> u32 {
        let game = c2s::NewGame { game_name: b"Esr".to_vec(), game_type: 2, class_id: class, client_name: name.as_bytes().to_vec(), game_flags: EXPANSION, ..Default::default() }.with_d2r_terror_zones(true);
        self.send(if first {
            ClientMessage::NewGame(game)
        } else {
            ClientMessage::JoinGame(open_game::join_request(0, class, true, 0, name.as_bytes()))
        });
        self.raw(&upload.concat());
        self.server("0x02 load successful", |m| matches!(m, ServerMessage::LoadSuccessful(_)).then_some(()));
        self.pinging.store(true, Ordering::Release);
        self.send(ClientMessage::JoinAct(c2s::JoinAct {}));
        let owner = self.server("the player", |m| match m { ServerMessage::PlayerJoined(p) if p.name.starts_with(name.as_bytes()) => Some(p.unit_id), _ => None });
        self.server("0x04 load complete", |m| matches!(m, ServerMessage::LoadComplete(_)).then_some(()));
        owner
    }

    /// The last position the host gave this player.
    fn position(&self, owner: u32) -> Option<(u16, u16)> {
        self.seen.iter().rev().find_map(|m| match m {
            Msg::Server(ServerMessage::Reassign(p)) if p.unit_type == 0 && p.unit_id == owner => Some((p.x, p.y)),
            Msg::Raw(frame) => WideVitals::from_frame(frame).map(|v| (v.x, v.y)).filter(|at| *at != (0, 0)),
            _ => None,
        })
    }

    fn leave(&mut self) -> Vec<u8> {
        self.pinging.store(false, Ordering::Release);
        self.send(ClientMessage::EndGame(c2s::EndGame {}));
        let mut assembler = ReturnAssembler::new_d2r();
        loop {
            let part = self.server("0xB3 save part", |m| match m { ServerMessage::SavePart(p) => Some(p.clone()), _ => None });
            let joined = assembler.push(&part).unwrap_or_else(|e| {
                let seen: Vec<_> = self.seen.iter().map(|m| format!("{m:02x?}").chars().take(400).collect::<String>()).collect();
                panic!("{e:?} at part first {} size {} len {}; latest {:#?}", part.first_part, part.save_size, part.data.len(), &seen[seen.len().saturating_sub(90)..])
            });
            if let Some(save) = joined {
                return save;
            }
        }
    }
}

impl Wire {
    /// Leaves, and takes in everything the host sends before it closes the connection.
    fn leave_until_closed(&mut self) {
        self.pinging.store(false, Ordering::Release);
        self.send(ClientMessage::EndGame(c2s::EndGame {}));
        let deadline = Instant::now() + TIMEOUT;
        while !matches!(self.seen.back(), Some(Msg::Closed(_))) {
            assert!(Instant::now() < deadline, "the host keeps the connection");
            if let Ok(message) = self.inbox.recv_timeout(Duration::from_millis(50)) {
                self.seen.push_back(message);
            }
        }
    }

    /// Leaves, and returns the last save the host sent before it ended the game.
    fn leave_for_good(&mut self) -> Vec<u8> {
        self.leave_until_closed();
        let (mut assembler, mut last) = (ReturnAssembler::new_d2r(), None);
        for message in &self.seen {
            if let Msg::Server(ServerMessage::SavePart(part)) = message {
                if part.first_part != 0 {
                    assembler = ReturnAssembler::new_d2r();
                }
                if let Some(save) = assembler.push(part).unwrap() {
                    last = Some(save);
                }
            }
        }
        last.expect("a save")
    }
}

struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Host {
    fn spawn(game: &Path, mods: &Path) -> (Self, SocketAddr) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_d2-server"))
            .args(["serve-tcpip", "-ip", "127.0.0.1:0", "--exit-on-input-end", "--data-dir"])
            .arg(game)
            .arg("--mods-dir")
            .arg(mods)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (ready, listening) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                eprintln!("host: {line}");
                if let Some(bound) = line.strip_prefix("listening on ") {
                    let _ = ready.send(bound.trim().parse::<SocketAddr>().unwrap());
                }
            }
        });
        (Self(child), listening.recv_timeout(LOAD).expect("the host announces its listener"))
    }
}

/// A magic 1x1 amulet in the backpack with one entry of `stat`.
fn amulet(code: &str, stat: u32, value: i64) -> Item {
    let mut code4 = [b' '; 4];
    code4[..code.len()].copy_from_slice(code.as_bytes());
    Item {
        flags: F_IDENTIFIED,
        format: 101,
        mode: MODE_STORED,
        ground: None,
        body_loc: 0,
        x: 5,
        y: 2,
        page: 1,
        ear: None,
        code: code4,
        gold: None,
        quest_diff: None,
        name: None,
        realm: None,
        ext: Some(Extended {
            n_socketed: 0,
            seed: 0x0c0b_e000,
            ilvl: 3,
            quality: Quality::Magic { prefix: 0, suffix: 0 },
            gfx: None,
            auto_affix: None,
            runeword: None,
            defense: None,
            max_dur: None,
            cur_dur: None,
            gold: None,
            quantity: None,
            sockets: None,
            set_mask: None,
            lists: vec![vec![Stat { id: stat, param: 0, value }]],
        }),
        socketed: Vec::new(),
    }
}

/// The highest plain stat of the package an item can save.
fn highest_item_stat(package: &Path) -> u32 {
    let table = Table::parse("itemstatcost.txt", &std::fs::read(package.join("data/global/excel/itemstatcost.txt")).unwrap());
    let rows = table.records();
    // The width columns can be deleted.
    let no_widths = table.col("Save Bits").is_none();
    let found = rows.iter().rposition(|row| (no_widths || table.int(row, "Save Bits") >= 4) && table.int(row, "Save Param Bits") == 0 && table.int(row, "Encode") == 0);
    found.expect("a saved stat") as u32
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn every_esr_class_joins_walks_saves_and_rejoins() {
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (_host, address) = Host::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let stat = highest_item_stat(&mods.join("esr"));
    eprintln!("ESR DATA highest item stat {stat}");
    let mut failed = Vec::new();
    // This player stays, which keeps the game open and shows what the others look like from outside.
    let created = native_starter::create(&mut source, "Watcher", 1, false, false, 5, 1_700_000_000).unwrap();
    let mut watcher = Wire::connect(address);
    watcher.join("Watcher", 1, &created, true);
    for (class, name) in CLASSES.iter().enumerate() {
        let class = class as u8;
        let run = || {
            let created = native_starter::create(&mut source, name, class, false, false, 7, 1_700_000_000).unwrap();
            let mut save = D2rSave::parse_extended(&created, tables.save_tables()).unwrap();
            assert_eq!(save.version(), D2RLOADER_VERSION);
            assert_eq!(save.skills.ranks.len(), 35, "ESR gives every class 35 skills");
            // The last skill of the class sits past the original 30.
            save.skills.ranks[34] = 3;
            let item = d2r_from_item(&amulet("amu", stat, 7), &D2rItemData::default(), 0, D2RLOADER_VERSION, tables.save_tables()).unwrap();
            save.items.player.items.push(Record { item, socketed: Vec::new() });
            save.items.player.count += 1;
            let mut bytes = save.encode_extended(tables.save_tables()).unwrap();
            for visit in 0..2 {
                let mut wire = Wire::connect(address);
                let owner = wire.join(name, class, &bytes, false);
                wire.settle(Duration::from_millis(800));
                let from = wire.position(owner).expect("a position");
                wire.send(ClientMessage::Move(MoveCommand::Walk(Position { x: from.0 + 4, y: from.1 + 3 })));
                wire.settle(Duration::from_millis(1500));
                // The walk back starts where the first walk ended.
                wire.send(ClientMessage::Move(MoveCommand::Walk(Position { x: from.0, y: from.1 })));
                wire.settle(Duration::from_millis(800));
                watcher.settle(Duration::from_millis(200));
                let to = watcher.seen.iter().rev().find_map(|m| match m {
                    Msg::Server(ServerMessage::PlayerMove(p)) if p.unit_type == 0 && p.unit_id == owner => Some((p.x, p.y)),
                    _ => None,
                });
                eprintln!("ESR DATA {name} visit {visit}: unit {owner}, {from:?} -> {to:?}, {} frames", wire.seen.len());
                let returned = wire.leave();
                let saved = D2rSave::parse_extended(&returned, tables.save_tables()).unwrap();
                assert_eq!(saved.encode_extended(tables.save_tables()).unwrap(), returned, "byte-clean re-encode");
                assert_eq!((saved.skills.ranks.len(), saved.skills.ranks[34]), (35, 3));
                let stats: Vec<_> = saved
                    .items
                    .player
                    .items
                    .iter()
                    .filter_map(|r| item_from_d2r(&r.item, tables.save_tables()).ok())
                    .filter_map(|(item, _)| item.ext)
                    .flat_map(|ext| ext.lists.into_iter().flatten())
                    .filter(|entry| entry.id == stat)
                    .collect();
                assert_eq!(stats, [Stat { id: stat, param: 0, value: 7 }], "the wide stat survives");
                assert!(to.is_some_and(|to| to != from), "another player sees the character walk");
                bytes = returned;
            }
        };
        let result = catch_unwind(AssertUnwindSafe(run));
        eprintln!("ESR {} {name}", if result.is_ok() { "PASS" } else { "FAIL" });
        if result.is_err() {
            failed.push(*name);
        }
    }
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// A hero that stands still after new orders tells its client where, once, with the number of orders behind it.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_finished_walk_is_reported_with_its_order() {
    use d2_gs::d2rloader_frames::Settled;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let bytes = native_starter::create(&mut source, "Walker", 4, false, false, 7, 1_700_000_000).unwrap();
    let mut wire = Wire::connect(address);
    let owner = wire.join("Walker", 4, &bytes, true);
    wire.settle(Duration::from_millis(800));
    let start = wire.position(owner).unwrap();
    let notices = |wire: &Wire| wire.seen.iter().filter_map(|m| match m { Msg::Raw(f) => Settled::from_frame(f), _ => None }).collect::<Vec<_>>();
    assert_eq!(notices(&wire), [], "nothing was ordered yet");
    let walk = |wire: &Wire, dx: i16, dy: i16| wire.send(ClientMessage::Move(MoveCommand::Run(Position { x: start.0.wrapping_add_signed(dx), y: start.1.wrapping_add_signed(dy) })));
    let mut orders = 0;
    // a walk to its end; one that replaces another; one far outside of the town, which stops wherever it can
    for walks in [&[(4, 3)][..], &[(9, 0), (0, 0)], &[(-45, -45)]] {
        wire.seen.clear();
        for &(dx, dy) in walks {
            walk(&wire, dx, dy);
            orders += 1;
            wire.settle(Duration::from_millis(120));
        }
        wire.settle(Duration::from_millis(6000));
        let at = control.debug(json!({"op": "player", "name": "Walker"}));
        let expected = Settled { orders, x: at["x"].as_u64().unwrap() as u16, y: at["y"].as_u64().unwrap() as u16 };
        eprintln!("ESR DATA settled after {walks:?} from {start:?}: {:?}", notices(&wire));
        assert_eq!(notices(&wire), [expected], "{walks:?}");
    }
}

/// Whirlwind goes on and turns while new aims come, and ends without them.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_whirlwind_follows_the_aim_until_it_stops() {
    const WHIRLWIND: u16 = 590;
    const SPIN: u8 = 174;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let bytes = native_starter::create(&mut source, "Spinner", 4, false, false, 7, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    save.skills.ranks[32] = 10;
    for stat in &mut save.stats.stats {
        if matches!(stat.id, 6..=11) {
            stat.value = Some(5000 << 8);
        }
    }
    let bytes = save.encode_extended(tables.save_tables()).unwrap();
    if let Some(out) = std::env::var_os("D2_SERVER_ESR_SAVE_OUT") {
        std::fs::write(out, &bytes).unwrap();
    }
    let mut wire = Wire::connect(address);
    let owner = wire.join("Spinner", 4, &bytes, true);
    control.debug(json!({"op": "warp", "name": "Spinner", "level": 2}));
    wire.settle(Duration::from_millis(600));
    wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill: WHIRLWIND, hand: 0, source: u32::MAX }));
    wire.settle(Duration::from_millis(300));
    let start = wire.position(owner).unwrap();
    // Unit states come as raw frames: opcode, unit type, then the length of a state with stats (0xA8) and the state.
    let state = |wire: &Wire, opcode: u8| wire.seen.iter().filter(|m| match m {
        Msg::Raw(f) => f[0] == opcode && f[1] == 0 && f[if opcode == 0xA8 { 3 } else { 6 }] == SPIN,
        Msg::Server(ServerMessage::EndState(s)) => opcode == 0xA9 && u32::from(s.state) == u32::from(SPIN),
        _ => false,
    }).count();
    wire.seen.clear();
    // Three seconds back and forth, which no single Whirlwind of the base game lasts.
    let mut path = Vec::new();
    for frame in 0..75_u16 {
        let side = if (frame / 25) % 2 == 0 { 12 } else { -12 };
        wire.send(ClientMessage::Cast(CastCommand {
            hand: CastHand::Right, repeat: CastRepeat::Press, stand: false,
            target: CastTarget::Point { x: start.0.wrapping_add_signed(side), y: start.1 },
        }));
        if frame % 5 == 4 {
            path.push(control.debug(json!({"op": "player", "name": "Spinner"}))["x"].as_i64().unwrap() - i64::from(start.0));
        }
        wire.settle(Duration::from_millis(40));
    }
    let (on, off) = (state(&wire, 0xA8), state(&wire, 0xA9));
    wire.settle(Duration::from_millis(900));
    let ended = state(&wire, 0xA9);
    eprintln!("ESR DATA whirlwind: states on {on}, off {off}, after the release {ended}; x from the start {path:?}");
    assert_eq!((on, off, ended), (1, 0, 1), "one spin, over after the release");
    assert!(path[4] >= 8 && path[9] <= 0 && path[14] >= 5, "it turns with every new aim: {path:?}");
}

/// A block as the server writes it: no demons, these summons, no Consume.
fn saved_summons(skills: &[u16]) -> Vec<u8> {
    let mut block = b"EPET\x01\0".to_vec();
    block.push(skills.len() as u8);
    block.extend(skills.iter().flat_map(|skill| skill.to_le_bytes()));
    block.push(0);
    block
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_summons_return_with_their_owner() {
    const VALKYRIE: u16 = 440;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (_host, address) = Host::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    // This player keeps the game open between the visits.
    let watcher_save = native_starter::create(&mut source, "Watcher", 1, false, false, 5, 1_700_000_000).unwrap();
    let mut watcher = Wire::connect(address);
    watcher.join("Watcher", 1, &watcher_save, true);
    let created = native_starter::create(&mut source, "Summoner", 0, false, false, 5, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&created, tables.save_tables()).unwrap();
    save.items.trailing = saved_summons(&[VALKYRIE]);
    // Without the skill nothing comes back, and the save forgets it. With it, the living summon is written again.
    for (rank, kept) in [(5, true), (0, false)] {
        save.skills.ranks.fill(rank);
        let mut wire = Wire::connect(address);
        wire.join("Summoner", 0, &save.encode_extended(tables.save_tables()).unwrap(), false);
        wire.settle(Duration::from_millis(1500));
        let returned = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
        assert_eq!(returned.items.trailing, if kept { saved_summons(&[VALKYRIE]) } else { Vec::new() }, "rank {rank}");
        save.items.trailing = returned.items.trailing;
    }
}

/// `serve-control` with its debug operations: warps, monster spawns and reads of a unit's life.
struct Control {
    host: Host,
    events: Receiver<Value>,
    address: SocketAddr,
}

impl Control {
    fn spawn(game: &Path, mods: &Path) -> (Self, SocketAddr) {
        Self::spawn_with(game, mods, &[])
    }

    fn spawn_with(game: &Path, mods: &Path, options: &[&str]) -> (Self, SocketAddr) {
        Self::spawn_hosting(game, mods, options, Value::Null)
    }

    /// Hosts a game of this difficulty.
    fn spawn_game(game: &Path, mods: &Path, difficulty: &str) -> (Self, SocketAddr) {
        Self::spawn_hosting(game, mods, &[], json!({"name": "Esr", "difficulty": difficulty}))
    }

    fn spawn_hosting(game: &Path, mods: &Path, options: &[&str], hosted: Value) -> (Self, SocketAddr) {
        // A copy of the server can play while the next one builds.
        let server = env::var_os("D2_ESR_PLAY_SERVER").unwrap_or_else(|| env!("CARGO_BIN_EXE_d2-server").into());
        let mut child = Command::new(server)
            .arg("serve-control")
            .args(options)
            .args(["--debug-commands", "--data-dir"])
            .arg(game)
            .arg("--mods-dir")
            .arg(mods)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, events) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str(&line) && sender.send(event).is_err() {
                    return;
                }
            }
        });
        let mut control = Self { host: Host(child), events, address: ([127, 0, 0, 1], 0).into() };
        control.command(json!({"cmd": "host", "listen": "127.0.0.1:0", "seats": 8, "game": hosted}));
        let listening = control.next("listening", LOAD);
        control.address = listening["addr"].as_str().unwrap().parse().unwrap();
        let address = control.address;
        (control, address)
    }

    fn command(&mut self, command: Value) {
        writeln!(self.host.0.stdin.as_mut().unwrap(), "{command}").unwrap();
    }

    fn next(&mut self, wanted: &str, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event = self.events.recv_timeout(left).unwrap_or_else(|e| panic!("no {wanted} event: {e}"));
            assert_ne!(event["event"], "error", "waiting for {wanted}: {event}");
            if event["event"] == wanted {
                return event;
            }
        }
    }

    fn debug(&mut self, operation: Value) -> Value {
        let mut command = json!({"cmd": "debug"});
        command.as_object_mut().unwrap().extend(operation.as_object().unwrap().clone());
        self.command(command);
        self.next("debug", TIMEOUT)
    }

    /// An operation that may be refused, such as one on a monster that is gone.
    fn debug_quietly(&mut self, operation: Value) -> Option<Value> {
        let mut command = json!({"cmd": "debug"});
        command.as_object_mut().unwrap().extend(operation.as_object().unwrap().clone());
        self.command(command);
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let event = self.events.recv_timeout(deadline.saturating_duration_since(Instant::now())).unwrap();
            match event["event"].as_str() {
                Some("debug") => return Some(event),
                Some("error") => return None,
                _ => {}
            }
        }
    }
}

/// Moves the first carried `code` into `body_loc` with `quantity` left, or adds a plain one.
fn equip(save: &mut D2rSave, tables: &NativeTables, code: &str, body_loc: u32, quantity: Option<u16>) {
    let t = tables.save_tables();
    let own = |r: &Record| item_from_d2r(&r.item, t).ok().filter(|(item, _)| item.code_str().trim() == code);
    let items = &mut save.items.player.items;
    let at = items.iter().position(|r| own(r).is_some());
    let (mut item, data) = match at {
        Some(at) => own(&items[at]).unwrap(),
        None => {
            let mut item = amulet(code, 0, 0);
            let ext = item.ext.as_mut().unwrap();
            ext.quality = Quality::Normal(Default::default());
            ext.lists = vec![Vec::new()];
            // Neither base has durability.
            ext.max_dur = Some(0);
            (item, D2rItemData::default())
        }
    };
    (item.mode, item.body_loc, item.x, item.y, item.page) = (MODE_EQUIP, body_loc, 0, 0, 0);
    if quantity.is_some() {
        item.ext.as_mut().unwrap().quantity = quantity.map(Into::into);
    }
    let record = Record { item: d2r_from_item(&item, &data, 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() };
    match at {
        Some(at) => items[at] = record,
        None => {
            items.push(record);
            save.items.player.count += 1;
        }
    }
}

fn saved_quantity(save: &[u8], tables: &NativeTables, code: &str) -> Option<i64> {
    let save = D2rSave::parse_extended(save, tables.save_tables()).unwrap();
    save.items.player.items.iter().filter_map(|r| item_from_d2r(&r.item, tables.save_tables()).ok())
        .find(|(item, _)| item.code_str().trim() == code)
        .map(|(item, _)| item.ext.unwrap().quantity.map_or(-1, |q| q as i64))
}

/// Equips `gear`, attacks a zombie in the Blood Moor `shots` times with `skill` and returns how many attacks
/// took life and the save.
fn attack_zombies(
    control: &mut Control, address: SocketAddr, first: bool, tables: &NativeTables, mut save: D2rSave,
    name: &str, class: u8, gear: &[(&str, u32, Option<u16>)], skill: u16, shots: usize,
) -> (usize, Vec<u8>) {
    for &(code, slot, quantity) in gear {
        equip(&mut save, tables, code, slot, quantity);
    }
    for stat in &mut save.stats.stats {
        match stat.id {
            0 | 2 => stat.value = Some(200),
            6 | 7 => stat.value = Some(5000 << 8),
            _ => {}
        }
    }
    let bytes = save.encode_extended(tables.save_tables()).unwrap();
    let mut wire = Wire::connect(address);
    let _ = wire.join(name, class, &bytes, first);
    control.debug(json!({"op": "warp", "name": name, "level": 2}));
    wire.settle(Duration::from_millis(400));
    wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill, hand: 0x8000, source: u32::MAX }));
    wire.settle(Duration::from_millis(200));
    let mut target: Option<(u64, i64)> = None;
    let mut hits = 0;
    for _ in 0..shots {
        let (guid, before) = match target {
            Some(kept) => kept,
            None => {
                let spawned = control.debug(json!({"op": "spawn-monster", "name": name, "class": 5, "dx": 5, "dy": 0}));
                wire.settle(Duration::from_millis(250));
                (spawned["guid"].as_u64().unwrap(), spawned["life"].as_i64().unwrap())
            }
        };
        wire.send(ClientMessage::Cast(CastCommand {
            hand: CastHand::Left, repeat: CastRepeat::Press, stand: true,
            target: CastTarget::Unit { unit_type: 1, unit_id: guid as u32 },
        }));
        wire.settle(Duration::from_millis(1100));
        let now = control.debug(json!({"op": "monster", "name": name, "guid": guid}))["life"].as_i64().unwrap();
        hits += usize::from(now < before);
        target = (now > 0).then_some((guid, now));
    }
    (hits, wire.leave())
}

/// Hosts ESR, prepares one starter character and runs [`attack_zombies`] with it.
fn ammunition_run(name: &str, class: u8, gear: &[(&str, u32, Option<u16>)], skill: u16, shots: usize) -> (usize, Option<i64>) {
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let bytes = native_starter::create(&mut source, name, class, false, false, 7, 1_700_000_000).unwrap();
    let starter = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    let (hits, save) = attack_zombies(&mut control, address, true, &tables, starter, name, class, gear, skill, shots);
    let code = gear.last().unwrap().0;
    let left = saved_quantity(&save, &tables, code);
    eprintln!("ESR DATA {name}: {shots} attacks with {gear:?}: {hits} hits, {left:?} {code} saved");
    (hits, left)
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_starter_arrows_never_run_out() {
    let (hits, left) = ammunition_run("Archer", 0, &[("sbw", 4, None), ("aq2", 5, Some(1))], 0, 14);
    assert!(hits >= 3, "one arrow keeps hitting");
    assert_eq!(left, Some(1));
}

#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_throwing_knives_never_run_out() {
    let (hits, left) = ammunition_run("Knives", 6, &[("tkf", 4, Some(1))], 2, 14);
    assert!(hits >= 3, "one knife keeps hitting");
    assert_eq!(left, Some(1));
}

/// Thrown potions are not ammunition: they still run out.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_thrown_potions_run_out() {
    let (_, left) = ammunition_run("Potions", 4, &[("opl", 4, Some(3))], 2, 6);
    assert_eq!(left, None, "potions are used up");
}

/// Every step of moving an item reaches the client as a frame it can read, and the item is saved where it was put.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_items_are_picked_up_stored_and_worn() {
    const RIGHT_RING: u32 = 6;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let bytes = native_starter::create(&mut source, "Packer", 1, false, false, 7, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    save.stats.stats.iter_mut().filter(|s| s.id == 12).for_each(|s| s.value = Some(99));
    // An empty backpack, so every cell is free.
    save.items.player.items.clear();
    save.items.player.count = 0;
    let mut wire = Wire::connect(address);
    wire.join("Packer", 1, &save.encode_extended(tables.save_tables()).unwrap(), true);
    control.debug(json!({"op": "warp", "name": "Packer", "level": 2}));
    wire.settle(Duration::from_millis(400));
    let spawned = control.debug(json!({"op": "spawn-item", "name": "Packer", "code": "rin", "quality": "magic", "level": 1}));
    let item = spawned["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    let moved = |wire: &mut Wire, step: &str, command: ClientMessage| {
        wire.seen.clear();
        wire.send(command);
        let action = wire.server(step, |m| match m {
            ServerMessage::ItemWorld(i) if i.item_id == item => Some((0x9C, i.action, i.bits.len())),
            ServerMessage::ItemOwned(i) if i.item_id == item => Some((0x9D, i.action, i.bits.len())),
            _ => None,
        });
        eprintln!("ESR DATA {step}: {action:x?}");
        wire.settle(Duration::from_millis(400));
    };
    moved(&mut wire, "lift from the ground", ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
    moved(&mut wire, "store", ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: item, x: 9, y: 0, page: 0 }));
    moved(&mut wire, "lift from the backpack", ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: item }));
    moved(&mut wire, "wear", ClientMessage::ItemToBody(c2s::ItemToBody { item_id: item, body_loc: RIGHT_RING }));
    let saved = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
    let worn = saved.items.player.items.iter().filter_map(|r| item_from_d2r(&r.item, tables.save_tables()).ok())
        .any(|(i, _)| i.code_str().trim() == "rin" && (i.mode, i.body_loc) == (MODE_EQUIP, RIGHT_RING));
    assert!(worn, "the ring is saved on the right hand");
}

/// A level 60 Sorceress in town with 100,000 gold, on a host with debug operations.
fn rich_sorceress(name: &str) -> (Control, Wire, NativeTables) {
    sorceress_with(name, |_| {})
}

fn sorceress_with(name: &str, edit: impl FnOnce(&mut D2rSave)) -> (Control, Wire, NativeTables) {
    sorceress_in(&required("D2_SERVER_ESR_MODS_DIR"), name, edit)
}

fn sorceress_in(mods: &Path, name: &str, edit: impl FnOnce(&mut D2rSave)) -> (Control, Wire, NativeTables) {
    hero_in(mods, name, 1, edit, Wire::connect)
}

fn hero_over(name: &str, class: u8, edit: impl FnOnce(&mut D2rSave), open: impl FnOnce(SocketAddr) -> Wire) -> (Control, Wire, NativeTables) {
    hero_in(&required("D2_SERVER_ESR_MODS_DIR"), name, class, edit, open)
}

fn hero_in(mods: &Path, name: &str, class: u8, edit: impl FnOnce(&mut D2rSave), open: impl FnOnce(SocketAddr) -> Wire) -> (Control, Wire, NativeTables) {
    let game = required("D2_SERVER_TEST_DATA_D2R");
    let (control, address) = Control::spawn(&game, mods);
    let _server_mods = init_server_mods(Some(mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let _ = d2_tables::settings::install_from(&mods.join("esr"));
    let bytes = native_starter::create(&mut source, name, class, false, false, 7, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    for stat in &mut save.stats.stats {
        match stat.id {
            12 => stat.value = Some(60),
            0 => stat.value = Some(75),
            _ => {}
        }
    }
    save.stats.stats.retain(|s| ![4, 14].contains(&s.id));
    let model = save.stats.stats[0].clone();
    for (id, value) in [(4, 50), (14, 100_000)] {
        let mut stat = model.clone();
        (stat.id, stat.value) = (id, Some(value));
        save.stats.stats.push(stat);
    }
    save.stats.stats.sort_by_key(|s| s.id);
    edit(&mut save);
    let save = save.encode_extended(tables.save_tables()).unwrap();
    // For trying the same character in the graphical client (`tools/esr-client.py`, `ESR_SAVE`).
    if let Some(out) = std::env::var_os("D2_SERVER_ESR_SAVE_OUT") {
        std::fs::write(out, &save).unwrap();
    }
    let mut wire = open(address);
    wire.join(name, class, &save, true);
    wire.settle(Duration::from_millis(500));
    (control, wire, tables)
}

impl Wire {
    fn say(&self, text: &str) {
        self.send(ClientMessage::Chat(c2s::Chat { chat_type: 1, message: text.as_bytes().to_vec(), ..Default::default() }));
    }

    /// What the host answers to a command in the chat.
    fn command(&mut self, text: &str) -> String {
        let is_answer = |m: &Msg| matches!(m, Msg::Server(ServerMessage::Chat(_)));
        self.seen.retain(|m| !is_answer(m));
        self.say(text);
        // A busy PC can take longer to answer.
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !self.seen.iter().any(is_answer) {
            self.settle(Duration::from_millis(500));
        }
        let answers = self.seen.iter().filter_map(|m| match m {
            Msg::Server(ServerMessage::Chat(chat)) => Some(String::from_utf8_lossy(&chat.message).trim_end_matches('\0').to_owned()),
            _ => None,
        });
        answers.collect::<Vec<_>>().join("\n")
    }

    /// The host may close the connection before it has read everything.
    fn raw(&self, packet: &[u8]) {
        let _ = self.writer.lock().unwrap().write_all(packet);
    }

    /// Greets the vendor `class`, placed beside the player, and picks an entry of the menu.
    fn open_npc(&mut self, control: &mut Control, name: &str, class: u16, action: u32) -> u32 {
        let spawned = control.debug(json!({"op": "spawn-monster", "name": name, "class": class, "dx": 3, "dy": 0}));
        let npc = spawned["guid"].as_u64().unwrap() as u32;
        self.settle(Duration::from_millis(500));
        self.talk(npc, action);
        npc
    }

    fn talk(&mut self, npc: u32, action: u32) {
        self.send(ClientMessage::Interact(c2s::Interact { unit_type: 1, unit_id: npc }));
        self.send(ClientMessage::NpcInit(c2s::NpcInit { unit_type: 1, unit_id: npc }));
        self.settle(Duration::from_millis(300));
        self.seen.clear();
        self.send(ClientMessage::NpcTrade(c2s::NpcTrade { action, npc_id: npc, item_id: 0 }));
        self.settle(Duration::from_millis(600));
    }

    /// The items that came with `action` since the last clear.
    fn items(&self, action: u8) -> Vec<u32> {
        self.seen.iter().filter_map(|m| match m {
            Msg::Server(ServerMessage::ItemWorld(i)) if i.action == action => Some(i.item_id),
            _ => None,
        }).collect()
    }
}

fn saved_stat(save: &D2rSave, id: u16) -> i64 {
    save.stats.stats.iter().find(|s| u32::from(s.id) == u32::from(id)).and_then(|s| s.value).map_or(0, |v| v as i64)
}

/// ESR turns on D2RLoader's reset shortcut: `/respec` gives the points back to any player.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_players_reset_their_points() {
    let (_control, mut wire, tables) = rich_sorceress("Resetter");
    wire.say("/respec");
    wire.settle(Duration::from_millis(600));
    let saved = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
    eprintln!("ESR DATA respec: strength {}, points {}", saved_stat(&saved, 0), saved_stat(&saved, 4));
    assert!(saved_stat(&saved, 0) < 75, "strength is back at its start");
    assert_eq!(saved_stat(&saved, 0) + saved_stat(&saved, 4), 125, "every point is returned");
}

/// Hiring again puts what the old mercenary wore on the ground.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_replaced_mercenary_returns_the_equipment() {
    const HEAD: u8 = 1;
    let (mut control, mut wire, _) = rich_sorceress("Hirer");
    let npc = wire.open_npc(&mut control, "Hirer", 0x96, 3);
    let offers: Vec<u16> = wire.seen.iter().filter_map(|m| match m { Msg::Server(ServerMessage::MercForHire(h)) => Some(h.name_id), _ => None }).collect();
    assert!(offers.len() > 1, "Kashya offers {} rogues", offers.len());
    let hire = |wire: &mut Wire, name: u16| {
        wire.seen.clear();
        let mut packet = vec![0x36];
        packet.extend(npc.to_le_bytes());
        packet.extend(u32::from(name).to_le_bytes());
        wire.raw(&packet);
        wire.settle(Duration::from_millis(800));
        let result = wire.seen.iter().find_map(|m| match m { Msg::Server(ServerMessage::NpcTransaction(t)) => Some(t.result), _ => None });
        eprintln!("ESR DATA hire {name}: result {result:?}");
    };
    hire(&mut wire, offers[0]);
    // Nothing is picked up while an NPC's window is open.
    let close = || ClientMessage::NpcCancel(c2s::NpcCancel { unit_type: 1, unit_id: npc });
    wire.send(close());
    let cap = control.debug(json!({"op": "spawn-item", "name": "Hirer", "code": "cap", "quality": "normal", "level": 1}))["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: cap, to_cursor: 1 }));
    wire.settle(Duration::from_millis(400));
    wire.seen.clear();
    wire.raw(&[0x61, HEAD, 0]);
    wire.settle(Duration::from_millis(400));
    let worn = wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::ItemOwned(_))));
    assert!(worn, "the rogue wears the cap");
    wire.talk(npc, 3);
    hire(&mut wire, offers[1]);
    let dropped = [0u8, 2].map(|action| wire.items(action)).concat();
    eprintln!("ESR DATA the first rogue left {dropped:?}");
    assert_eq!(dropped.len(), 1, "the cap lies on the ground");
    wire.send(close());
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: dropped[0], to_cursor: 1 }));
    wire.seen.clear();
    wire.settle(Duration::from_millis(500));
    assert!(wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::ItemWorld(i)) if i.item_id == dropped[0])), "it can be picked up");
}

/// ESR widens gold pickup to 15 percent of 50 subtiles. The hero takes a pile 6 away without a step towards it.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_gold_is_picked_up_from_farther_away() {
    let (_control, mut wire, tables) = rich_sorceress("Miser");
    let owner = wire.seen.iter().find_map(|m| match m {
        Msg::Server(ServerMessage::Reassign(p)) if p.unit_type == 0 => Some(p.unit_id),
        _ => None,
    }).expect("the hero's place");
    let from = wire.position(owner).unwrap();
    wire.seen.clear();
    wire.send(ClientMessage::DropGold(c2s::DropGold { unit_id: owner, gold: 500 }));
    wire.settle(Duration::from_millis(500));
    let pile = wire.items(0).into_iter().chain(wire.items(2)).next().expect("a gold pile");
    wire.send(ClientMessage::Move(MoveCommand::Walk(Position { x: from.0 + 6, y: from.1 })));
    wire.settle(Duration::from_millis(2500));
    let away = wire.position(owner).unwrap();
    assert!(away.0.abs_diff(from.0).max(away.1.abs_diff(from.1)) >= 5, "{from:?} -> {away:?}");
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: pile, to_cursor: 0 }));
    wire.settle(Duration::from_millis(1500));
    assert_eq!(wire.position(owner), Some(away), "no walk to the pile");
    let saved = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
    assert_eq!(saved_stat(&saved, 14), 100_000, "the dropped gold is back");
}

/// The stash updates so far, and the bytes they took.
fn stash_updates(wire: &mut Wire, inbox: &mut Inbox) -> (Vec<Update>, usize) {
    let (mut out, mut size) = (Vec::new(), 0);
    let mut i = 0;
    while i < wire.seen.len() {
        if matches!(&wire.seen[i], Msg::Raw(f) if matches!(f[0], d2_gs::stash::CHUNK | d2_gs::stash::CONTROL)) {
            let Some(Msg::Raw(frame)) = wire.seen.remove(i) else { unreachable!() };
            size += frame.len();
            out.extend(inbox.push(&frame).unwrap());
        } else {
            i += 1;
        }
    }
    (out, size)
}

/// The next state of the stash after the answer to an action, if there was one.
fn next_stash(wire: &mut Wire, inbox: &mut Inbox) -> (Option<bool>, Snapshot, usize) {
    let deadline = Instant::now() + TIMEOUT;
    let (mut accepted, mut total) = (None, 0);
    loop {
        let (got, size) = stash_updates(wire, inbox);
        total += size;
        for update in got {
            match update {
                Update::Result { accepted: ok, .. } => accepted = Some(ok),
                Update::Snapshot(snapshot) => return (accepted, snapshot, total),
                Update::Rewards { .. } => {}
            }
        }
        if accepted == Some(false) {
            panic!("the action was refused");
        }
        assert!(Instant::now() < deadline, "no snapshot");
        wire.settle(Duration::from_millis(5));
    }
}

/// Walks to the stash of the town and opens it.
fn open_stash(wire: &mut Wire, owner: u32) {
    let (id, x, y) = wire.seen.iter().find_map(|m| match m {
        Msg::Server(ServerMessage::WorldObject(o)) if o.object == 0x10b => Some((o.unit_id, o.x, o.y)),
        _ => None,
    }).expect("the stash is in sight");
    eprintln!("ESR DATA stash object {id} at {x},{y}, hero {:?}", wire.position(owner));
    {
        let (dx, dy) = (2, 2);
        wire.send(ClientMessage::Move(MoveCommand::Run(Position { x: x + dx, y: y + dy })));
        wire.settle(Duration::from_millis(2500));
        wire.send(ClientMessage::Interact(c2s::Interact { unit_type: 2, unit_id: id }));
        wire.seen.retain(|m| matches!(m, Msg::Raw(f) if matches!(f[0], d2_gs::stash::CHUNK | d2_gs::stash::CONTROL)));
        wire.settle(Duration::from_millis(300));
        wire.server("the open stash", |m| matches!(m, ServerMessage::TradeAction(t) if t.action == 16).then_some(()));
    }
}

/// A stash with every one of its 1,000 shared tabs full: it loads, a rune goes into the last tab and out again,
/// gold too, each answer carries only what changed, and the time of an action stays small.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_thousand_shared_tabs_are_used() {
    use d2_gs::stash::{Action, Request, Slot, Tab, upload_frames};
    use d2_save::stash::Stash;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (_control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let t = tables.save_tables();
    let hero = native_starter::create(&mut source, "Hoarder", 1, false, false, 7, 1_700_000_000).unwrap();
    let mut hero = D2rSave::parse_extended(&hero, t).unwrap();
    // An empty backpack, so every cell is free.
    hero.items.player.items.clear();
    hero.items.player.count = 0;
    let coupon = |level, x| {
        let mut item = amulet("01c", 0, 1);
        (item.x, item.y, item.page) = (x, 0, 1);
        let ext = item.ext.as_mut().unwrap();
        (ext.ilvl, ext.quality) = (level, Quality::Normal(Default::default()));
        Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() }
    };
    let mut cube = coupon(1, 0);
    let mut plain = amulet("box", 0, 1);
    (plain.x, plain.y, plain.page) = (0, 1, 1);
    let ext = plain.ext.as_mut().unwrap();
    (ext.quality, ext.lists) = (Quality::Normal(Default::default()), vec![Vec::new()]);
    cube.item = d2r_from_item(&plain, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap();
    hero.items.player.items = vec![coupon(40, 0), coupon(70, 1), cube];
    hero.items.player.count = 3;
    let hero = hero.encode_extended(t).unwrap();
    let ring = |x: u32, y: u32| {
        let mut item = amulet("rin", 0, 1);
        (item.x, item.y, item.page) = (x as _, y as _, 5);
        item.ext.as_mut().unwrap().seed = 1 + x + 16 * y;
        Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() }
    };
    let mut stash = Stash::empty_for(D2RLOADER_VERSION);
    assert!(stash.reach(999));
    let full: Vec<Record> = (0..16 * 13).map(|i| ring(i % 16, i / 16)).collect();
    for page in &mut stash.pages {
        page.items.clone_from(&full);
        page.gold = 10;
    }
    let material = |code: &str, count| {
        let mut item = coupon(1, 0).item;
        if code != "01c" {
            let mut plain = amulet(code, 0, 1);
            plain.flags |= d2_items::item_codec::F_COMPACT;
            plain.ext = None;
            (plain.x, plain.y) = (0, 0);
            item = d2r_from_item(&plain, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap();
        }
        let at = item.stored.as_mut().unwrap();
        (at.page, at.x, at.y) = (5, 0, 0);
        d2_save::stash::set_stack_count(&mut item, Some(count)).unwrap();
        Record { item, socketed: Vec::new() }
    };
    stash.materials.items = vec![material("gcv", 13), material("01c", 7), material("skc", 2), material("rvs", 5)];
    // room for the ring that travels
    stash.pages[998].items.pop();
    let bytes = stash.encode_native(t).unwrap();
    eprintln!("ESR DATA stash: {} bytes", bytes.len());

    let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
    let started = Instant::now();
    let owner = wire.join_with("Hoarder", 1, upload_frames(&hero, &bytes, 0).unwrap(), true);
    let mut inbox = Inbox::after_upload(&bytes);
    let (_, first, size) = next_stash(&mut wire, &mut inbox);
    eprintln!("ESR DATA joined with it after {:?}; first snapshot {size} bytes", started.elapsed());
    assert_eq!(first.stash, bytes);

    // to the stash in the town, and open it
    wire.settle(Duration::from_millis(800));
    open_stash(&mut wire, owner);

    let mut generation = first.generation;
    while let (Some(Update::Snapshot(s)), _) = { let (mut got, n) = stash_updates(&mut wire, &mut inbox); (got.pop(), n) } {
        generation = s.generation;
    }
    let mut last = first.stash;
    let (from, to) = (Slot { tab: Tab::Shared(500), x: 4, y: 5 }, Slot { tab: Tab::Shared(998), x: 15, y: 12 });
    let bag = Slot { tab: Tab::Backpack, x: 9, y: 3 };
    let actions = [
        Action::Move { from, to: bag, count: 0 },
        Action::Move { from: bag, to, count: 0 },
        Action::Gold { tab: Tab::Shared(999), amount: -10 },
        Action::Gold { tab: Tab::Shared(700), amount: 10 },
        Action::Sort { tab: Tab::Shared(500) },
    ];
    for (nonce, action) in (1..).zip(actions) {
        let sent = Instant::now();
        wire.raw(&Request { nonce, generation, action }.encode().unwrap());
        let (accepted, snapshot, size) = next_stash(&mut wire, &mut inbox);
        eprintln!("ESR DATA {action:?}: {accepted:?} after {:?}, {size} bytes", sent.elapsed());
        assert_eq!(accepted, Some(true));
        assert!(size < 20_000 && snapshot.stash != last, "only the change travels");
        (generation, last) = (snapshot.generation, snapshot.stash);
    }
    // Materials: two coupons of different levels share a stack, stacks turn into other tiers.
    let codes: Vec<String> = ["weapons", "armor", "misc"].iter().flat_map(|name| {
        let text = std::fs::read(mods.join(format!("esr/data/global/excel/{name}.txt"))).unwrap();
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut rows = text.lines().map(|line| line.split('\t').map(str::to_owned).collect::<Vec<_>>());
        let at = rows.next().unwrap().iter().position(|cell| cell == "code").unwrap();
        rows.filter(|row| row[0] != "Expansion").map(|row| row[at].clone()).collect::<Vec<_>>()
    }).collect();
    let class = |code: &str| codes.iter().position(|c| c == code).unwrap() as u16;
    let counts = |stash: &[u8]| -> Vec<(String, u32)> {
        let mut counts: Vec<_> = Stash::parse_native(stash, t).unwrap().materials.projection().unwrap().iter()
            .map(|e| (String::from_utf8_lossy(&e.code).trim_end().to_owned(), e.count)).collect();
        counts.sort();
        counts
    };
    let bag = Slot { tab: Tab::Backpack, x: 5, y: 2 };
    let actions = [
        Action::DepositAll,
        Action::Convert { class: class("gcv"), down: false, all: true },
        Action::Convert { class: class("01c"), down: false, all: false },
        Action::Convert { class: class("skc"), down: true, all: false },
        Action::ToBelt { class: class("rvs"), count: 3 },
        Action::ToCube { class: class("rvs"), count: 1 },
        Action::Move { from: Slot::material(class("01c")), to: bag, count: 1 },
        Action::Move { from: to, to: Slot { tab: Tab::Backpack, x: 9, y: 3 }, count: 0 },
        // The coupon and the potion in the cube go back to their stacks, the ring to the first tab with room.
        Action::Transfer { everything: true },
    ];
    for (nonce, action) in (10..).zip(actions) {
        wire.raw(&Request { nonce, generation, action }.encode().unwrap());
        let (accepted, snapshot, _) = next_stash(&mut wire, &mut inbox);
        eprintln!("ESR DATA {action:?}: {:?}", counts(&snapshot.stash));
        assert_eq!(accepted, Some(true));
        (generation, last) = (snapshot.generation, snapshot.stash);
    }
    let mut end = counts(&last);
    let rolled = end.iter().position(|(code, _)| !["01c", "gcv", "gfv", "skc", "rvs"].contains(&code.as_str())).expect("an exceptional coupon");
    assert_eq!(end[rolled].1, 1);
    end.remove(rolled);
    let count = |code: &str| end.iter().find(|(c, _)| c == code).map_or(0, |&(_, count)| count);
    assert_eq!(["01c", "gcv", "gfv", "skc", "rvs"].map(count), [4, 1, 4, 1, 2]);
    wire.settle(Duration::from_millis(300));
    let end = Stash::parse_native(&last, t).unwrap();
    assert_eq!([500, 998].map(|i| end.pages[i].items.len()), [208, 207]);
    assert_eq!([999, 700].map(|i: usize| end.pages[i].gold), [0, 20]);
}

/// Waypoints open for a hero who comes near them, once each, and light up for all to see.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_waypoints_open_in_passing() {
    let (mut control, mut wire, _) = rich_sorceress("Miser");
    let found = |wire: &Wire| wire.seen.iter().filter_map(|m| match m {
        Msg::Server(ServerMessage::GameEvent(e)) if e.event_type == d2_gs::d2gs_events::WAYPOINT_FOUND => Some(e.payload[1]),
        _ => None,
    }).collect::<Vec<_>>();
    let levels = [3u8, 4, 5, 6, 27, 29, 32, 35];
    let mut visit = || {
        wire.seen.clear();
        for level in levels {
            control.debug(json!({"op": "warp", "name": "Miser", "level": level}));
            wire.settle(Duration::from_millis(900));
        }
        found(&wire)
    };
    let (first, again) = (visit(), visit());
    eprintln!("ESR DATA waypoints opened in passing: {first:?}, then {again:?}");
    assert!(!first.is_empty() && first.iter().all(|level| levels.contains(level)));
    assert!(again.is_empty(), "each only once");
}

/// A treasure goblin that is left alone opens a portal after 25 seconds and is gone 5 seconds later.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_treasure_goblins_leave_through_a_portal() {
    const GOBLIN: i32 = 1120;
    const PORTAL: u16 = 189;
    let (mut control, mut wire, _) = rich_sorceress("Greedy");
    control.debug(json!({"op": "warp", "name": "Greedy", "level": 2}));
    wire.settle(Duration::from_millis(500));
    let spawned = control.debug(json!({"op": "spawn-monster", "name": "Greedy", "class": GOBLIN, "dx": 6, "dy": 0}));
    let guid = spawned["guid"].as_u64().unwrap() as u32;
    wire.seen.clear();
    let (mut portal, mut ran) = (None, false);
    for second in 0..45 {
        wire.settle(Duration::from_secs(1));
        // The control reports an error for a monster that is gone.
        if portal.is_none() {
            let goblin = control.debug(json!({"op": "monster", "name": "Greedy", "guid": guid}));
            ran |= [&goblin["x"], &goblin["y"]] != [&spawned["x"], &spawned["y"]];
        }
        portal = portal.or_else(|| {
            let id = wire.seen.iter().find_map(|m| match m {
                Msg::Server(ServerMessage::WorldObject(o)) if o.object == PORTAL => Some(o.unit_id),
                _ => None,
            })?;
            eprintln!("ESR DATA portal {id} after {second} s");
            Some(id)
        });
        let removed = |kind: u8, id: u32| wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::RemoveUnit(o)) if o.unit_type == kind && o.unit_id == id));
        if let Some(id) = portal && removed(1, guid) && removed(2, id) {
            eprintln!("ESR DATA goblin and portal gone after {second} s, moved: {ran}");
            assert!(ran);
            return;
        }
        if second == 44 {
            panic!("portal {portal:?}, removed {:?}", removed(1, guid));
        }
    }
}

/// Points come with the token and the level, perks are learned row by row and given back for respec points, and
/// everything is on the save.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_specializations_are_learned_and_saved() {
    let own = |save: &[u8], tables: &NativeTables| {
        let save = D2rSave::parse_extended(save, tables.save_tables()).unwrap();
        [926u16, 927, 928, 930, 946, 237].map(|id| save.stats.stats.iter().find(|s| s.id == id).and_then(|s| s.value).unwrap_or(0))
    };
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (_host, address) = Host::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let _ = d2_tables::settings::install_from(&mods.join("esr"));
    let mut save = native_starter::create(&mut source, "Learner", 1, false, false, 7, 1_700_000_000).unwrap();
    assert_eq!(own(&save, &tables), [0, 0, 0, 0, 0, 5], "a new character has five respecs");
    // This player keeps the game open between the visits.
    let starter = native_starter::create(&mut source, "Watcher", 1, false, false, 5, 1_700_000_000).unwrap();
    let mut watcher = Wire::connect(address);
    watcher.join("Watcher", 1, &starter, true);
    let play = |save: &[u8], says: &[&str]| {
        let mut wire = Wire::connect(address);
        wire.join("Learner", 1, save, false);
        wire.settle(Duration::from_millis(500));
        for text in says {
            wire.say(text);
            wire.settle(Duration::from_millis(400));
        }
        wire.leave()
    };
    save = play(&save, &["/perk 927"]);
    assert_eq!(own(&save, &tables), [0, 0, 0, 0, 0, 5], "locked without the token");
    let mut parsed = D2rSave::parse_extended(&save, tables.save_tables()).unwrap();
    // The specializations' token and, for a look at the ascendancies, an orb and all soulstones.
    for (id, value) in [(942, 1), (1066, 10), (1067, 1)] {
        let mut stat = parsed.stats.stats[0].clone();
        (stat.id, stat.value) = (id, Some(value));
        parsed.stats.stats.push(stat);
    }
    parsed.stats.stats.iter_mut().find(|s| s.id == 12).unwrap().value = Some(60);
    parsed.head.header.level = 60;
    parsed.stats.stats.sort_by_key(|s| s.id);
    save = parsed.encode_extended(tables.save_tables()).unwrap();
    // `tools/esr-client.py` can play this character (`ESR_SAVE`).
    if let Some(path) = std::env::var_os("D2_ESR_SAVE_OUT") {
        std::fs::write(path, &save).unwrap();
    }
    save = play(&save, &["/perk 930", "/perk 927", "/perk 928", "/perk 946", "/perk 930"]);
    assert_eq!(own(&save, &tables), [1, 1, 0, 1, 0, 5], "three points at level 60, one perk per row, one specialization");
    save = play(&save, &["/perk -927", "/perk -930", "/perk -927"]);
    assert_eq!(own(&save, &tables), [2, 1, 0, 0, 0, 0], "the deepest row first, for five respecs");
}

/// The orb opens the choice, tiers come from soulstones and bosses, their bonuses count like an item's, and giving
/// the ascendancy up takes everything back.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_ascendancies_grow_and_can_be_given_up() {
    const STRENGTH: u32 = 0;
    const CLASS_SKILLS: (u32, u32) = (83, 1);
    let name = "Climber";
    let (mut control, mut wire, tables) = rich_sorceress(name);
    let stat = |control: &mut Control, wire: &mut Wire, (id, param): (u32, u32)| {
        wire.settle(Duration::from_millis(700));
        control.debug(json!({"op": "stat", "name": name, "stat": id, "param": param}))["value"].as_i64().unwrap()
    };
    let give = |control: &mut Control, wire: &mut Wire, code: &str| {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": code, "quality": "normal", "level": 60}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
        item
    };
    let (strength, skills) = (stat(&mut control, &mut wire, (STRENGTH, 0)), stat(&mut control, &mut wire, CLASS_SKILLS));
    wire.say("/ascend 1");
    assert_eq!(stat(&mut control, &mut wire, (1064, 0)), 0, "the orb comes first");
    let orb = give(&mut control, &mut wire, "u16");
    let at = control.debug(json!({"op": "player", "name": name}));
    let [x, y] = [&at["x"], &at["y"]].map(|v| v.as_u64().unwrap() as u32);
    wire.send(ClientMessage::UseItem(c2s::UseItem { item_id: orb, x, y }));
    assert_eq!(stat(&mut control, &mut wire, (1067, 0)), 1);
    wire.say("/ascend 1");
    assert_eq!(stat(&mut control, &mut wire, (1064, 0)), 1);
    assert_eq!(stat(&mut control, &mut wire, (STRENGTH, 0)), strength + 60);
    assert_eq!(stat(&mut control, &mut wire, CLASS_SKILLS), skills + 1);
    // Two soulstones are counted and gone. The tenth would give the fourth tier.
    for _ in 0..2 {
        give(&mut control, &mut wire, "u19");
    }
    assert_eq!(stat(&mut control, &mut wire, (1066, 0)), 2);
    // Nihlathak counts in Hell only, a map boss everywhere.
    control.debug(json!({"op": "warp", "name": name, "level": 2}));
    wire.settle(Duration::from_millis(500));
    for (class, progress) in [(526, 0x41), (973, 0x51)] {
        let boss = control.debug(json!({"op": "spawn-monster", "name": name, "class": class, "dx": 12, "dy": 0}))["guid"].clone();
        control.debug(json!({"op": "kill", "name": name, "guid": boss}));
        assert_eq!(stat(&mut control, &mut wire, (1065, 0)), progress, "after monster {class}");
    }
    assert_eq!(stat(&mut control, &mut wire, CLASS_SKILLS), skills + 4);
    wire.say("/ascend 0");
    assert_eq!([(1064, 0), (1065, 0), (1066, 0), (1067, 0)].map(|id| stat(&mut control, &mut wire, id)), [0, 0x40, 0, 0]);
    assert_eq!([(STRENGTH, 0), CLASS_SKILLS].map(|id| stat(&mut control, &mut wire, id)), [strength, skills]);
    let save = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
    assert_eq!(save.stats.stats.iter().find(|s| s.id == 1065).and_then(|s| s.value), Some(0x40), "on the save");
}

/// Potions and the Alchemist: an elixir's effect grows with the others, a kept potion is still there, and an item
/// whose usage condition fails is not used.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_alchemist_perks_change_potions() {
    const DAMAGE: u32 = 25;
    const ALL_SKILLS: u32 = 127;
    let name = "Brewer";
    let (mut control, mut wire, _tables) = rich_sorceress(name);
    let stat = |control: &mut Control, wire: &mut Wire, id: u32, set: Option<i32>| {
        wire.settle(Duration::from_millis(500));
        control.debug(json!({"op": "stat", "name": name, "stat": id, "set": set}))["value"].as_i64().unwrap()
    };
    let take = |control: &mut Control, wire: &mut Wire, code: &str| {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": code, "quality": "normal", "level": 60}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
        item
    };
    let drink = |control: &mut Control, wire: &mut Wire, item_id: u32| {
        let at = control.debug(json!({"op": "player", "name": name}));
        let [x, y] = [&at["x"], &at["y"]].map(|v| v.as_u64().unwrap() as u32);
        wire.send(ClientMessage::UseItem(c2s::UseItem { item_id, x, y }));
    };
    control.debug(json!({"op": "warp", "name": name, "level": 2}));
    wire.settle(Duration::from_millis(500));
    // Without the perk the Elixir of Reincarnation cannot be used.
    let elixir = take(&mut control, &mut wire, "35p");
    drink(&mut control, &mut wire, elixir);
    assert_eq!(stat(&mut control, &mut wire, 944, None), 0);
    stat(&mut control, &mut wire, 939, Some(1));
    drink(&mut control, &mut wire, elixir);
    assert_eq!(stat(&mut control, &mut wire, 944, None), 1);
    // An elixir alone, then two running ones. The Reincarnation is not counted.
    let slaughter = take(&mut control, &mut wire, "05p");
    let before = stat(&mut control, &mut wire, DAMAGE, None);
    drink(&mut control, &mut wire, slaughter);
    let plain = stat(&mut control, &mut wire, DAMAGE, None) - before;
    assert!(plain > 100, "{plain}");
    let skill = take(&mut control, &mut wire, "02p");
    drink(&mut control, &mut wire, skill);
    assert!(stat(&mut control, &mut wire, ALL_SKILLS, None) > 0);
    stat(&mut control, &mut wire, 935, Some(1));
    assert_eq!(stat(&mut control, &mut wire, DAMAGE, None) - before, plain * 110 / 100);
    // Bottomless Vials keeps a healing potion, and it can be used again.
    let potion = take(&mut control, &mut wire, "hp5");
    stat(&mut control, &mut wire, 940, Some(1));
    for _ in 0..2 {
        wire.seen.clear();
        drink(&mut control, &mut wire, potion);
        wire.settle(Duration::from_millis(500));
        let removed = wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::ItemOwned(i)) if i.item_id == potion));
        assert!(!removed, "the potion stays");
    }
}

/// A crafting perk works from the moment it is learned until it is given up, on what is already worn.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_blacksmith_perks_raise_worn_items() {
    const EXTENDED_REACH: u32 = 957;
    const UNBREAKABLE: u32 = 956;
    let name = "Smith";
    const BODY: u32 = 3;
    let (mut control, mut wire, _) = rich_sorceress(name);
    let armor = control.debug(json!({"op": "spawn-item", "name": name, "code": "rng", "quality": "normal", "level": 1}))["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: armor, to_cursor: 1 }));
    wire.settle(Duration::from_millis(400));
    wire.send(ClientMessage::ItemToBody(c2s::ItemToBody { item_id: armor, body_loc: BODY }));
    wire.settle(Duration::from_millis(400));
    let mut stat = |id: u32, set: Option<i32>| {
        let mut request = json!({"op": "stat", "name": name, "stat": id, "param": 0});
        if let Some(value) = set {
            request["set"] = value.into();
        }
        let value = control.debug(request)["value"].as_i64().unwrap();
        wire.settle(Duration::from_millis(300));
        value
    };
    assert_eq!([stat(516, None), stat(1012, None)], [0, 0]);
    stat(EXTENDED_REACH, Some(1));
    stat(UNBREAKABLE, Some(1));
    let durability = stat(1012, None);
    assert_eq!(stat(516, None), 25);
    assert!((1..=20).contains(&durability), "{durability}");
    stat(EXTENDED_REACH, Some(0));
    assert_eq!([stat(516, None), stat(1012, None)], [0, durability]);
    // A raised item comes again with its new numbers, and once.
    const MITHRIL: u32 = 947;
    stat(MITHRIL, Some(1));
    stat(MITHRIL, Some(1));
    let sent = wire.seen.iter().filter(|m| matches!(m, Msg::Server(ServerMessage::ItemOwned(i)) if i.item_id == armor)).count();
    assert!((2..=5).contains(&sent), "{sent}");
    println!("ESR PASS blacksmith: +{durability}% damage from worn durability");
}

/// Mass Dig comes and goes with its perk. An artefact casts its skill once, outside town, and then cools down.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_archaeologist_perks_give_skills() {
    const MASS_DIG_SKILL: u32 = 1566;
    const ARTEFACTS: u32 = 990;
    let name = "Digger";
    let (mut control, mut wire, _tables) = rich_sorceress(name);
    let stat = |control: &mut Control, wire: &mut Wire, id: u32, param: u32, set: Option<i32>| {
        wire.settle(Duration::from_millis(400));
        control.debug(json!({"op": "stat", "name": name, "stat": id, "param": param, "set": set}))["value"].as_i64().unwrap()
    };
    let level = |control: &mut Control, wire: &mut Wire| stat(control, wire, 97, MASS_DIG_SKILL, None);
    assert_eq!(level(&mut control, &mut wire), 0);
    stat(&mut control, &mut wire, 989, 0, Some(1));
    assert_eq!(level(&mut control, &mut wire), 1);
    stat(&mut control, &mut wire, 989, 0, Some(0));
    assert_eq!(level(&mut control, &mut wire), 0);
    stat(&mut control, &mut wire, ARTEFACTS, 0, Some(1));
    let take = |control: &mut Control, wire: &mut Wire| {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": "aa3", "quality": "normal", "level": 60}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
        item
    };
    let used = |control: &mut Control, wire: &mut Wire, item_id: u32| {
        let at = control.debug(json!({"op": "player", "name": name}));
        let [x, y] = [&at["x"], &at["y"]].map(|v| v.as_u64().unwrap() as u32);
        wire.seen.clear();
        wire.send(ClientMessage::UseItem(c2s::UseItem { item_id, x, y }));
        wire.settle(Duration::from_millis(500));
        wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::ItemOwned(i)) if i.item_id == item_id))
    };
    let first = take(&mut control, &mut wire);
    assert!(!used(&mut control, &mut wire, first), "in town");
    control.debug(json!({"op": "warp", "name": name, "level": 2}));
    let before = stat(&mut control, &mut wire, 398, 0, None);
    assert!(used(&mut control, &mut wire, first));
    assert_eq!(stat(&mut control, &mut wire, 398, 0, None) - before, 200);
    let second = take(&mut control, &mut wire);
    assert!(!used(&mut control, &mut wire, second), "cooling down");
}

/// Writes a character with items worth a look in the graphical client to the file `D2_ESR_SHOW_OUT`.
#[test]
#[ignore = "needs the ESR data"]
fn show_character_for_the_client() {
    let Some(path) = std::env::var_os("D2_ESR_SHOW_OUT") else { return };
    let name = "Showy";
    let (mut control, mut wire, _tables) = rich_sorceress(name);
    control.debug(json!({"op": "stat", "name": name, "stat": 990, "param": 0, "set": 1}));
    let items = [
        json!({"code": "aa1", "quality": "normal"}), json!({"code": "aa3", "quality": "normal"}), json!({"code": "35p", "quality": "normal"}),
        json!({"code": "yft", "quality": "unique", "row": 538}), json!({"code": "cm1", "quality": "unique", "sockets": 1}),
    ];
    for mut item in items {
        for (key, value) in [("op", json!("spawn-item")), ("name", json!(name)), ("level", json!(99))] {
            item[key] = value;
        }
        let reply = control.debug(item);
        eprintln!("SHOW {reply}");
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: reply["guid"].as_u64().unwrap() as u32, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
    }
    std::fs::write(path, wire.leave()).unwrap();
}

/// Writes to the folder `D2_ESR_SHOW_DIR` a Sorceress who wears items with skills that act by themselves (sor.d2s) and a
/// Warlock with every class skill (war.d2s), for the graphical client.
#[test]
#[ignore = "needs the ESR data"]
fn skill_effect_characters_for_the_client() {
    let Some(dir) = std::env::var_os("D2_ESR_SHOW_DIR").map(PathBuf::from) else { return };
    let strong = |save: &mut D2rSave| {
        for stat in &mut save.stats.stats {
            match stat.id {
                12 => stat.value = Some(99),
                0 | 2 => stat.value = Some(300),
                _ => {}
            }
        }
    };
    let name = "Sorry";
    let (mut control, mut wire, tables) = sorceress_with(name, strong);
    // Halaberd's Reign casts novas, Measured Wrath a Flame Wave when hit.
    let worn = [("qbe", 1042, 1), ("w1a", 1377, 4)];
    for (code, row, _) in worn {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": code, "quality": "unique", "level": 99, "row": row}));
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item["guid"].as_u64().unwrap() as u32, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
    }
    let mut save = D2rSave::parse_extended(&wire.leave(), tables.save_tables()).unwrap();
    for (code, _, body_loc) in worn {
        save.items.player.items.retain(|r| item_from_d2r(&r.item, tables.save_tables()).map_or(true, |(item, _)| item.body_loc != body_loc));
        equip(&mut save, &tables, code, body_loc, None);
    }
    save.items.player.count = save.items.player.items.len() as _;
    std::fs::write(dir.join("sor.d2s"), save.encode_extended(tables.save_tables()).unwrap()).unwrap();

    let mut source = DataRoot::native_d2r(&required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let mut save = D2rSave::parse_extended(&native_starter::create(&mut source, "Locky", 7, false, false, 7, 1_700_000_000).unwrap(), tables.save_tables()).unwrap();
    strong(&mut save);
    save.skills.ranks.fill(10);
    std::fs::write(dir.join("war.d2s"), save.encode_extended(tables.save_tables()).unwrap()).unwrap();
}

/// Items with a chance to cast of a skill numbered above 1023 come back, and a character with a broken item list is
/// refused without ending the game of the others.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_items_of_high_skills_load_and_a_bad_character_is_refused() {
    let name = "Keeper";
    let (mut control, mut wire, tables) = rich_sorceress(name);
    const GUARDIAN_ANGEL: u32 = 538;
    let item = control.debug(json!({"op": "spawn-item", "name": name, "code": "yft", "quality": "unique", "level": 99, "row": GUARDIAN_ANGEL}))["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
    wire.settle(Duration::from_millis(500));

    let save = wire.leave();
    drop(control);
    let (_host, address) = Host::spawn(&required("D2_SERVER_TEST_DATA_D2R"), &required("D2_SERVER_ESR_MODS_DIR"));
    let mut source = DataRoot::native_d2r(&required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    // This player keeps the game open.
    let starter = native_starter::create(&mut source, "Watcher", 1, false, false, 5, 1_700_000_000).unwrap();
    let mut watcher = Wire::connect(address);
    watcher.join("Watcher", 1, &starter, true);
    let items = |save: &[u8]| D2rSave::parse_extended(save, tables.save_tables()).unwrap().items.player.items.len();
    let held = items(&save);
    let visit = |save: &[u8]| {
        let mut wire = Wire::connect(address);
        wire.join(name, 1, save, false);
        wire.settle(Duration::from_millis(500));
        wire.leave()
    };
    let save = visit(&save);
    assert_eq!(items(&save), held);

    // Two items in one place.
    let mut parsed = D2rSave::parse_extended(&save, tables.save_tables()).unwrap();
    let list = &mut parsed.items.player;
    let twin = list.items.last().unwrap().clone();
    list.items.push(twin);
    list.count += 1;
    let broken = parsed.encode_extended(tables.save_tables()).unwrap();
    let mut refused = Wire::connect(address);
    refused.send(ClientMessage::JoinGame(open_game::join_request(0, 1, true, 0, name.as_bytes())));
    refused.raw(&open_game::upload_parts_d2r(&broken).unwrap().into_iter().flat_map(|part| ClientMessage::SaveUpload(part).encode()).collect::<Vec<_>>());
    let closed = std::iter::from_fn(|| refused.inbox.recv_timeout(TIMEOUT).ok()).any(|m| {
        assert!(!matches!(m, Msg::Server(ServerMessage::LoadComplete(_))));
        matches!(m, Msg::Closed(_))
    });
    assert!(closed);
    assert_eq!(items(&visit(&save)), held, "the game goes on");
}

/// A belt column keeps to one kind of elixir, and the backpack fills the cells that empty.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_belts_refill_from_the_backpack() {
    let name = "Belter";
    // Without the potions of a new character.
    let (mut control, mut wire, tables) = sorceress_with(name, |save| {
        save.items.player.items.clear();
        save.items.player.count = 0;
    });
    let mut guids = Vec::new();
    for code in ["18p", "02p", "05p", "06p", "01p", "01p"] {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": code, "quality": "normal", "level": 1}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
        wire.settle(Duration::from_millis(500));
        guids.push(item);
    }
    wire.send(ClientMessage::UseBeltItem(c2s::UseBeltItem { item_id: guids[0], ..Default::default() }));
    wire.settle(Duration::from_millis(500));
    let save = wire.leave();
    let items = D2rSave::parse_extended(&save, tables.save_tables()).unwrap().items.player.items;
    let mut held: Vec<_> = items
        .iter()
        .map(|r| (item_from_d2r(&r.item, tables.save_tables()).map(|(item, _)| item.code_str().trim().to_string()).unwrap_or_default(), u32::from(r.item.mode) == u32::from(d2_items::item_codec::MODE_BELT), r.item.stored.as_ref().map(|at| at.x)))
        .filter(|(code, ..)| ["18p", "01p", "02p"].contains(&code.as_str()))
        .collect();
    held.sort();
    assert_eq!(held.len(), 3, "{held:?}");
    assert_eq!(held.iter().filter(|(_, belt, _)| !belt).map(|(code, ..)| code.as_str()).collect::<Vec<_>>(), ["01p"], "{held:?}");
    assert!(held.contains(&("01p".into(), true, Some(0))) && held.contains(&("02p".into(), true, Some(1))), "{held:?}");
}

/// An aura on the left button shines beside the one on the right, and stops when its button changes.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_auras_run_on_both_buttons() {
    const PRAYER: (u16, u8) = (526, 34);
    const DEFIANCE: (u16, u8) = (533, 37);
    const LEFT: u16 = 0x8000;
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (_control, address) = Control::spawn(&game, &mods);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let _ = d2_tables::settings::install_from(&mods.join("esr"));
    let bytes = native_starter::create(&mut source, "Shiner", 3, false, false, 7, 1_700_000_000).unwrap();
    let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    save.skills.ranks.fill(1);
    let mut wire = Wire::connect(address);
    let owner = wire.join("Shiner", 3, &save.encode_extended(tables.save_tables()).unwrap(), true);
    wire.settle(Duration::from_millis(500));
    // The states that came on and went off.
    let mut select = |skill: u16, hand: u16| {
        wire.seen.clear();
        wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill, hand, source: u32::MAX }));
        wire.settle(Duration::from_millis(900));
        let (mut on, mut off) = (Vec::new(), Vec::new());
        for m in &wire.seen {
            match m {
                Msg::Server(ServerMessage::SetState(s)) if s.unit_type == 0 && s.unit_id == owner => on.push(s.state),
                Msg::Server(ServerMessage::DelayedState(s)) if s.unit_type == 0 && s.unit_id == owner => on.push(s.state),
                Msg::Server(ServerMessage::EndState(s)) if s.unit_type == 0 && s.unit_id == owner => off.push(s.state),
                // ESR's messages have two bytes for the state: a8 type length state unit stats, and a9 type unit state.
                Msg::Raw(b) if b[..2] == [0xa8, 0] && b[5..9] == owner.to_le_bytes() => on.push(b[3]),
                Msg::Raw(b) if b[..2] == [0xa9, 0] && b[2..6] == owner.to_le_bytes() => off.push(b[6]),
                _ => {}
            }
        }
        on.dedup();
        eprintln!("ESR DATA skill {skill} on {hand:#x}: states on {on:?}, off {off:?}");
        (on.contains(&PRAYER.1), on.contains(&DEFIANCE.1), off)
    };
    assert_eq!(select(PRAYER.0, LEFT), (true, false, vec![]));
    assert_eq!(select(DEFIANCE.0, 0), (false, true, vec![]), "beside the left one");
    assert_eq!(select(0, LEFT).2, [PRAYER.1]);
    assert_eq!(select(0, 0).2, [DEFIANCE.1]);
}

/// A repeated swap request names the set it leaves, so it never swaps back.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_repeated_weapon_swap_never_swaps_back() {
    let (_control, mut wire, _tables) = rich_sorceress("Swapper");
    let mut swaps = |text: &str| {
        wire.seen.clear();
        wire.say(text);
        wire.settle(Duration::from_millis(400));
        wire.seen.iter().filter(|m| matches!(m, Msg::Server(ServerMessage::WeaponSwitch(_)))).count()
    };
    assert_eq!(["/swap 0", "/swap 0", "/swap 1", "/swap 1", "/swap 0"].map(|text| swaps(text)), [1, 0, 1, 0, 1]);
}

/// ESR's transmute key works while the cube is closed, as often as it is pressed.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_closed_cube_transmutes() {
    // The introductory books turn into each other, one after the other.
    let run = |name: &str, cube: bool| {
        let (_control, mut wire, tables) = sorceress_with(name, |save| {
            let game = required("D2_SERVER_TEST_DATA_D2R");
            let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
            let tables = NativeTables::read(&mut source).unwrap();
            let record = |code, page| {
                let mut item = amulet(code, 0, 1);
                (item.x, item.y, item.page) = (0, 0, page);
                item.ext.as_mut().unwrap().quality = Quality::Normal(Default::default());
                item.ext.as_mut().unwrap().lists = vec![Vec::new()];
                Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, tables.save_tables()).unwrap(), socketed: Vec::new() }
            };
            save.items.player.items = vec![record("ib1", 4)];
            if cube {
                save.items.player.items.push(record("box", 1));
            }
            save.items.player.count = save.items.player.items.len() as _;
        });
        for _ in 0..3 {
            wire.raw(&[0x4f, 0x18, 0, 0, 0, 0, 0]);
            wire.settle(Duration::from_millis(300));
        }
        let save = wire.leave();
        let items = D2rSave::parse_extended(&save, tables.save_tables()).unwrap().items.player.items;
        let code = |r: &Record| item_from_d2r(&r.item, tables.save_tables()).unwrap().0.code_str().trim().to_string();
        items.iter().map(code).filter(|code| code.starts_with("ib")).collect::<Vec<_>>()
    };
    assert_eq!(run("Cuber", true), ["ib4"]);
    assert_eq!(run("Cubeless", false), ["ib1"]);
}

/// Attacks with a crossbow fire bolts, which reload while the next ones are fired.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_crossbows_fire_and_reload_bolts() {
    const BOLTS: u32 = 514;
    const CROSSBOW_MARK: u32 = 296;
    let name = "Bolter";
    let (mut control, mut wire, _tables) = rich_sorceress(name);
    control.debug(json!({"op": "stat", "name": name, "stat": 2, "param": 0, "set": 100}));
    for (code, body_loc) in [("lxb", 4), ("cqv", 5)] {
        let item = control.debug(json!({"op": "spawn-item", "name": name, "code": code, "quality": "normal", "level": 1}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
        wire.settle(Duration::from_millis(400));
        wire.send(ClientMessage::ItemToBody(c2s::ItemToBody { item_id: item, body_loc }));
        wire.settle(Duration::from_millis(400));
    }
    let bolts = |control: &mut Control| control.debug(json!({"op": "stat", "name": name, "stat": BOLTS, "param": 0}))["value"].as_i64().unwrap();
    assert_eq!(bolts(&mut control), 3);
    let mark = control.debug(json!({"op": "stat", "name": name, "stat": CROSSBOW_MARK, "param": 0}))["value"].as_i64().unwrap();
    assert!(mark > 0, "every crossbow carries it");
    control.debug(json!({"op": "warp", "name": name, "level": 2}));
    wire.settle(Duration::from_millis(400));
    wire.send(ClientMessage::SelectSkill(c2s::SelectSkill { skill: 0, hand: 0x8000, source: u32::MAX }));
    wire.settle(Duration::from_millis(200));
    let at = control.debug(json!({"op": "player", "name": name}));
    let [x, y] = [&at["x"], &at["y"]].map(|v| v.as_u64().unwrap() as u16);
    let mut left = Vec::new();
    for _ in 0..5 {
        wire.send(ClientMessage::Cast(CastCommand { hand: CastHand::Left, repeat: CastRepeat::Press, stand: true, target: CastTarget::Point { x: x + 8, y } }));
        wire.settle(Duration::from_millis(400));
        left.push(bolts(&mut control));
    }
    assert_eq!(left[..3], [2, 1, 0], "{left:?}");
    assert!(left[3..].iter().all(|&n| n <= 1), "{left:?}");
    wire.settle(Duration::from_secs(9));
    assert_eq!(bolts(&mut control), 3);
    println!("ESR PASS crossbow bolts {left:?}");
}

/// A charm gives its bonus on the charm inventory and nothing in the backpack; other items do not go there.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_charms_work_in_the_charm_inventory_only() {
    const MANA_PERCENT: u32 = 77;
    const CHARM_PAGE: u32 = 6;
    let name = "Charmer";
    let (mut control, mut wire, tables) = sorceress_with(name, |save| {
        save.items.player.items.clear();
        save.items.player.count = 0;
    });
    let mana = |control: &mut Control| control.debug(json!({"op": "stat", "name": name, "stat": MANA_PERCENT, "param": 0}))["value"].as_i64().unwrap();
    let lift = |control: &mut Control, wire: &mut Wire, spawn: Value| {
        let item = control.debug(spawn)["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 1 }));
        wire.settle(Duration::from_millis(500));
        item
    };
    let put = |wire: &mut Wire, item_id: u32, (x, y): (u32, u32), page: u32| {
        wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id, x, y, page }));
        wire.settle(Duration::from_millis(500));
    };
    let charm = lift(&mut control, &mut wire, json!({"op": "spawn-item", "name": name, "code": "cm3", "quality": "unique", "row": 2, "level": 80}));
    put(&mut wire, charm, (0, 0), 0);
    assert_eq!(mana(&mut control), 0, "a charm in the backpack does nothing");
    wire.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: charm }));
    wire.settle(Duration::from_millis(400));
    put(&mut wire, charm, (7, 5), CHARM_PAGE);
    assert!((6..=12).contains(&mana(&mut control)), "it works on the last cells of the 8x8 page: {}", mana(&mut control));
    let ring = lift(&mut control, &mut wire, json!({"op": "spawn-item", "name": name, "code": "rin", "quality": "magic", "level": 1}));
    put(&mut wire, ring, (0, 0), CHARM_PAGE);
    put(&mut wire, ring, (3, 0), 0);
    let bytes = wire.leave();
    let saved = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
    let mut places: Vec<_> = saved.items.player.items.iter()
        .filter_map(|r| Some((item_from_d2r(&r.item, tables.save_tables()).ok()?.0.code_str().trim().to_string(), r.item.stored.as_ref().map(|at| (at.page, at.x, at.y)))))
        .collect();
    places.sort();
    println!("ESR DATA charm page {places:?}");
    assert_eq!(places.len(), 2);
    drop(control);
    let (mut control, address) = Control::spawn(&required("D2_SERVER_TEST_DATA_D2R"), &required("D2_SERVER_ESR_MODS_DIR"));
    let mut wire = Wire::connect(address);
    wire.join(name, 1, &bytes, true);
    wire.settle(Duration::from_millis(500));
    assert!((6..=12).contains(&mana(&mut control)), "it still works after a reload");
    println!("ESR PASS charm inventory");
}

/// The Rerolling Orb key takes the chosen items of the backpack and, at the open stash, those of the shared tabs. An
/// item picked up afterwards enters the Chronicle.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_the_orb_key_stores_items_and_finds_enter_the_chronicle() {
    use d2_gs::stash::upload_frames;
    use d2_save::stash::{ChronicleKind, Stash};
    use d2_tables::orb_store::{Choices, Group};
    let name = "Roller";
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let t = tables.save_tables();
    let item = |code: &str, quality: Quality, page: u32, (x, y): (u32, u32)| {
        let mut item = amulet(code, 0, 1);
        (item.x, item.y, item.page) = (x as _, y as _, page as _);
        let ext = item.ext.as_mut().unwrap();
        (ext.seed, ext.quality) = (1 + x + 10 * y, quality);
        Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() }
    };
    let (magic, normal) = (|| Quality::Magic { prefix: 1, suffix: 0 }, || Quality::Normal(Default::default()));
    let mut hero = D2rSave::parse_extended(&native_starter::create(&mut source, name, 1, false, false, 7, 1_700_000_000).unwrap(), t).unwrap();
    hero.items.player.items = vec![item("box", normal(), 1, (0, 0)), item("rin", magic(), 1, (4, 0)), item("rin", normal(), 1, (5, 0)), item("amu", magic(), 1, (6, 0))];
    hero.items.player.count = 4;
    let hero = hero.encode_extended(t).unwrap();
    let mut stash = Stash::empty_for(D2RLOADER_VERSION);
    stash.pages[2].items = vec![item("t01", normal(), 5, (4, 4))];
    stash.pages[1].items = vec![item("rin", magic(), 5, (0, 0)), item("rin", normal(), 5, (1, 0))];
    let bytes = stash.encode_native(t).unwrap();

    let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
    let owner = wire.join_with(name, 1, upload_frames(&hero, &bytes, 0).unwrap(), true);
    let mut inbox = Inbox::after_upload(&bytes);
    assert_eq!(next_stash(&mut wire, &mut inbox).1.stash, bytes);
    wire.settle(Duration::from_millis(800));
    let mut choices = Choices::default();
    choices.store(Group::Magic, 0);
    let key = format!("/store-orb {}", choices.0);
    let latest = |wire: &mut Wire, inbox: &mut Inbox| {
        wire.settle(Duration::from_millis(500));
        stash_updates(wire, inbox).0.into_iter().rev().find_map(|update| if let Update::Snapshot(snapshot) = update { Some(snapshot) } else { None })
    };
    // The orb is in a tab, which is out of reach here.
    wire.say(&key);
    assert!(latest(&mut wire, &mut inbox).is_none_or(|snapshot| snapshot.stash == bytes));

    open_stash(&mut wire, owner);
    latest(&mut wire, &mut inbox);
    wire.say(&key);
    let snapshot = latest(&mut wire, &mut inbox).expect("the tabs changed");
    let after = Stash::parse_native(&snapshot.stash, t).unwrap();
    let codes = |items: &[Record]| {
        let mut codes: Vec<_> = items.iter().map(|r| (item_from_d2r(&r.item, t).unwrap().0.code_str().trim().to_string(), r.item.stored.as_ref().map(|at| (at.page, at.x, at.y)))).collect();
        codes.sort();
        codes
    };
    assert_eq!(codes(&after.pages[2].items), [("t01".into(), Some((5, 4, 4)))], "the orb is back in its cell");
    assert_eq!(codes(&after.pages[1].items), [("rin".into(), Some((5, 1, 0)))], "the magic ring is gone");
    let stored = |record: &Record| {
        let (item, _) = item_from_d2r(&record.item, t).unwrap();
        format!("{:?}", item.ext.unwrap().lists)
    };
    println!("ESR DATA the orb holds {}", stored(&after.pages[2].items[0]));
    assert_ne!(stored(&after.pages[2].items[0]), stored(&stash.pages[2].items[0]));

    // Nothing is picked up while the stash is open.
    wire.raw(&d2_gs::stash_commands::StashCommand::Close.encode());
    wire.settle(Duration::from_millis(300));
    // The debug command makes identified items.
    let ring = control.debug(json!({"op": "spawn-item", "name": name, "code": "rin", "quality": "unique", "level": 80}))["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: ring, to_cursor: 0 }));
    let snapshot = latest(&mut wire, &mut inbox).expect("the Chronicle changed");
    let found = Stash::parse_native(&snapshot.stash, t).unwrap().chronicle_entries().unwrap();
    assert_eq!(found.iter().map(|entry| entry.kind).collect::<Vec<_>>(), [ChronicleKind::Unique], "{found:?}");
    // With shared tabs the last save comes with them.
    wire.pinging.store(false, Ordering::Release);
    wire.send(ClientMessage::EndGame(c2s::EndGame {}));
    wire.server("the end of the game", |m| matches!(m, ServerMessage::GameExitSuccessful(_)).then_some(()));
    let last = stash_updates(&mut wire, &mut inbox).0.into_iter().find_map(|update| if let Update::Snapshot(last) = update { Some(last) } else { None }).expect("the last save");
    assert!(last.final_save);
    let saved = D2rSave::parse_extended(&last.character, t).unwrap();
    let held = codes(&saved.items.player.items);
    println!("ESR DATA held {held:?}");
    assert_eq!(held.iter().filter(|(code, _)| code == "rin").count(), 2, "the plain ring and the unique one");
    assert!(held.contains(&("amu".into(), Some((1, 6, 0)))) && held.contains(&("rin".into(), Some((1, 5, 0)))));
    println!("ESR PASS orb key and Chronicle");
}

/// ESR has a backpack of 10 x 8 cells and a cube and stash tabs of 16 x 13. Items get into cells near the far corner of
/// each by hand, come back from a second game where they were, and a stash of the old size loads unchanged.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_every_page_holds_items_in_its_last_cells() {
    use d2_gs::stash::{Action, Request, Slot, Tab, upload_frames};
    use d2_save::stash::Stash;
    let name = "Corner";
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let t = tables.save_tables();
    let item = |code: &str, page: u32, (x, y): (u32, u32)| {
        let mut item = amulet(code, 0, 1);
        (item.x, item.y, item.page) = (x as _, y as _, page as _);
        let ext = item.ext.as_mut().unwrap();
        (ext.seed, ext.quality) = (1 + x + 16 * y, Quality::Normal(Default::default()));
        Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() }
    };
    let mut hero = D2rSave::parse_extended(&native_starter::create(&mut source, name, 1, false, false, 7, 1_700_000_000).unwrap(), t).unwrap();
    hero.items.player.items = vec![item("box", 1, (0, 0)), item("amu", 1, (9, 7)), item("amu", 4, (15, 12)), item("amu", 5, (15, 12))];
    hero.items.player.count = 4;
    let hero = hero.encode_extended(t).unwrap();
    let mut stash = Stash::empty_for(D2RLOADER_VERSION);
    stash.pages[0].items = (0..100).map(|n| item("rin", 5, (n % 10, n / 10))).collect();
    let bytes = stash.encode_native(t).unwrap();
    let cells = |character: &[u8], stash: &[u8]| {
        let saved = D2rSave::parse_extended(character, t).unwrap();
        let stash = Stash::parse_native(stash, t).unwrap();
        let all = std::iter::once(&saved.items.player.items).chain(stash.pages.iter().map(|page| &page.items)).enumerate();
        let mut cells: Vec<_> = all.flat_map(|(list, items)| items.iter().map(move |r| (list, r))).map(|(list, r)| {
            let at = r.item.stored.as_ref().unwrap();
            (item_from_d2r(&r.item, t).unwrap().0.code_str().trim().to_string(), list, at.page, at.x, at.y)
        }).filter(|cell| cell.0 != "rin" || cell.1 != 1).collect();
        cells.sort();
        cells
    };
    let end = |wire: &mut Wire, inbox: &mut Inbox| {
        wire.pinging.store(false, Ordering::Release);
        wire.send(ClientMessage::EndGame(c2s::EndGame {}));
        wire.server("the end of the game", |m| matches!(m, ServerMessage::GameExitSuccessful(_)).then_some(()));
        let last = stash_updates(wire, inbox).0.into_iter().rev().find_map(|update| if let Update::Snapshot(last) = update { Some(last) } else { None });
        last.filter(|last| last.final_save).expect("the last save")
    };

    let (mut control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
    let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
    let owner = wire.join_with(name, 1, upload_frames(&hero, &bytes, 0).unwrap(), true);
    let mut inbox = Inbox::after_upload(&bytes);
    let first = next_stash(&mut wire, &mut inbox).1;
    assert_eq!(first.stash, bytes, "a stash of the old size loads unchanged");
    wire.settle(Duration::from_millis(800));
    let mut ring = |wire: &mut Wire, page: u32, (x, y): (u32, u32)| {
        let id = control.debug(json!({"op": "spawn-item", "name": name, "code": "rin", "quality": "magic", "level": 1}))["guid"].as_u64().unwrap() as u32;
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: id, to_cursor: 1 }));
        wire.settle(Duration::from_millis(400));
        wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: id, x, y, page }));
        wire.settle(Duration::from_millis(400));
        id
    };
    ring(&mut wire, 3, (14, 12));
    let carried = ring(&mut wire, 0, (8, 7));
    open_stash(&mut wire, owner);
    wire.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: carried }));
    wire.settle(Duration::from_millis(400));
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: carried, x: 14, y: 12, page: 4 }));
    wire.settle(Duration::from_millis(400));
    let latest = stash_updates(&mut wire, &mut inbox).0.into_iter().rev().find_map(|update| if let Update::Snapshot(s) = update { Some(s.generation) } else { None });
    let mut generation = latest.unwrap_or(first.generation);
    let slot = |tab, x, y| Slot { tab, x, y };
    // Out of the backpack's last cell into a tab's last one, and from there on to the next tab.
    for (nonce, (from, to)) in (1..).zip([
        (slot(Tab::Backpack, 9, 7), slot(Tab::Shared(0), 15, 12)),
        (slot(Tab::Shared(0), 15, 12), slot(Tab::Shared(1), 14, 12)),
        (slot(Tab::Personal, 15, 12), slot(Tab::Shared(1), 15, 12)),
    ]) {
        wire.raw(&Request { nonce, generation, action: Action::Move { from, to, count: 0 } }.encode().unwrap());
        let (accepted, snapshot, _) = next_stash(&mut wire, &mut inbox);
        assert_eq!(accepted, Some(true), "{from:?} to {to:?}");
        generation = snapshot.generation;
    }
    let last = end(&mut wire, &mut inbox);
    let held = cells(&last.character, &last.stash);
    println!("ESR DATA held {held:?}");
    let expected = [("amu", 0, 4, 15, 12), ("amu", 2, 5, 14, 12), ("amu", 2, 5, 15, 12), ("box", 0, 1, 0, 0), ("rin", 0, 4, 14, 12), ("rin", 0, 5, 14, 12)];
    assert_eq!(held, expected.map(|(code, list, page, x, y)| (code.to_string(), list, page, x, y)));

    drop((control, wire));
    let (_control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
    let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
    wire.join_with(name, 1, upload_frames(&last.character, &last.stash, 0).unwrap(), true);
    let mut inbox = Inbox::after_upload(&last.stash);
    assert_eq!(next_stash(&mut wire, &mut inbox).1.stash, last.stash);
    wire.settle(Duration::from_millis(800));
    let again = end(&mut wire, &mut inbox);
    assert_eq!(cells(&again.character, &again.stash), held, "the second game changes no cell");
    println!("ESR PASS last cells");
}

/// The store key moves runes and gems into their stockers a few at a time. Every state the server hands out in between
/// holds each of them exactly once, so a stop, another move or a lost connection costs nothing. A cube with something in
/// it is refused, and its own key empties it into one tab as far as that has room.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_the_store_keys_keep_every_item_whole() {
    use d2_gs::stash::{Action, Request, Tab, upload_frames};
    use d2_save::stash::Stash;
    use d2_tables::store_key::StoreChoices;
    const RUNES: i64 = 70;
    let name = "Keeper";
    let (game, mods) = (required("D2_SERVER_TEST_DATA_D2R"), required("D2_SERVER_ESR_MODS_DIR"));
    let (mut control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let tables = NativeTables::read(&mut source).unwrap();
    let t = tables.save_tables();
    let stats = std::fs::read(mods.join("esr/data/global/excel/itemstatcost.txt")).unwrap();
    let stats = String::from_utf8_lossy(&stats);
    let counter = |name: &str| stats.lines().skip(1).position(|line| line.split('\t').next() == Some(name)).unwrap() as u32;
    let (rune, gem) = (counter("rune_01"), counter("gem_v"));
    let misc = std::fs::read(mods.join("esr/data/global/excel/misc.txt")).unwrap();
    let misc = Table::parse("misc.txt", &misc);
    let compact = |code: &str| misc.records().iter().any(|row| misc.get(row, "code") == code && misc.int(row, "compactsave") == 1);
    let item = |code: &str, magic: bool, page: u32, (x, y): (u32, u32)| {
        let mut item = amulet(code, 0, 1);
        (item.x, item.y, item.page) = (x as _, y as _, page as _);
        let ext = item.ext.as_mut().unwrap();
        (ext.seed, ext.quality) = (1 + x + 10 * y, if magic { Quality::Magic { prefix: 1, suffix: 0 } } else { Quality::Normal(Default::default()) });
        if compact(code) {
            (item.flags, item.ext) = (item.flags | d2_items::item_codec::F_COMPACT, None);
        }
        Record { item: d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() }
    };
    let mut hero = D2rSave::parse_extended(&native_starter::create(&mut source, name, 1, false, false, 7, 1_700_000_000).unwrap(), t).unwrap();
    hero.items.player.items = vec![
        item("box", false, 1, (0, 0)), item("kv0", false, 1, (4, 0)), item("gcv", false, 1, (5, 0)), item("gcv", false, 1, (6, 0)), item("rin", true, 1, (7, 0)),
        item("rin", true, 4, (0, 0)), item("rin", true, 4, (1, 0)),
    ];
    hero.items.player.count = hero.items.player.items.len() as _;
    let hero = hero.encode_extended(t).unwrap();
    let mut stash = Stash::empty_for(D2RLOADER_VERSION);
    let cell = |n: u32| (n % 16, n / 16);
    // One free cell: ESR's tabs have 16 x 13.
    stash.pages[0].items = (0..16 * 13 - 1).map(|n| item("rin", true, 5, cell(n))).collect();
    stash.pages[1].items = (0..RUNES as u32).map(|n| item("r01", false, 5, cell(n))).collect();
    // Neither a coupon nor a crafting stone comes back as it was.
    stash.pages[1].items.extend([item("01c", false, 5, (0, 9)), item("sss", false, 5, (1, 9))]);
    stash.pages[2].items = vec![item("s01", false, 5, (4, 4))];
    let bytes = stash.encode_native(t).unwrap();

    /// How often a code lies there, in the cube, and the sum of a stat.
    type Look<'a> = &'a dyn Fn(&Snapshot, &str) -> (i64, i64);
    let records = |snapshot: &Snapshot| {
        let saved = D2rSave::parse_extended(&snapshot.character, t).unwrap();
        let stash = Stash::parse_native(&snapshot.stash, t).unwrap();
        saved.items.player.items.into_iter().chain(stash.pages.into_iter().flat_map(|page| page.items)).collect::<Vec<_>>()
    };
    let look: Look = &|snapshot, code| {
        let found = records(snapshot).into_iter().map(|r| (item_from_d2r(&r.item, t).unwrap().0, r.item.stored.map(|at| at.page)));
        let found: Vec<_> = found.filter(|(item, _)| item.code_str().trim() == code).collect();
        (found.len() as i64, found.iter().filter(|(_, page)| *page == Some(4)).count() as i64)
    };
    let sum = |snapshot: &Snapshot, id: u32| -> i64 {
        let of = |r: Record| item_from_d2r(&r.item, t).unwrap().0.ext.into_iter().flat_map(|ext| ext.lists).flatten();
        records(snapshot).into_iter().flat_map(of).filter(|stat| stat.id == id).map(|stat| stat.value).sum()
    };
    let whole = |snapshot: &Snapshot| {
        assert_eq!(look(snapshot, "r01").0 + sum(snapshot, rune), RUNES, "every rune exactly once");
        assert_eq!(look(snapshot, "gcv").0 + sum(snapshot, gem), 2, "every gem exactly once");
        assert_eq!([look(snapshot, "s01"), look(snapshot, "kv0"), look(snapshot, "01c"), look(snapshot, "sss")], [(1, 0); 4]);
    };

    let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
    let owner = wire.join_with(name, 1, upload_frames(&hero, &bytes, 0).unwrap(), true);
    let mut inbox = Inbox::after_upload(&bytes);
    let mut last = next_stash(&mut wire, &mut inbox).1;
    wire.settle(Duration::from_millis(800));
    let key = format!("/store-items {}", StoreChoices::read(&d2_tables::settings::GameSettings::VANILLA).command());
    /// Lets the server run and checks each state it hands out.
    let mut run = |wire: &mut Wire, last: &mut Snapshot, ms: u64| {
        let mut states = 0;
        for _ in 0..ms / 50 {
            wire.settle(Duration::from_millis(50));
            for update in stash_updates(wire, &mut inbox).0 {
                match update {
                    Update::Snapshot(snapshot) => {
                        whole(&snapshot);
                        states += 1;
                        *last = snapshot;
                    }
                    Update::Result { accepted, .. } => eprintln!("ESR DATA request accepted: {accepted}"),
                    Update::Rewards { .. } => {}
                }
            }
        }
        states
    };
    // Something to lift later.
    let amulet = control.debug(json!({"op": "spawn-item", "name": name, "code": "amu", "quality": "magic", "level": 1}))["guid"].as_u64().unwrap() as u32;
    run(&mut wire, &mut last, 300);
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: amulet, to_cursor: 1 }));
    run(&mut wire, &mut last, 500);
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: amulet, x: 9, y: 3, page: 0 }));
    run(&mut wire, &mut last, 300);
    open_stash(&mut wire, owner);
    run(&mut wire, &mut last, 300);

    // The two rings in the cube.
    wire.say(&key);
    run(&mut wire, &mut last, 700);
    assert_eq!((look(&last, "r01").0, look(&last, "rin")), (RUNES, (210, 2)), "a full cube is refused");
    let mut nonce = 1;
    let mut empty = |wire: &mut Wire, last: &Snapshot, tab| {
        nonce += 1;
        wire.raw(&Request { nonce, generation: last.generation, action: Action::EmptyCube { tab } }.encode().unwrap());
    };
    empty(&mut wire, &last, Tab::Shared(0));
    run(&mut wire, &mut last, 500);
    assert_eq!(look(&last, "rin"), (210, 1), "one more had room");
    empty(&mut wire, &last, Tab::Personal);
    run(&mut wire, &mut last, 500);
    assert_eq!(look(&last, "rin"), (210, 0));

    wire.say(&key);
    let states = run(&mut wire, &mut last, 500);
    wire.say("/store-stop");
    run(&mut wire, &mut last, 500);
    let stopped = look(&last, "r01").0;
    eprintln!("ESR DATA {states} states, {stopped} runes left at the stop");
    assert!(states > 1 && (1..RUNES).contains(&stopped));
    run(&mut wire, &mut last, 500);
    assert_eq!(look(&last, "r01").0, stopped, "nothing moves after the stop");

    // The player lifts an amulet in the middle of the next run.
    wire.say(&key);
    run(&mut wire, &mut last, 300);
    wire.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: amulet }));
    run(&mut wire, &mut last, 700);
    let held = look(&last, "r01").0;
    assert!((1..stopped).contains(&held), "{held} of {stopped}");
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: amulet, x: 9, y: 3, page: 0 }));
    run(&mut wire, &mut last, 300);

    wire.say(&key);
    run(&mut wire, &mut last, 4000);
    assert_eq!(["r01", "gcv", "rin", "amu"].map(|code| look(&last, code).0), [0, 0, 210, 1], "all runes and gems, nothing else");
    println!("ESR PASS store keys");
}

/// The files of `from` as hard links below `to`.
fn link_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let at = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            link_tree(&entry.path(), &at);
        } else {
            std::fs::hard_link(entry.path(), at).unwrap();
        }
    }
}

/// Processor time the host used so far.
#[cfg(windows)]
fn host_cpu(control: &Control) -> Duration {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-Command", &format!("[long](Get-Process -Id {}).TotalProcessorTime.TotalMilliseconds", control.host.0.id())])
        .output()
        .unwrap();
    Duration::from_millis(String::from_utf8_lossy(&out.stdout).trim().parse().unwrap())
}

/// ESR with a mod beside it that adds these pages of 16 x 16 cells, in a folder of the test's own.
#[cfg(windows)]
fn mods_with_pages(folder: &str, pages: &[u8]) -> (PathBuf, NativeTables) {
    let mods = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(folder);
    let _ = std::fs::remove_dir_all(&mods);
    link_tree(&required("D2_SERVER_ESR_MODS_DIR").join("esr"), &mods.join("esr"));
    let mut manifest = "id = 'pages'\nname = 'Pages'\nbuiltin_plugin = 'player-pages'\n[config.player-pages]\nenabled = true\n".to_owned();
    for page in pages {
        manifest += &format!("[[config.player-pages.pages]]\npage_id = {page}\ncols = 16\nrows = 16\n");
    }
    std::fs::create_dir_all(mods.join("pages")).unwrap();
    std::fs::write(mods.join("pages/mod.toml"), manifest).unwrap();
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let root = DataRoot::native_d2r(required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap();
    let tables = NativeTables::read(&mut root.open(true).unwrap()).unwrap();
    (mods, tables)
}

/// An amulet in every cell of these pages, and nothing else.
fn fill_pages(save: &mut D2rSave, tables: &NativeTables, pages: &[u8]) {
    save.items.player.items.clear();
    for &page in pages {
        for cell in 0..=255u8 {
            let mut item = amulet("amu", 0, 1);
            let (body_loc, field) = d2_tables::extra_pages::stored_fields(page, 0);
            (item.page, item.body_loc, item.x, item.y) = (field.into(), body_loc.into(), (cell % 16).into(), (cell / 16).into());
            let item = d2r_from_item(&item, &D2rItemData::default(), 0, D2RLOADER_VERSION, tables.save_tables()).unwrap();
            save.items.player.items.push(Record { item, socketed: Vec::new() });
        }
    }
    save.items.player.count = save.items.player.items.len() as u16;
}

/// The pages of a hoarder: as many as there can be, and few in a build that takes ten times as long.
fn hoard() -> Vec<u8> {
    let count = if cfg!(debug_assertions) { 8 } else { 254 };
    (5..=254).filter(|&page| page != d2_tables::charm_page::PAGE).take(count).collect()
}

/// How many cells hold an item. Every item must have a cell of its own.
fn cells_in_use(bytes: &[u8], tables: &NativeTables) -> usize {
    let save = D2rSave::parse_extended(bytes, tables.save_tables()).unwrap();
    let mut cells: Vec<_> = save.items.player.items.iter()
        .map(|r| item_from_d2r(&r.item, tables.save_tables()).unwrap().0)
        .map(|i| (d2_tables::extra_pages::stored_page(i.page as u8, i.body_loc as u8), i.y, i.x, i.body_loc))
        .collect();
    let all = cells.len();
    cells.sort_unstable();
    cells.dedup();
    assert_eq!(cells.len(), all, "two items in one cell");
    all
}

/// A hero with so many items is read and written beside the game. The save it leaves with is the newest state, also
/// when others left just before it and older saves were still being written, and it can come back with it at once.
#[test]
#[ignore = "needs the retail install and the ESR package"]
#[cfg(windows)]
fn esr_a_hoarder_leaves_amid_saves_and_comes_back_at_once() {
    let pages = hoard();
    let (mods, tables) = mods_with_pages("hoarder", &pages);
    let full = pages.len() * 256;
    // Another player owns the game, so it goes on without the hoarder.
    let (mut control, mut keeper, _) = sorceress_in(&mods, "Keeper", |_| {});
    let address = control.address;
    let mut source = DataRoot::native_d2r(required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let mut hero = |name: &str, many: bool| {
        let bytes = native_starter::create(&mut source, name, 1, false, false, 7, 1_700_000_000).unwrap();
        let mut save = D2rSave::parse_extended(&bytes, tables.save_tables()).unwrap();
        if many {
            fill_pages(&mut save, &tables, &pages);
        }
        save.encode_extended(tables.save_tables()).unwrap()
    };
    let (mut saved, guest) = (hero("Hoarder", true), hero("Guest", false));
    for round in 1..=3 {
        let mut wire = Wire::connect(address);
        wire.join("Hoarder", 1, &saved, false);
        wire.settle(Duration::from_millis(500));
        // Each guest that leaves saves everyone, so there are two saves in a row.
        let mut guests = [Wire::connect(address), Wire::connect(address)];
        guests[0].join("Guest", 1, &guest, false);
        guests[0].leave_for_good();
        // A ring of this round tells the newest save from the ones before it.
        let ring = control.debug(json!({"op": "spawn-item", "name": "Hoarder", "code": "rin", "quality": "magic", "level": 1}));
        let ring = ring["guid"].as_u64().unwrap() as u32;
        guests[1].join("Guest", 1, &guest, false);
        wire.settle(Duration::from_millis(300));
        wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: ring, to_cursor: 0 }));
        wire.server("the ring", |m| match m {
            ServerMessage::ItemWorld(i) => (i.item_id == ring).then_some(()),
            ServerMessage::ItemOwned(i) => (i.item_id == ring).then_some(()),
            _ => None,
        });
        guests[1].send(ClientMessage::EndGame(c2s::EndGame {}));
        saved = wire.leave_for_good();
        assert_eq!(cells_in_use(&saved, &tables), full + round, "round {round}");
        keeper.settle(Duration::from_millis(50));
    }
    // A lost connection leaves the last save as the truth: nothing of it is missing or there twice.
    let mut wire = Wire::connect(address);
    wire.join("Hoarder", 1, &saved, false);
    wire.writer.lock().unwrap().shutdown(std::net::Shutdown::Both).unwrap();
    drop(wire);
    keeper.settle(Duration::from_secs(2));
    let mut wire = Wire::connect(address);
    wire.join("Hoarder", 1, &saved, false);
    assert_eq!(cells_in_use(&wire.leave_for_good(), &tables), full + 3);
    drop((control, keeper, wire));
    let _ = std::fs::remove_dir_all(&mods);
}

/// The same hero beside a shared stash. The two are written together: gold that goes from one to the other is in
/// every checkpoint once, also when the player leaves right after an action.
#[test]
#[ignore = "needs the retail install and the ESR package"]
#[cfg(windows)]
fn esr_a_hoarder_and_the_shared_stash_are_saved_together() {
    use d2_gs::stash::{Action, Request, Slot, Tab, upload_frames};
    use d2_save::stash::Stash;
    let pages = hoard();
    let (mods, tables) = mods_with_pages("hoarder-stash", &pages);
    let game = required("D2_SERVER_TEST_DATA_D2R");
    let _server_mods = init_server_mods(Some(&mods), false, None).unwrap();
    let t = tables.save_tables();
    let mut source = DataRoot::native_d2r(&game).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let hero = native_starter::create(&mut source, "Hoarder", 1, false, false, 7, 1_700_000_000).unwrap();
    let mut hero = D2rSave::parse_extended(&hero, t).unwrap();
    fill_pages(&mut hero, &tables, &pages);
    let mut hero = hero.encode_extended(t).unwrap();
    let mut stash = Stash::empty_for(D2RLOADER_VERSION);
    stash.pages[0].gold = 5000;
    let mut ring = amulet("rin", 0, 1);
    ring.page = 5;
    stash.pages[0].items.push(Record { item: d2r_from_item(&ring, &D2rItemData::default(), 0, D2RLOADER_VERSION, t).unwrap(), socketed: Vec::new() });
    let mut stash = stash.encode_native(t).unwrap();
    let check = |snapshot: &Snapshot| {
        let hero = D2rSave::parse_extended(&snapshot.character, t).unwrap();
        let stash = Stash::parse_native(&snapshot.stash, t).unwrap();
        let carried = hero.stats.stats.iter().find(|s| s.id == 14).and_then(|s| s.value).unwrap_or(0);
        assert_eq!(carried + u64::from(stash.pages[0].gold), 5000, "the gold is there once");
        assert_eq!(cells_in_use(&snapshot.character, &tables) + stash.pages[0].items.len(), pages.len() * 256 + 1, "the ring is there once");
        carried
    };
    let mut carried = 0;
    for first_game in [true, false] {
        let (_control, address) = Control::spawn_with(&game, &mods, &["--d2r", "--shared-stash"]);
        let mut wire = Wire::connect_with(address, d2r::STASH_CAPABILITIES);
        let owner = wire.join_with("Hoarder", 1, upload_frames(&hero, &stash, 0).unwrap(), true);
        let mut inbox = Inbox::after_upload(&stash);
        let (_, first, _) = next_stash(&mut wire, &mut inbox);
        assert_eq!(check(&first), carried);
        wire.settle(Duration::from_millis(800));
        open_stash(&mut wire, owner);
        let mut generation = first.generation;
        for update in stash_updates(&mut wire, &mut inbox).0 {
            if let Update::Snapshot(snapshot) = update {
                generation = snapshot.generation;
            }
        }
        for nonce in 1..=2 {
            wire.raw(&Request { nonce, generation, action: Action::Gold { tab: Tab::Shared(0), amount: -100 } }.encode().unwrap());
            let (accepted, snapshot, _) = next_stash(&mut wire, &mut inbox);
            assert_eq!(accepted, Some(true));
            carried += 100;
            assert_eq!(check(&snapshot), carried);
            generation = snapshot.generation;
        }
        let (chest, bag) = (Slot { tab: Tab::Shared(0), x: 5, y: 2 }, Slot { tab: Tab::Backpack, x: 0, y: 0 });
        for (nonce, from, to) in [(3, chest, bag), (4, bag, chest)] {
            let asked = Instant::now();
            wire.raw(&Request { nonce, generation, action: Action::Move { from, to, count: 0 } }.encode().unwrap());
            let (accepted, snapshot, _) = next_stash(&mut wire, &mut inbox);
            eprintln!("ESR DATA the ring moved in {:?}", asked.elapsed());
            assert_eq!(accepted, Some(true));
            assert_eq!(check(&snapshot), carried);
            generation = snapshot.generation;
        }
        wire.command("/cheats on");
        assert!(wire.command(if first_game { "/chronicle find unique 5" } else { "/chronicle forget unique 5" }).contains("Chronicle"));
        // The discovery is a change of its own.
        for update in stash_updates(&mut wire, &mut inbox).0 {
            if let Update::Snapshot(snapshot) = update {
                generation = snapshot.generation;
            }
        }
        wire.raw(&Request { nonce: 5, generation, action: Action::Gold { tab: Tab::Shared(0), amount: -100 } }.encode().unwrap());
        wire.leave_until_closed();
        let mut last = None;
        for update in stash_updates(&mut wire, &mut inbox).0 {
            if let Update::Snapshot(snapshot) = update {
                assert!(snapshot.generation > generation, "checkpoints arrive in order");
                generation = snapshot.generation;
                carried = check(&snapshot);
                last = Some(snapshot);
            }
        }
        let last = last.filter(|last| last.final_save).expect("the save of the departure comes last");
        let found = Stash::parse_native(&last.stash, t).unwrap().chronicle_entries().unwrap();
        assert_eq!(found.iter().any(|entry| entry.id == 5), first_game, "{found:?}");
        (hero, stash) = (last.character, last.stash);
    }
    assert!(carried >= 400);
    let _ = std::fs::remove_dir_all(&mods);
}

/// The commands of the console that try the rules of the mod, and the debug drawings, as a client sees them.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_console_commands_do_what_they_say() {
    // Heralds come only in Hell.
    let play::Player { control: _control, mut wire, .. } = quests::hero("hell", 0);
    let right = |wire: &Wire| {
        wire.seen.iter().rev().find_map(|m| match m {
            Msg::Raw(frame) if frame[0] == d2r::CHEAT_RIGHT => Some(frame[1] == 1),
            _ => None,
        })
    };
    assert_eq!(right(&wire), Some(true), "the host has the debug views of the client");
    let refused = wire.command("/seed");
    assert!(!refused.contains("This map"), "{refused}");
    wire.command("/cheats on");
    let done = |wire: &mut Wire, command: &str, wanted: &str| {
        let answer = wire.command(command);
        eprintln!("ESR DATA {command}: {answer}");
        assert!(answer.contains(wanted), "{command}: {answer}");
    };
    done(&mut wire, "/god", "");
    done(&mut wire, "/seed", "This map has the number");
    done(&mut wire, "/recipe 1", "Recipe 1 takes");
    done(&mut wire, "/recipe 999999", "Not done");
    done(&mut wire, "/chronicle find unique 5", "brought no Chronicle");
    done(&mut wire, "/hireling 40", "Not done");
    done(&mut wire, "/warp 2", "Now in level 2.");
    done(&mut wire, "/drops 156 50", "50 kills of 156 drop");
    done(&mut wire, "/shrine 6", "Shrine 6 is here.");
    done(&mut wire, "/monster 19 3", "Made 3");
    done(&mut wire, "/herald 1", "A Herald of tier 1 is here.");
    done(&mut wire, "/killall", "");
    wire.settle(Duration::from_millis(1500));
    done(&mut wire, "/remove corpses", "corpses are gone.");
    done(&mut wire, "/remove items", "items are gone.");
    let lines_of = |wire: &mut Wire, kind: usize| {
        wire.seen.clear();
        wire.settle(Duration::from_millis(600));
        wire.seen.iter().rev().find_map(|m| match m {
            Msg::Raw(frame) => match d2r::Event::decode(frame) {
                Ok(d2r::Event::DebugLines(lines)) if usize::from(lines.kind) == kind => Some(lines.lines.len()),
                _ => None,
            },
            _ => None,
        })
    };
    for (kind, name) in d2r::DebugLines::KINDS.iter().enumerate() {
        done(&mut wire, &format!("/draw {name}"), name);
        let lines = lines_of(&mut wire, kind);
        eprintln!("ESR DATA {name}: {lines:?} lines");
        assert!(lines.is_some_and(|lines| lines > 0 || ["paths", "missiles"].contains(name)), "{name}: {lines:?}");
    }
    done(&mut wire, "/frames stop", "stands still");
    wire.settle(Duration::from_millis(300));
    done(&mut wire, "/frames 10", "10 frames");
    done(&mut wire, "/frames go", "runs");
    wire.settle(Duration::from_millis(500));
    done(&mut wire, "/draw off", "Nothing is drawn.");
    wire.command("/cheats off");
    assert!(!wire.command("/seed").contains("This map"));
}

/// 249 extra pages of 16 x 16 cells beside ESR's charm page, all full: the hero joins, plays, moves an item and is saved.
#[test]
#[ignore = "needs the retail install and the ESR package"]
#[cfg(windows)]
fn esr_249_full_pages_beside_the_charm_page_are_played_and_saved() {
    let pages: Vec<u8> = (5..=254).filter(|&page| page != d2_tables::charm_page::PAGE).collect();
    let game = required("D2_SERVER_TEST_DATA_D2R");
    let (mods, tables) = mods_with_pages("full-pages", &pages);
    let full = pages.len() * 256;
    let edit = |save: &mut D2rSave| fill_pages(save, &tables, &pages);
    let pages_of = |bytes: &[u8]| cells_in_use(bytes, &tables);
    let (mut control, mut wire, _) = sorceress_in(&mods, "Hoarder", edit);
    let sent = wire.seen.iter().filter(|m| matches!(m, Msg::Server(ServerMessage::ItemWorld(_) | ServerMessage::ItemOwned(_)))).count();
    eprintln!("ESR DATA {sent} item frames");
    assert!(sent >= full, "the client is told of every item");

    let used = host_cpu(&control);
    let watched = Instant::now();
    wire.settle(Duration::from_secs(5));
    let load = (host_cpu(&control) - used).as_secs_f64() / watched.elapsed().as_secs_f64();
    eprintln!("ESR DATA the standing host uses {:.1}% of a core", load * 100.);

    let spawned = control.debug(json!({"op": "spawn-item", "name": "Hoarder", "code": "rin", "quality": "magic", "level": 1}));
    let item = spawned["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(500));
    wire.seen.clear();
    let asked = Instant::now();
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: item, to_cursor: 0 }));
    // It goes to the finger when the character may wear it, else to the backpack.
    wire.server("the ring", |m| match m {
        ServerMessage::ItemWorld(i) => (i.item_id == item).then_some(()),
        ServerMessage::ItemOwned(i) => (i.item_id == item).then_some(()),
        _ => None,
    });
    let pickup = asked.elapsed();
    let asked = Instant::now();
    let saved = wire.leave();
    let save = asked.elapsed();
    // The game ends with its creator, and with it this host.
    drop((control, wire));
    let (control, address) = Control::spawn(&game, &mods);
    let asked = Instant::now();
    let mut again = Wire::connect(address);
    again.join("Hoarder", 1, &saved, true);
    let join = asked.elapsed();
    eprintln!("ESR DATA save of {} bytes: pick up {pickup:?}, save {save:?}, join {join:?}", saved.len());
    assert_eq!(pages_of(&saved), full + 1, "every cell and the ring are saved");
    assert_eq!(pages_of(&again.leave()), full + 1, "and come back");
    // A build without optimisation takes about ten times as long for each.
    let (most, slow) = if cfg!(debug_assertions) { (1., 3) } else { (0.3, 1) };
    assert!(load < most && pickup < Duration::from_secs(slow) && save < Duration::from_secs(10 * slow) && join < Duration::from_secs(20 * slow));
    drop((control, again));
    let _ = std::fs::remove_dir_all(&mods);
}

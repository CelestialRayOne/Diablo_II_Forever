//! Players whose connection dies come back into the same game, over real sockets.

use std::net::{Shutdown, TcpListener};
use std::sync::atomic::AtomicU8;

use d2_gs::{movement::ServerMotion, resume::client_stream};
use d2_transport::resume::{LinkState, LinkWatch};

use super::*;

const PASS: u8 = 0;
/// Closes every connection and refuses new ones.
const CUT: u8 = 1;
/// Swallows everything, so that neither end hears that the line is dead.
const DEAF: u8 = 2;

/// A line to the server that can break.
struct Line {
    address: SocketAddr,
    state: Arc<AtomicU8>,
}

impl Line {
    fn to(server: SocketAddr) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let line = Self { address: listener.local_addr().unwrap(), state: Arc::default() };
        let state = Arc::clone(&line.state);
        thread::spawn(move || {
            for near in listener.incoming().map_while(Result::ok) {
                if state.load(Ordering::Acquire) == CUT {
                    continue;
                }
                let Ok(far) = TcpStream::connect(server) else { continue };
                let deaf = Arc::new(AtomicBool::new(false));
                for (from, to) in [(&near, &far), (&far, &near)] {
                    let (from, to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
                    let (state, deaf) = (Arc::clone(&state), Arc::clone(&deaf));
                    thread::spawn(move || pump(from, to, &state, &deaf));
                }
            }
        });
        line
    }

    fn set(&self, state: u8) {
        self.state.store(state, Ordering::Release);
    }
}

fn pump(mut from: TcpStream, mut to: TcpStream, state: &AtomicU8, deaf: &AtomicBool) {
    from.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    to.set_nodelay(true).unwrap();
    let mut bytes = [0; 16 * 1024];
    loop {
        let read = from.read(&mut bytes);
        match state.load(Ordering::Acquire) {
            CUT => break,
            DEAF => deaf.store(true, Ordering::Release),
            _ => {}
        }
        match read {
            Ok(0) => break,
            Ok(_) if deaf.load(Ordering::Acquire) => {}
            Ok(count) => if to.write_all(&bytes[..count]).is_err() { break },
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }
    let _ = (from.shutdown(Shutdown::Both), to.shutdown(Shutdown::Both));
}

/// A player's connection as the client makes it, with its condition.
fn returning(address: SocketAddr, server: SocketAddr) -> (Wire, LinkWatch) {
    let profile = Profile::for_data_profile(BUILD, ALL_CAPABILITIES, PROFILE);
    let mut look = TcpStream::connect(server).unwrap();
    let mut mods = Vec::new();
    d2r::exchange_client_mods(&mut look, profile, |manifest| {
        mods.extend(manifest.mods.iter().map(|e| d2r::ClientModEntry { mod_id: e.mod_id.clone(), version: e.min_version.clone() }));
        d2r::ModHandshake { mods: mods.clone(), refusal_reason: None }
    }).unwrap();
    let mut socket = TcpStream::connect(address).unwrap();
    socket.set_nodelay(true).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    let (_, secret) = d2r::negotiate_client_kept(&mut socket, profile, &mods).unwrap();
    let stream = client_stream(socket, address, secret, profile).unwrap();
    let watch = stream.link_watch().unwrap();
    (Wire::over(stream), watch)
}

fn wait_for(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + limit;
    while !done() {
        assert!(Instant::now() < until, "{what} within {limit:?}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Breaks the line for `outage` and waits until the player is back.
fn break_line(line: &Line, watch: &LinkWatch, how: u8, outage: Duration) {
    let returns = watch.returns();
    line.set(how);
    thread::sleep(outage);
    line.set(PASS);
    wait_for("the return", TIMEOUT, || watch.returns() > returns && watch.state() == LinkState::Up);
}

fn cap_to_cursor(control: &mut Control, wire: &mut Wire, name: &str) -> u32 {
    let cap = control.debug(json!({"op": "spawn-item", "name": name, "code": "cap", "quality": "normal", "level": 1}))["guid"].as_u64().unwrap() as u32;
    wire.settle(Duration::from_millis(300));
    wire.send(ClientMessage::PickupItem(c2s::PickupItem { unit_type: 4, unit_id: cap, to_cursor: 1 }));
    wire.server("the cap on the cursor", |m| matches!(m, ServerMessage::ItemWorld(i) if i.item_id == cap && i.action != 0).then_some(()));
    cap
}

fn count(save: &[u8], tables: &NativeTables, code: &str) -> usize {
    let save = D2rSave::parse_extended(save, tables.save_tables()).unwrap();
    save.items.player.items.iter().filter_map(|r| item_from_d2r(&r.item, tables.save_tables()).ok()).filter(|(item, _)| item.code_str().trim() == code).count()
}

fn no_goods(save: &mut D2rSave) {
    save.items.player.items.clear();
    save.items.player.count = 0;
}

/// In a fight, with an item on the cursor and a summon at the side: the line is cut, and later goes deaf.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_lost_connection_leads_back_into_the_fight() {
    const VALKYRIE: u16 = 440;
    let mut line = None;
    let mut watch = None;
    let edit = |save: &mut D2rSave| {
        no_goods(save);
        save.stats.stats.iter_mut().filter(|s| s.id == 6 || s.id == 7).for_each(|s| s.value = Some(5000 << 8));
        save.skills.ranks.fill(5);
        save.items.trailing = saved_summons(&[VALKYRIE]);
    };
    let (mut control, mut wire, tables) = hero_over("Returner", 0, edit, |server| {
        let broken = Line::to(server);
        let (wire, seen) = returning(broken.address, server);
        (line, watch) = (Some(broken), Some(seen));
        wire
    });
    let (line, watch) = (line.unwrap(), watch.unwrap());
    control.debug(json!({"op": "warp", "name": "Returner", "level": 2}));
    wire.settle(Duration::from_millis(400));
    let cap = cap_to_cursor(&mut control, &mut wire, "Returner");
    let zombie = control.debug(json!({"op": "spawn-monster", "name": "Returner", "class": 5, "dx": 4, "dy": 0}))["guid"].as_u64().unwrap();
    control.debug(json!({"op": "monster", "name": "Returner", "guid": zombie, "life": 100_000_000}));
    let before = control.debug(json!({"op": "player", "name": "Returner"}));
    for (how, outage) in [(CUT, 3), (DEAF, 9), (CUT, 20)] {
        break_line(&line, &watch, how, Duration::from_secs(outage));
        wire.settle(Duration::from_millis(600));
        wire.seen.clear();
        // Both directions work, and the fight went on.
        wire.settle(Duration::from_millis(1500));
        assert!(wire.seen.iter().any(|m| matches!(m, Msg::Server(ServerMessage::Motion(ServerMotion::Pong { .. })))), "the server answers after outage {how}/{outage}");
        let now = control.debug(json!({"op": "player", "name": "Returner"}));
        eprintln!("ESR DATA after outage {how}/{outage}: {now}");
        assert_eq!((&now["x"], &now["y"], &now["level"], &now["guid"]), (&before["x"], &before["y"], &before["level"], &before["guid"]));
        assert!(control.debug_quietly(json!({"op": "monster", "name": "Returner", "guid": zombie})).is_some(), "the same monster");
    }
    // The cursor still holds the cap.
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: cap, x: 0, y: 0, page: 0 }));
    wire.settle(Duration::from_millis(500));
    let save = wire.leave();
    assert_eq!(count(&save, &tables, "cap"), 1);
    assert_eq!(D2rSave::parse_extended(&save, tables.save_tables()).unwrap().items.trailing, saved_summons(&[VALKYRIE]));
}

/// The stash stays open over a break: an item goes in afterwards, once.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_lost_connection_keeps_the_stash_open() {
    const STASH: u32 = 4;
    let mut line = None;
    let mut watch = None;
    let (mut control, mut wire, tables) = hero_over("Storer", 1, no_goods, |server| {
        let broken = Line::to(server);
        let (wire, seen) = returning(broken.address, server);
        (line, watch) = (Some(broken), Some(seen));
        wire
    });
    let owner = control.debug(json!({"op": "player", "name": "Storer"}))["guid"].as_u64().unwrap() as u32;
    let cap = cap_to_cursor(&mut control, &mut wire, "Storer");
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: cap, x: 0, y: 0, page: 0 }));
    open_stash(&mut wire, owner);
    wire.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: cap }));
    wire.settle(Duration::from_millis(300));
    // The order leaves while the line is already broken: it arrives once, after the return.
    let line = line.unwrap();
    line.set(CUT);
    thread::sleep(Duration::from_millis(200));
    wire.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: cap, x: 0, y: 0, page: STASH }));
    break_line(&line, &watch.unwrap(), CUT, Duration::from_secs(3));
    wire.settle(Duration::from_millis(600));
    let save = wire.leave();
    assert_eq!(count(&save, &tables, "cap"), 1);
    let save = D2rSave::parse_extended(&save, tables.save_tables()).unwrap();
    let stored = save.items.player.items.iter().filter_map(|r| item_from_d2r(&r.item, tables.save_tables()).ok()).any(|(i, _)| i.code_str().trim() == "cap" && i.page == 5);
    assert!(stored, "the cap lies in the stash");
}

/// A trade outlives the break of one side and exchanges the item once.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_a_lost_connection_keeps_the_trade() {
    const TRADE: u32 = 2;
    let mut server = None;
    let (mut control, mut giver, tables) = hero_over("Giver", 1, no_goods, |address| {
        server = Some(address);
        Wire::connect(address)
    });
    let server = server.unwrap();
    let mut source = DataRoot::native_d2r(required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let mut save = D2rSave::parse_extended(&native_starter::create(&mut source, "Taker", 1, false, false, 7, 1_700_000_000).unwrap(), tables.save_tables()).unwrap();
    no_goods(&mut save);
    let save = save.encode_extended(tables.save_tables()).unwrap();
    // The host waits only a few seconds for the join of an open connection.
    let line = Line::to(server);
    let (mut taker, watch) = returning(line.address, server);
    let taker_id = taker.join("Taker", 1, &save, false);
    giver.settle(Duration::from_millis(500));
    let giver_id = control.debug(json!({"op": "player", "name": "Giver"}))["guid"].as_u64().unwrap() as u32;
    let cap = cap_to_cursor(&mut control, &mut giver, "Giver");
    giver.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: cap, x: 0, y: 0, page: 0 }));
    let press = |wire: &Wire, button| wire.send(ClientMessage::UiButton(c2s::UiButton { button, param_high: 0, param_low: 0 }));
    let at = giver.position(giver_id).unwrap();
    taker.send(ClientMessage::Move(MoveCommand::Run(Position { x: at.0 + 2, y: at.1 })));
    taker.settle(Duration::from_secs(2));
    giver.send(ClientMessage::Interact(c2s::Interact { unit_type: 0, unit_id: taker_id }));
    giver.settle(Duration::from_millis(500));
    taker.settle(Duration::from_millis(200));
    press(&taker, 3);
    giver.server("the open trade", |m| matches!(m, ServerMessage::TradeAction(t) if t.action == 6).then_some(()));
    giver.send(ClientMessage::PickupBufferItem(c2s::PickupBufferItem { item_id: cap }));
    giver.settle(Duration::from_millis(300));
    line.set(CUT);
    // Offered while the other side is away.
    giver.send(ClientMessage::ItemToBuffer(c2s::ItemToBuffer { item_id: cap, x: 0, y: 0, page: TRADE }));
    giver.settle(Duration::from_secs(4));
    line.set(PASS);
    wait_for("the return", TIMEOUT, || watch.returns() == 1 && watch.state() == LinkState::Up);
    taker.settle(Duration::from_secs(1));
    press(&taker, 4);
    taker.settle(Duration::from_millis(300));
    press(&giver, 4);
    giver.settle(Duration::from_millis(1500));
    taker.settle(Duration::from_millis(200));
    // Both got the save of after the trade at once, long before the next periodic one.
    let [given, taken] = [&giver, &taker].map(|wire| {
        let mut assembler = ReturnAssembler::new_d2r();
        let parts = wire.seen.iter().filter_map(|m| match m { Msg::Server(ServerMessage::SavePart(part)) => Some(part), _ => None });
        parts.filter_map(|part| assembler.push(part).unwrap()).last().expect("a save after the trade")
    });
    assert_eq!((count(&given, &tables, "cap"), count(&taken, &tables, "cap")), (0, 1));
    let (given, taken) = (giver.leave(), taker.leave());
    assert_eq!((count(&given, &tables, "cap"), count(&taken, &tables, "cap")), (0, 1));
}

/// A player who stays away too long leaves the game unhurt; the last save still arrives at the return. A restarted
/// client gets into the game at once, without the old connection.
#[test]
#[ignore = "requires D2_SERVER_TEST_DATA_D2R and D2_SERVER_ESR_MODS_DIR"]
fn esr_an_absent_player_is_saved_and_let_go() {
    let mut server = None;
    let (mut control, _host_player, tables) = hero_over("Stayer", 1, no_goods, |address| {
        server = Some(address);
        Wire::connect(address)
    });
    let server = server.unwrap();
    let mut source = DataRoot::native_d2r(required("D2_SERVER_TEST_DATA_D2R")).with_data_profile(PROFILE).unwrap().open(true).unwrap();
    let mut save = D2rSave::parse_extended(&native_starter::create(&mut source, "Absent", 1, false, false, 7, 1_700_000_000).unwrap(), tables.save_tables()).unwrap();
    no_goods(&mut save);
    let bytes = save.encode_extended(tables.save_tables()).unwrap();
    let line = Line::to(server);
    let (mut wire, _) = returning(line.address, server);
    wire.join("Absent", 1, &bytes, false);
    // While the line lives, nobody gets in as the same hero.
    let (mut double, _) = returning(server, server);
    double.send(ClientMessage::JoinGame(open_game::join_request(0, 1, true, 0, b"Absent")));
    double.server("the refusal", |m| matches!(m, ServerMessage::SystemError(_)).then_some(()));
    wire.settle(Duration::from_millis(500));
    line.set(CUT);
    thread::sleep(Duration::from_secs(1));
    // The player starts the client anew.
    let again = Line::to(server);
    let (mut second, watch) = returning(again.address, server);
    second.join("Absent", 1, &bytes, false);
    control.debug(json!({"op": "warp", "name": "Absent", "level": 2}));
    second.settle(Duration::from_millis(500));
    // The first client comes back to its ended session: it gets the save and no second hero, and moves nothing.
    line.set(PASS);
    wire.server("the end of the first session", |m| matches!(m, ServerMessage::SavePart(_)).then_some(()));
    let place = |control: &mut Control| { let hero = control.debug(json!({"op": "player", "name": "Absent"})); (hero["guid"].clone(), hero["x"].clone(), hero["y"].clone()) };
    let before = place(&mut control);
    let _ = wire.writer.lock().unwrap().write_all(&ClientMessage::Move(MoveCommand::Run(Position { x: before.1.as_u64().unwrap() as u16 + 5, y: before.2.as_u64().unwrap() as u16 })).encode());
    second.settle(Duration::from_secs(1));
    assert_eq!(place(&mut control), before);
    cap_to_cursor(&mut control, &mut second, "Absent");
    again.set(CUT);
    // The game would have dropped the player after 45 seconds; from then on nothing hurts the hero.
    thread::sleep(Duration::from_secs(50));
    control.debug(json!({"op": "spawn-monster", "name": "Absent", "class": 5, "dx": 2, "dy": 0}));
    let life = |control: &mut Control| control.debug(json!({"op": "player", "name": "Absent"}))["life"].as_i64().unwrap();
    let held = life(&mut control);
    assert!(held > 0);
    thread::sleep(Duration::from_secs(20));
    assert!(life(&mut control) >= held, "nothing hurts the hero of an absent player");
    wait_for("the end of the wait", Duration::from_secs(80), || control.debug_quietly(json!({"op": "player", "name": "Absent"})).is_none());
    again.set(PASS);
    wait_for("the return", TIMEOUT, || watch.returns() == 1);
    let mut assembler = ReturnAssembler::new_d2r();
    let last = loop {
        let part = second.server("0xB3 save part", |m| match m { ServerMessage::SavePart(p) => Some(p.clone()), _ => None });
        if let Some(save) = assembler.push(&part).unwrap() {
            break save;
        }
    };
    assert_eq!(count(&last, &tables, "cap"), 1, "the cap of the cursor is in the last save");
}

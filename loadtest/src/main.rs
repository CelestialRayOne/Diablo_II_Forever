//! Scripted players for a loopback 3.4 realm: log in, create a character, join a game, run to the
//! Blood Moor and fight. Prints one line of JSON with what the players saw.
use std::{
    collections::HashMap,
    env,
    io::ErrorKind,
    net::SocketAddr,
    sync::{Arc, Barrier, Mutex},
    thread,
    time::{Duration, Instant},
};

use d2_bnet::{
    mcp_client::char_flags,
    session::{BncsSession, Config, McpSession, NewGame},
};
use d2_gs::{
    d2gs::{Command, GameLogon, Position, Session, WorldEvent},
    d2gs_messages::ServerMessage,
    d2r::{ClientModEntry, Profile},
    monsters::MonsterPacket,
    movement::{MoveCommand, ServerMotion},
    skill_casts::{CastCommand, CastHand, CastRepeat, CastTarget},
};

include!("../../engine/d2-server/tests/support/live_world_route.rs");

const NATIVE34: Profile = Profile { build: 95032, save_version: 105, layout: 2, capabilities: d2_gs::d2r::ALL_CAPABILITIES };
/// Eastern Sun Resurrected, with `LOADTEST_ESR` set.
const ESR: Profile = Profile::for_data_profile(95032, d2_gs::d2r::ALL_CAPABILITIES, d2_tables::DataProfile::D2rLoader);
/// The gateway's flag for the edition with the Warlock.
const ROTW: u16 = 0x2000;
const TIMEOUT: Duration = Duration::from_secs(60);
// The gateway refuses a fifth simultaneous character lookup, so queue them here in four lanes.
static LOOKUP: [Mutex<()>; 4] = [const { Mutex::new(()) }; 4];
static LOOKUP_MS: Mutex<Vec<f32>> = Mutex::new(Vec::new());
type Res<T> = Result<T, String>;
fn e<E: std::fmt::Debug>(what: &str) -> impl Fn(E) -> String + '_ {
    move |x| format!("{what}: {x:?}")
}

#[derive(Default)]
struct Totals {
    joined: u32,
    finished: u32,
    bytes: u64,
    kills: u64,
    deaths: u64,
    reached_moor: u32,
    monsters_seen: u64,
    rtt_ms: Vec<f32>,
    /// How often players came back over a new connection.
    returns: u64,
    returns_leaving: u64,
    errors: Vec<String>,
}

struct Plan {
    bncs: SocketAddr,
    players: usize,
    per_game: usize,
    secs: u64,
    fight: bool,
    tag: String,
}

fn letters(mut n: usize) -> String {
    let mut s = String::new();
    for _ in 0..3 {
        s.push((b'a' + (n % 26) as u8) as char);
        n /= 26;
    }
    s
}

struct Lobby {
    _bncs: BncsSession,
    mcp: McpSession,
}

fn lobby(plan: &Plan, account: &str, create: bool) -> Res<Lobby> {
    let mut config = Config::new(plan.bncs);
    config.timeout = TIMEOUT;
    if let Ok(port) = env::var("LOADTEST_GAME_PORT") {
        config.game_port = port.parse().map_err(e("game port"))?;
    }
    let mut bncs = BncsSession::connect(config).map_err(e("connect"))?;
    if create {
        bncs.create_account(account, "loadtest").map_err(e("create account"))?;
    }
    bncs.logon(account, "loadtest").map_err(e("logon"))?;
    let realms = bncs.query_realms().map_err(e("realms"))?;
    let ticket = bncs.logon_realm(&realms[0].title).map_err(e("realm logon"))?;
    let mcp = McpSession::connect(&ticket, bncs.config()).map_err(e("mcp"))?;
    Ok(Lobby { _bncs: bncs, mcp })
}

fn join(mcp: &mut McpSession, game: &str) -> Res<Session> {
    let ticket = mcp.join_game(game, "").map_err(e("join game"))?;
    let (character, class) = ticket.character.clone().ok_or("no character on the ticket")?;
    let logon = GameLogon {
        game_hash: ticket.game_hash,
        game_token: ticket.game_token,
        character_class: class,
        character_name: &character,
        locale: 0,
    };
    // A relay that breaks the line (`run.py`, LOADTEST_CUT).
    let port = env::var("LOADTEST_RELAY").ok().and_then(|port| port.parse().ok()).unwrap_or(ticket.port);
    let address = SocketAddr::from((ticket.address, port));
    if env::var_os("LOADTEST_ESR").is_none() {
        return Session::connect_realm_d2r(address, &logon, TIMEOUT, NATIVE34).map_err(e("game connect"));
    }
    let mods = [ClientModEntry { mod_id: "esr".into(), version: "99.0.0".into() }];
    Session::connect_realm_d2r_with_mods(address, &logon, TIMEOUT, ESR, &mods).map_err(e("game connect"))
}

fn dist(a: Position, b: Position) -> i32 {
    (i32::from(a.x) - i32::from(b.x)).abs().max((i32::from(a.y) - i32::from(b.y)).abs())
}

fn in_town(p: Position) -> bool {
    let (x, y) = (i32::from(p.x), i32::from(p.y));
    x >= LIVE_TOWN_BOX[0] && x < LIVE_TOWN_BOX[2] && y >= LIVE_TOWN_BOX[1] && y < LIVE_TOWN_BOX[3]
}

/// Play until `end`, then leave cleanly.
fn play(session: &mut Session, plan: &Plan, seed: u64, end: Instant, out: &mut Totals) -> Res<()> {
    session.set_read_timeout(Duration::from_millis(15)).map_err(e("timeout"))?;
    let mut rng = seed | 1;
    let mut roll = move |n: i32| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % n as u64) as i32
    };
    let (mut me, mut at) = (0u32, Position { x: LIVE_TOWN_START[0], y: LIVE_TOWN_START[1] });
    let mut monsters: HashMap<u32, Position> = HashMap::new();
    let (mut loaded, mut step, mut moor, mut dead_since) = (false, 0usize, false, None::<Instant>);
    let (mut next_act, mut next_ping) = (Instant::now(), Instant::now());
    let mut pinged: Option<Instant> = None;
    let mut raw = Vec::new();
    let trace = env::var_os("LOADTEST_TRACE").is_some() && seed == 0x9e37_79b9_7f4a_7c15;
    let (mut next_trace, mut area, mut life_now) = (Instant::now(), 0u16, 0u32);
    let mut leaving = false;
    let mut rooms = 0;
    let mut loops = 0u64;
    let mut area_now = 1;
    let mut verified = None::<Position>;
    let load_deadline = Instant::now() + TIMEOUT;
    loop {
        let now = Instant::now();
        if !loaded && now > load_deadline {
            return Err("never finished loading".into());
        }
        if now >= end && !leaving {
            out.returns = session.link_watch().map_or(0, |line| line.returns());
            session.send(Command::Leave).map_err(e("leave"))?;
            leaving = true;
        }
        if leaving && now > end + Duration::from_secs(20) {
            return Err("leave not confirmed".into());
        }
        raw.clear();
        loops += 1;
        let before = Instant::now();
        let got = session.next_world_frame(&mut raw);
        if trace && before.elapsed() > Duration::from_millis(500) {
            eprintln!("SLOW READ {:?} loop {loops}", before.elapsed());
        }
        if trace && loops % 4000 == 0 {
            eprintln!("loop {loops} buffered {} got {}", session.world_event_buffered(), format!("{got:?}").chars().take(120).collect::<String>());
        }
        match got {
            Ok(None) => return if leaving { Ok(()) } else { Err("server closed the connection".into()) },
            Err(x) if matches!(x.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) if leaving => return Ok(()),
            Err(x) => return Err(format!("read: {x:?}")),
            Ok(Some(event)) => {
                out.bytes += raw.len() as u64;
                match event {
                    WorldEvent::LoadComplete => loaded = true,
                    WorldEvent::PlayerAssigned { id, position, .. } if me == 0 => {
                        me = id;
                        if position.x != 0 {
                            at = position;
                        }
                    }
                    WorldEvent::WalkVerified { position, .. } => {
                        at = position;
                        verified = Some(position);
                    }
                    WorldEvent::Room(room) => {
                        if format!("{room:?}").contains("level: 2 ") {
                            area_now = 2;
                        }
                        if trace && rooms < 40 {
                            rooms += 1;
                            eprintln!("room {room:?}");
                        }
                    }
                    WorldEvent::ActLoaded { area: a, seed, .. } => {
                        area = a;
                        if trace {
                            eprintln!("act seed {seed} town area {a}");
                        }
                    }
                    WorldEvent::Vitals { life, position, .. } => {
                        life_now = life;
                        if position.x != 0 {
                            at = position;
                        }
                        if life == 0 && dead_since.is_none() {
                            dead_since = Some(now);
                            out.deaths += 1;
                        }
                    }
                    WorldEvent::Position { unit_type: 0, id, position } if id == me => {
                        at = position;
                    }
                    WorldEvent::Monster(m) => match m {
                        MonsterPacket::Assign(a) => {
                            out.monsters_seen += 1;
                            monsters.insert(a.id.0, a.position);
                        }
                        MonsterPacket::Removed { unit } => {
                            monsters.remove(&unit.id.0);
                        }
                        MonsterPacket::Move { id, position, .. }
                        | MonsterPacket::MoveToTarget { id, position, .. }
                        | MonsterPacket::Stop { id, position, .. } => {
                            if let Some(p) = monsters.get_mut(&id.0) {
                                *p = position;
                            }
                        }
                        // Action codes 8 and 9 are DEATH and DEAD on the wire; a corpse reports life 0 too.
                        MonsterPacket::Action { id, action: 8 | 9, .. } => {
                            if monsters.remove(&id.0).is_some() {
                                out.kills += 1;
                            }
                        }
                        _ => {}
                    },
                    WorldEvent::Motion(ServerMotion::Pong { .. }) => {
                        if let Some(sent) = pinged.take() {
                            out.rtt_ms.push(sent.elapsed().as_secs_f32() * 1000.0);
                        }
                    }
                    WorldEvent::Motion(ServerMotion::Terminated) if !leaving => return Err("terminated by the server".into()),
                    WorldEvent::Message(ServerMessage::GameExitSuccessful(_)) if leaving => return Ok(()),
                    _ => {}
                }
                // Drain what is buffered before acting.
                if session.world_event_buffered() {
                    continue;
                }
            }
        }
        if trace && now >= next_trace {
            next_trace = now + Duration::from_secs(3);
            let near = monsters.iter().map(|(id, p)| (dist(at, *p), *id, p.x, p.y)).min();
            eprintln!("t-{:>2}s at {},{} step {step} town {} area {area} monsters {} nearest {near:?} life {life_now} kills {}", (end - now.min(end)).as_secs(), at.x, at.y, in_town(at), monsters.len(), out.kills);
        }
        if !loaded || leaving {
            continue;
        }
        if now >= next_ping && pinged.is_none() {
            next_ping = now + Duration::from_millis(500);
            session.send_move(&MoveCommand::Ping { tick: 100, delay: 0 }).map_err(e("ping"))?;
            pinged = Some(Instant::now());
        }
        if !plan.fight || now < next_act {
            continue;
        }
        if let Some(since) = dead_since {
            if since.elapsed() > Duration::from_secs(2) {
                session.send_move(&MoveCommand::Resurrect).map_err(e("resurrect"))?;
                dead_since = None;
                step = 0;
                monsters.clear();
                at = Position { x: LIVE_TOWN_START[0], y: LIVE_TOWN_START[1] };
            }
            next_act = now + Duration::from_millis(500);
            continue;
        }
        if area_now >= 2 && !moor {
            moor = true;
            out.reached_moor += 1;
        }
        let target = monsters.iter().filter(|(_, p)| !in_town(**p)).map(|(id, p)| (dist(at, *p), *id)).min();
        if let Some((d, id)) = target
            && !in_town(at)
            && d <= 22
        {
            session
                .send_cast(&CastCommand { hand: CastHand::Left, repeat: CastRepeat::Press, target: CastTarget::Unit { unit_type: 1, unit_id: id }, stand: false })
                .map_err(e("attack"))?;
            next_act = now + Duration::from_millis(450);
        } else if step < LIVE_ROUTE.len() {
            // Run waypoint to waypoint without stopping. The server only reports the position now and
            // then, so advance on time and fall back to the nearest waypoint if a report disagrees.
            if let Some(real) = verified.take() {
                let near = (0..LIVE_ROUTE.len())
                    .min_by_key(|&k| dist(real, Position { x: LIVE_ROUTE[k][0], y: LIVE_ROUTE[k][1] }))
                    .unwrap();
                if near + 2 < step {
                    step = near;
                }
            }
            let [x, y] = LIVE_ROUTE[step];
            session.send(Command::Run(Position { x, y })).map_err(e("run"))?;
            at = Position { x, y };
            step += 1;
            next_act = now + Duration::from_millis(900);
        } else {
            let goal = Position {
                x: (i32::from(at.x) + roll(41) - 20) as u16,
                y: (i32::from(at.y) + roll(41) - 20) as u16,
            };
            session.send(Command::Run(goal)).map_err(e("wander"))?;
            next_act = now + Duration::from_millis(1200);
        }
    }
}


/// Create the accounts and characters once. The gateway starts a helper process for each
/// character, so do it one at a time.
fn prepare(plan: &Plan) -> Res<()> {
    thread::scope(|scope| {
        let lanes: Vec<_> = (0..4)
            .map(|lane| {
                scope.spawn(move || -> Res<()> {
                    for i in (lane..plan.players).step_by(4) {
                        let mut l = lobby(plan, &format!("lt{}", letters(i)), true)?;
                        let name = format!("Lt{}", letters(i));
                        l.mcp.char_create((i % 8) as u32, char_flags::EXPANSION | ROTW, &name).map_err(e("create character"))?;
                    }
                    Ok(())
                })
            })
            .collect();
        lanes.into_iter().try_for_each(|l| l.join().unwrap())
    })
}

fn enter(plan: &Plan, i: usize, gate: &Barrier, start: &Barrier) -> Res<Session> {
    let game = format!("g{}x{}", plan.tag, i / plan.per_game);
    let first = i % plan.per_game == 0;
    let opened = (|| {
        let mut l = lobby(plan, &format!("lt{}", letters(i)), false)?;
        {
            let _lane = LOOKUP[i % 3].lock().unwrap_or_else(|p| p.into_inner());
            let t = Instant::now();
            l.mcp.char_list2(8).map_err(e("character list"))?;
            l.mcp.char_logon(&format!("Lt{}", letters(i))).map_err(e("character logon"))?;
            LOOKUP_MS.lock().unwrap().push(t.elapsed().as_secs_f32() * 1000.0);
        }
        Ok::<_, String>(l)
    })();
    start.wait();
    let opened = opened.and_then(|mut l| {
        if first {
            let mut g = NewGame::normal(&game, "");
            g.max_players = plan.per_game.max(2) as _;
            l.mcp.create_game(&g).map_err(e("create game"))?;
        }
        Ok::<_, String>(l)
    });
    // Always reach the barrier, or one failure would block the whole game's group.
    gate.wait();
    let mut l = opened?;
    join(&mut l.mcp, &game)
}

fn bot(plan: &Plan, i: usize, gate: &Barrier, start: &Barrier, out: &Mutex<Totals>) {
    let mut mine = Totals::default();
    let seed = 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(i as u64 + 1);
    let result = enter(plan, i, gate, start).and_then(|mut s| {
        let end = Instant::now() + Duration::from_secs(plan.secs);
        mine.joined += 1;
        let played = play(&mut s, plan, seed, end, &mut mine);
        mine.returns_leaving = s.link_watch().map_or(0, |line| line.returns()) - mine.returns;
        played
    });
    match result {
        Ok(()) => mine.finished += 1,
        Err(error) => mine.errors.push(format!("player {i}: {error}")),
    }
    let mut all = out.lock().unwrap();
    all.joined += mine.joined;
    all.finished += mine.finished;
    all.bytes += mine.bytes;
    all.returns += mine.returns;
    all.returns_leaving += mine.returns_leaving;
    all.kills += mine.kills;
    all.deaths += mine.deaths;
    all.reached_moor += mine.reached_moor;
    all.monsters_seen += mine.monsters_seen;
    all.rtt_ms.append(&mut mine.rtt_ms);
    all.errors.append(&mut mine.errors);
}

fn main() {
    // loadtest prepare|idle|fight BNCS PLAYERS PER_GAME SECONDS TAG
    let a: Vec<String> = env::args().collect();
    let plan = Arc::new(Plan {
        bncs: a[2].parse().expect("gateway address"),
        players: a[3].parse().expect("players"),
        per_game: a[4].parse().expect("players per game"),
        secs: a[5].parse().expect("seconds"),
        fight: a[1] == "fight",
        tag: a[6].clone(),
    });
    if a[1] == "prepare" {
        prepare(&plan).expect("prepare");
        println!("{{\"prepared\":{}}}", plan.players);
        return;
    }
    let out = Arc::new(Mutex::new(Totals::default()));
    let gates: Arc<Vec<Barrier>> = Arc::new(
        (0..plan.players.div_ceil(plan.per_game))
            .map(|g| Barrier::new(plan.per_game.min(plan.players - g * plan.per_game)))
            .collect(),
    );
    let start = Arc::new(Barrier::new(plan.players + 1));
    let threads: Vec<_> = (0..plan.players)
        .map(|i| {
            let (plan, gates, out, start) = (plan.clone(), gates.clone(), out.clone(), start.clone());
            // Spread the logins a little, as real players would be.
            thread::sleep(Duration::from_millis(40));
            thread::Builder::new()
                .stack_size(1 << 20)
                .spawn(move || bot(&plan, i, &gates[i / plan.per_game], &start, &out))
                .unwrap()
        })
        .collect();
    start.wait();
    let mut lookups = LOOKUP_MS.lock().unwrap().clone();
    lookups.sort_by(f32::total_cmp);
    println!("START {:.0}", lookups.get(lookups.len() / 2).copied().unwrap_or(-1.0));
    for t in threads {
        let _ = t.join();
    }
    let mut t = out.lock().unwrap();
    t.rtt_ms.sort_by(f32::total_cmp);
    let pct = |p: f64| t.rtt_ms.get(((t.rtt_ms.len() as f64 - 1.0).max(0.0) * p) as usize).copied().unwrap_or(-1.0);
    let errors: Vec<String> = t.errors.iter().take(4).map(|x| format!("{x:?}")).collect();
    println!(
        "{{\"players\":{},\"joined\":{},\"finished\":{},\"reached_moor\":{},\"kills\":{},\"deaths\":{},\"monsters_seen\":{},\"bytes\":{},\"pings\":{},\"rtt_p50\":{:.1},\"rtt_p95\":{:.1},\"rtt_p99\":{:.1},\"rtt_max\":{:.1},\"returns\":{},\"returns_leaving\":{},\"errors\":{},\"first_errors\":[{}]}}",
        plan.players, t.joined, t.finished, t.reached_moor, t.kills, t.deaths, t.monsters_seen, t.bytes,
        t.rtt_ms.len(), pct(0.5), pct(0.95), pct(0.99), pct(1.0), t.returns, t.returns_leaving, t.errors.len(), errors.join(",")
    );
}

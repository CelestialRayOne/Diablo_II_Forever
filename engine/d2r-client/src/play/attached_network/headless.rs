//! A player without a window: `d2r-client headless-play ADDRESS CHARACTER CLASS SAVE LOG` joins an open game and plays
//! a fixed route in the Blood Moor. The network side is the window's own; sixty times a second the log gets what the
//! window would draw, in the columns of `D2R_HAND_LOG`. `tools/lag-test.py` compares lines of different quality.
//!
//! The map's collision comes from the renderer, so this player predicts its steps without walls.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use d2_gs::d2gs::{GameLogon, Position};
use d2_gs::skill_casts::CastHand;

use super::{LogonRoute, SessionCaps, StashRoute, connect_with_target};
use crate::casts::{CastAim, SHOWN};
use crate::play::PlayNetwork;
use crate::presentation::{Action, Snapshot};
use crate::world::{ClientWorld, SessionMode};
use crate::world_feed::UnitCommand;

const MOOR: u16 = 2;
/// The window's rule for a held button: a new order at most this often.
const RESEND: Duration = Duration::from_millis(280);
const AHEAD: f32 = 12.;

/// What the mouse does, in seconds and degrees.
enum Part {
    Rest(f32),
    /// Left button held ahead of the hero, turning by so many degrees a second.
    Hold(f32, f32, f32),
    /// One left click, then a wait.
    Click(f32, f32),
    /// One right click on the ground, then a wait.
    Cast(f32, f32),
}
use Part::*;

const ROUTE: &[Part] = &[
    Rest(1.), Hold(3., 0., 0.), Hold(3., 90., 0.), Hold(2., 200., 0.), Hold(5., 200., 120.), Hold(6., 0., -60.),
    Click(0.6, 45.), Click(0.6, 135.), Click(0.6, 225.), Click(0.6, 315.), Hold(1., 30., 0.), Rest(0.3), Hold(1., 210., 0.), Rest(0.3),
    Hold(3., 120., 0.), Rest(2.),
    Cast(1.2, 20.), Cast(1.2, 110.), Cast(1.2, 200.), Cast(1.2, 290.), Cast(1.2, 20.), Cast(1.2, 110.), Cast(1.2, 200.), Cast(1.2, 290.),
    Rest(8.),
];

fn step_at(mut time: f32) -> Option<(usize, &'static Part, f32)> {
    for (index, part) in ROUTE.iter().enumerate() {
        let (Rest(length) | Hold(length, ..) | Click(length, _) | Cast(length, _)) = part;
        if time < *length {
            return Some((index, part, time));
        }
        time -= length;
    }
    None
}

fn toward(from: [f32; 2], degrees: f32) -> Position {
    let (across, along) = degrees.to_radians().sin_cos();
    Position { x: (from[0] + AHEAD * along).round() as u16, y: (from[1] + AHEAD * across).round() as u16 }
}

pub(crate) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [address, character, class, save, log] = args else {
        return Err("headless-play ADDRESS CHARACTER CLASS SAVE LOG".into());
    };
    let (address, save) = (address.parse::<SocketAddr>()?, std::fs::read(save)?);
    d2r_client_core::play::open_game_files()?;
    crate::ruleset::bind_installed_profile()?;
    // The window does this in the background; without it the first cast would wait for the tables.
    crate::play::prewarm_bin_tables();
    let caps = SessionCaps::new(crate::ruleset::set_negotiated_caps);
    let logon = GameLogon { game_hash: 0, game_token: d2_gs::open_game::OPEN_GAME_ID, character_class: class.parse()?, locale: 0, character_name: character };
    let policy = crate::realm_proof::transport_policy();
    let route = LogonRoute::NativeOpen(&save);
    let session = connect_with_target(policy, &route, address, &logon, crate::ruleset::game_profile, &caps, StashRoute::Disabled, None)?;
    let _mods = match session.mod_manifest() {
        Some(manifest) => crate::play::mod_net::ModNetSessionGuard::activate_manifest(manifest)?,
        None => crate::play::mod_net::ModNetSessionGuard::activate(d2_mod::ModChannelMap::new()),
    };
    let mut world = ClientWorld::new(character);
    world.set_difficulty(session.flags.difficulty);
    world.set_session_mode(SessionMode::RealmGame);
    let (network, presenter, config) = PlayNetwork::prepare(&session)?;
    let stopped = AtomicBool::new(false);
    let task = network.task_with_leave(session, world, false, &stopped);
    std::thread::scope(|scope| {
        let network = scope.spawn(task);
        let played = play(&presenter, &config, std::fs::File::create(log)?, || network.is_finished());
        stopped.store(true, Ordering::Release);
        network.join().map_err(|_| "network thread panicked")??;
        played
    })
}

fn play(presenter: &crate::presentation::Presenter, config: &crate::presentation::Config, log: std::fs::File, ended: impl Fn() -> bool)
    -> Result<(), Box<dyn std::error::Error>>
{
    let mut log = std::io::BufWriter::new(log);
    writeln!(log, "ms,segment,down,cursor_x,cursor_y,hero_x,hero_y,server_x,server_y,right,casts,monsters")?;
    let units = config.world_units.as_ref().ok_or("no unit feed")?;
    let (mut shown, mut monsters) = (None::<Snapshot>, BTreeMap::new());
    let (mut begun, mut done, mut ordered) = (None::<Instant>, usize::MAX, Instant::now());
    let patience = Instant::now() + Duration::from_secs(90);
    loop {
        std::thread::sleep(Duration::from_millis(16));
        if ended() {
            return Err("the game ended before the route".into());
        }
        shown = presenter.shared.take_latest().or(shown);
        let world = shown.as_ref().and_then(|s| s.world_identity);
        for command in world.and_then(|world| units.drain_for_world(world)).unwrap_or_default() {
            match command {
                UnitCommand::Reset(_) => monsters.clear(),
                UnitCommand::Despawn(key) => drop(monsters.remove(&key.id.0)),
                UnitCommand::Spawn(unit) | UnitCommand::Update(unit) => drop(monsters.insert(unit.key.id.0, unit)),
                _ => {}
            }
        }
        if let Some(casts) = &config.world_casts {
            casts.take();
        }
        let Some(view) = shown.as_ref().and_then(|s| s.movement) else { continue };
        let (Some(start), Some(server)) = (view.session_start, view.confirmed) else { continue };
        let now = start.elapsed().as_millis() as u64;
        let drawn = view.path.filter(|_| !view.display_confirmed_ground).map(|p| p.at(now as f64)).or(view.resting).unwrap_or(server);
        if begun.is_none() {
            if shown.as_ref().and_then(|s| s.hero_level) != Some(MOOR) {
                if Instant::now() > patience {
                    return Err("the Blood Moor did not come".into());
                }
                continue;
            }
            println!("headless: the route begins, right skill {:?}", shown.as_ref().and_then(|s| s.hud.right_skill));
            begun = Some(Instant::now() + Duration::from_secs(2));
        }
        let Some(time) = begun.and_then(|b| Instant::now().checked_duration_since(b)) else { continue };
        let Some((index, part, into)) = step_at(time.as_secs_f32()) else { break };
        let fresh = index != done;
        done = index;
        let walk = |degrees| Action::MoveInPlacement { target: toward(drawn, degrees), run: true, placement_epoch: view.placement_epoch };
        let action = match part {
            Hold(_, degrees, turn) if fresh || ordered.elapsed() >= RESEND => Some(walk(degrees + turn * into)),
            Click(_, degrees) if fresh => Some(walk(*degrees)),
            Cast(_, degrees) if fresh => {
                let at = toward(drawn, *degrees);
                Some(Action::Cast { hand: CastHand::Right, aim: CastAim::Point { x: at.x, y: at.y }, stand: true })
            }
            _ => None,
        };
        let right = matches!(part, Cast(..)) && into < 0.2;
        let units: Vec<String> = monsters.iter().filter(|(_, unit)| unit.life > 0.).map(|(id, unit)| {
            let at = unit.drawn(now);
            format!("{id}:{:.2}:{:.2}", at[0], at[1])
        }).collect();
        // Before the order goes out, as the window draws a frame before it looks at the mouse.
        writeln!(log, "{:.1},{index},{},0,0,{:.3},{:.3},{},{},{},{},{}", time.as_secs_f64() * 1000., u8::from(matches!(part, Hold(..))),
            drawn[0], drawn[1], server[0], server[1], u8::from(right), SHOWN.load(Ordering::Relaxed), units.join("|"))?;
        if let Some(action) = action {
            ordered = Instant::now();
            presenter.actions.send(action).map_err(|_| "the game side is gone")?;
        }
    }
    log.flush()?;
    Ok(())
}

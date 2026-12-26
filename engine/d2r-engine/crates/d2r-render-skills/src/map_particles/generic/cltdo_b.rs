//! cltdofunc family B: the client do slots outside family A, from the client SKILLS function table (slot index = cltdofunc).
use super::{missile_layers, straight_units, Bound, CltDo, Ctx, GenericPlan, Launch, Layer, Registry, Row};
use crate::classfx::corpse_explosion;
use crate::classfx::warlock_fire::Wave;
use crate::map_particles::cast::{int, Creation, MissilePlan};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, charged_bolt_velocity, inner_positions, particle_seed, waypoints, world_cell, ChargedLane, ChargedMotion, Seed, LIFETIME_CAP, PATH_HIGH_SEED};
use crate::map_particles::castapi::druid;
use crate::map_particles::castapi::boss_deaths::Skyfall;
use crate::map_particles::castapi::meteor::MeteorFall;
use crate::map_particles::castapi::{CastInput, EffectMotion, EffectUnit};
use crate::map_particles::diablo::{ring_dir, CLASSIC_HZ, RING_X};
use std::sync::Arc;

/// World units per classic subtile (viewer x -> world x, y -> world z).
const SUBTILE: f32 = 2.0;
/// Most missiles one handler creates for a calc result (a larger count is an error, not a clamp).
const MAX_COUNT: i32 = 128;
/// cltmissilea .. cltmissiled columns.
const SLOT_COLUMNS: [&str; 4] = ["cltmissilea", "cltmissileb", "cltmissilec", "cltmissiled"];
/// What a bow and a crossbow shoot, by the head of the caster's clip name.
const BOW_MISSILES: [(&str, &str); 2] = [("bow_", "arrow"), ("xbw_", "bolt")];
/// Ring spray offset tables (SkillsMon RingMissileSpray gaSkillRingMissileSpreadConstY / Z), 16 entries of 22.5 degrees.
const SPRAY_X: [i32; 16] = [0, 1, 2, 2, 2, 2, 2, 1, 0, -1, -2, -2, -2, -2, -2, -1];
const SPRAY_Z: [i32; 16] = [2, 2, 2, 1, 0, -1, -2, -2, -2, -2, -2, -1, 0, 1, 2, 2];

/// What one registered family does with its cltmissile slots; the doc of each static cites the client function per id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The source body creates no client unit (target validation, sound, animation or collision state only).
    Inert,
    /// The slots are created standing at the cast target (GetCooordinates); `overlay` adds the prgoverlay on the target.
    AtTarget { slots: &'static [usize], overlay: bool },
    /// The slots are created at the caster.
    AtCaster { slots: &'static [usize] },
    /// cltmissilea flies from the caster toward the target; `no_lift` refuses a cltcalc2 Z drop.
    Toward { no_lift: bool },
    /// cltmissilea starts up to 4 subtiles from the caster toward the target (MonJump).
    Jump,
    /// cltmissilea flies at 90 degrees to the caster -> target vector.
    Perpendicular,
    /// Two cltmissilea makers from the target along the perpendicular, both ways, plus the row's SubMissile1 at the target.
    FireWall,
    /// prgcalc1 missiles at random points within aurarangecalc of the target.
    Area,
    /// calc1 missiles on the Charged Bolt waypoint path; `random` keeps 20 % of them straight.
    Lanes { random: bool },
    /// 8 (or 16) missiles around the caster from the spray table, velocity from the missile row.
    Ring,
    /// The 64-entry radial table around the caster.
    Radial,
    /// 75 EMon_ScreenShake: optional radial cltmissilea and/or castoverlay at the caster.
    RadialShake,
    /// calc1 missiles spaced across the caster -> target direction.
    Line,
    /// Two missiles toward the target, each cltmissilea or (seed bit) cltmissileb.
    Dual,
    /// cltmissilea once (radius 2) and cltmissileb five times (radius 4) at random points around the caster.
    Scatter,
    /// cltmissileb chain along the caster -> target line, then cltmissilea at the target after the chain.
    Chain,
    /// One flame of a channel toward the target, cltmissilea or (seed bit) cltmissileb, living calc1 frames.
    Channel,
    /// A flame wall: cltmissilea unveils its CltSubMissile1 over calc1 columns on both sides, which start to travel after calc2 frames.
    Wave,
    /// cltmissilea and cltmissileb fall on the target: straight down like lightning, or as the skill's cltcalcs say.
    Fall { strike: bool },
    /// The burst of the corpse at the target, by its body size.
    Corpse,
    /// The 64-entry radial table around the landing point of a player's leap, when it lands.
    Landing,
    /// cltmissilea or one of the missiles after it, by a body part of the casting monster, toward the target.
    Body { part: usize },
    /// calc5 missiles side by side toward the target: cltmissilea, or the arrow of the caster's bow.
    Fan,
    /// The cltmissile of the skill's rank (prgcalc1) at the target.
    Ranked,
    /// Druid elemental spread (Firestorm / Twister / Tornado), planned and spawned by the druid port.
    Spread { lead: bool },
}

impl Kind {
    /// (cltmissile slot, required) per slot this kind resolves.
    const fn slots(self) -> &'static [(usize, bool)] {
        match self {
            Self::Inert | Self::Spread { .. } | Self::Ring | Self::Wave | Self::Corpse | Self::Body { .. } | Self::Fan | Self::Ranked => &[],
            Self::RadialShake | Self::Landing => &[(0, false)],
            Self::AtTarget { slots: [0], .. } | Self::Fall { strike: true } => &[(0, true)],
            Self::Fall { .. } => &[(0, false), (1, false)],
            Self::AtTarget { slots: [1], .. } => &[(1, true)],
            Self::AtTarget { .. } => &[(0, true), (1, false)],
            Self::AtCaster { slots: [1] } => &[(1, true)],
            Self::AtCaster { .. } => &[(0, true)],
            Self::Dual | Self::Scatter | Self::Channel => &[(0, true), (1, false)],
            Self::Chain => &[(1, true), (0, false)],
            _ => &[(0, true)],
        }
    }
}

/// One handler family: the ids it registers, its kind and the ids it refuses with a reason.
pub(crate) struct Family {
    ids: &'static [u32],
    kind: Kind,
    refused: &'static [(u32, &'static str)],
}

/// Resolved numbers and plan indices of one planned layer.
struct Cfg {
    kind: Kind,
    /// Index into `Layer::plans` per cltmissile slot.
    slot: [Option<usize>; 4],
    /// SubMissile1 of the FireWall maker, or the prgoverlay plan of AtTarget.
    extra: Option<usize>,
    count: i32,
    radius: i32,
    /// Chain spacing (subtiles) and frame step.
    spacing: i32,
    step_frames: i32,
    /// Ring plans (first ring, second ring).
    rings: Vec<usize>,
    wave: Option<Wave>,
    fall: Option<Skyfall>,
}

/// A missile's fall on its target point.
struct Fall {
    drop: MeteorFall,
    life_s: f32,
    facing: [f32; 3],
}

impl EffectMotion for Fall {
    fn path(&self, t: f32) -> ([f32; 3], [f32; 3]) {
        // The missile stands on the target all the time; only its picture falls. Its end is on the ground.
        if t >= self.life_s || t * CLASSIC_HZ >= self.drop.frames as f32 {
            return ([0.; 3], self.facing);
        }
        let fallen = self.drop.offset(t);
        ([0, 1, 2].map(|i| self.drop.start[i] + fallen[i]), self.drop.path(t).1)
    }

    fn speed_at(&self, t: f32) -> f32 {
        self.drop.speed_at(t)
    }
}

/// One created unit: plan index, world anchor, heading and delay after the release.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    plan: usize,
    anchor: [f32; 3],
    dir: [f32; 3],
    delay_s: f32,
}

// ---------------------------------------------------------------- planning

/// A skills.txt calc column through the shared formula evaluator; an unsupported formula is an error naming it.
fn eval(cx: &Ctx, column: &str) -> Result<i32, String> {
    let formula = cx.skill.get(column).map(|v| v.trim().trim_matches('"')).unwrap_or("");
    super::formula(cx, formula).map_err(|e| format!("skills.txt {} {column}: {e}", cx.name))
}

/// The count a calc column gives: at least 1 and at most [`MAX_COUNT`], else an error.
fn count_of(cx: &Ctx, column: &str) -> Result<i32, String> {
    let n = eval(cx, column)?;
    if n < 1 || n > MAX_COUNT {
        return Err(format!("skills.txt {} {column} = {n}: the client function fires nothing or more than {MAX_COUNT}", cx.name));
    }
    Ok(n)
}

fn row_vel(cx: &Ctx, row: &Row) -> i32 {
    int(row, "Vel").unwrap_or(0) + cx.lvl as i32 * int(row, "VelLev").unwrap_or(0) / 8
}

/// Add the plan of `name` and its pCltDoFunc / pCltHitFunc layers; returns the plan index.
fn add_missile(cx: &Ctx, layer: &mut Layer, name: &str) -> Result<usize, String> {
    let row = cx.tables.missile(name)?;
    let plan = super::create::row_plan_for_generic(cx, row, Creation::Single, 0)?;
    layer.children.extend(missile_layers(cx, name)?);
    layer.plans.push(plan);
    Ok(layer.plans.len() - 1)
}

fn add_slot(cx: &Ctx, layer: &mut Layer, slot: usize, required: bool) -> Result<Option<usize>, String> {
    let column = SLOT_COLUMNS[slot];
    match cx.skill.get(column).map(|v| v.trim()).filter(|v| !v.is_empty()) {
        Some(name) => add_missile(cx, layer, name).map(Some),
        None if required => Err(format!("skills.txt {} has no {column}", cx.name)),
        None => Ok(None),
    }
}

/// cltmissilea and the missiles after it that are its variants: the same name with the next number.
fn body_missiles(cx: &Ctx) -> Result<Vec<String>, String> {
    let name = cx.skill.get("cltmissilea").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("skills.txt {} has no cltmissilea", cx.name))?;
    let first = cx.tables.missile(name)?;
    let id = int(first, "*ID").ok_or(format!("missile {name} has no number"))?;
    let stem = |name: &str| name.trim_end_matches(|c: char| c.is_ascii_digit()).to_ascii_lowercase();
    let same = |row: &&Row| row.get("Missile").is_some_and(|other| stem(other) == stem(name));
    Ok((id..).map_while(|id| cx.tables.missile_of_id(id).filter(same)).filter_map(|row| row.get("Missile").cloned()).collect())
}

/// How far a missile beside the straight one aims (subtiles): across the aim, shortened by halves to less than 2.
fn side_step(aim: [i32; 2]) -> [i32; 2] {
    let square = |v: [i32; 2]| v[0] * v[0] + v[1] * v[1];
    let mut aim = aim;
    for (short, times) in [(4, 4), (16, 2)] {
        if square(aim) < short {
            aim = aim.map(|v| v * times);
        }
    }
    let mut side = [aim[1], -aim[0]];
    while square(side) > 3 {
        side = side.map(|v| v / 2);
    }
    side
}

/// The stored velocity override of a ring spray row (Param << 6) as a missile Vel (stored = Vel << 8 * 75 / 100).
fn override_vel(param: i32) -> i32 {
    (((param << 6) * 100 / 75) >> 8).max(1)
}

impl Kind {
    fn configure(self, cx: &Ctx, layer: &mut Layer) -> Result<Cfg, String> {
        let mut cfg = Cfg { kind: self, slot: [None; 4], extra: None, count: 0, radius: 0, spacing: 1, step_frames: 1, rings: Vec::new(), wave: None, fall: None };
        match self {
            Self::Spread { lead } => {
                layer.plans.push(druid::spread_plan(cx.read, cx.id, lead, layer.func as i32)?);
                return Ok(cfg);
            }
            Self::Toward { no_lift: true } => {
                let lift = eval(cx, "cltcalc2")?;
                if lift != 0 {
                    return Err(format!("skills.txt {} cltcalc2 = {lift}: the Z drop over the missile frames is not ported", cx.name));
                }
            }
            Self::Area => {
                cfg.count = count_of(cx, "prgcalc1")?;
                cfg.radius = eval(cx, "aurarangecalc")?.max(0);
            }
            Self::Fan => {
                cfg.count = eval(cx, "calc5")?;
                if cfg.count > MAX_COUNT {
                    return Err(format!("skills.txt {} calc5 = {}: more than {MAX_COUNT} missiles", cx.name, cfg.count));
                }
                cfg.slot[0] = add_slot(cx, layer, 0, false)?;
                if cfg.slot[0].is_none() {
                    cfg.rings = BOW_MISSILES.iter().map(|(_, name)| add_missile(cx, layer, name)).collect::<Result<_, _>>()?;
                }
            }
            Self::Ranked => {
                let rank = (eval(cx, "prgcalc1")?.clamp(1, 4) - 1) as usize;
                cfg.slot[0] = match add_slot(cx, layer, rank, false)? {
                    None => add_slot(cx, layer, 0, true)?,
                    ranked => ranked,
                };
            }
            Self::Body { .. } => cfg.rings = body_missiles(cx)?.iter().map(|name| add_missile(cx, layer, name)).collect::<Result<_, _>>()?,
            Self::Lanes { .. } | Self::Line => cfg.count = count_of(cx, "calc1")?,
            // 280 up, 40 a frame.
            Self::Fall { strike: true } => cfg.fall = Some(Skyfall { frames: 7, fall_rate: 40, slide_x: 0, slide_z: 0 }),
            Self::Fall { strike: false } => {
                let [range, frames, rate, slide] = ["aurarangecalc", "cltcalc1", "cltcalc2", "cltcalc3"].map(|column| eval(cx, column));
                let (range, frames, rate, slide) = (range?, frames?, rate?, slide?);
                if range.min(frames).min(rate).min(slide) <= 0 {
                    return Err(format!("skills.txt {}: a fall needs aurarangecalc, cltcalc1, cltcalc2 and cltcalc3", cx.name));
                }
                cfg.fall = Some(Skyfall { frames: frames as u32, fall_rate: i64::from(rate), slide_x: -i64::from(slide), slide_z: 0 });
            }
            Self::Ring => cfg.count = eval(cx, "calc2")?.max(1),
            Self::Corpse => {
                layer.plans.push(corpse_explosion::plan(cx.read, cx.skill, false)?);
                return Ok(cfg);
            }
            Self::Wave => {
                let unveil = cx.tables.missile(cx.skill.get("cltmissilea").map(String::as_str).unwrap_or(""))?;
                let wall = cx.named(unveil, "CltSubMissile1")?.ok_or("the unveiling missile has no CltSubMissile1")?;
                let frames = |row: &Row, column: &str| int(row, column).unwrap_or(0).max(1) as u32;
                cfg.wave = Some(Wave {
                    half_width: eval(cx, "calc1")?.clamp(0, MAX_COUNT / 2),
                    hold_frames: eval(cx, "calc2")?.max(0) as u32,
                    period: frames(unveil, "Param1"),
                    step: frames(unveil, "Param2"),
                });
                layer.plans.push(cx.flight_plan(wall, 0)?);
                if let Some(mut trail) = cx.named(wall, "CltSubMissile2")?.and_then(|t| t.get("Missile")).and_then(|name| cx.unit_plan(name).ok()) {
                    trail.range_frames += int(wall, "Param2").unwrap_or(0).max(0) as f32;
                    layer.plans.push(trail);
                }
                return Ok(cfg);
            }
            _ => {}
        }
        for &(slot, required) in self.slots() {
            cfg.slot[slot] = add_slot(cx, layer, slot, required)?;
        }
        match self {
            Self::AtTarget { overlay: true, .. } | Self::Fall { strike: true } => {
                if let Some(name) = cx.skill.get("prgoverlay").map(|v| v.trim()).filter(|v| !v.is_empty())
                    && let Ok(plan) = cx.overlay_plan(name)
                {
                    layer.plans.push(plan);
                    cfg.extra = Some(layer.plans.len() - 1);
                }
            }
            Self::Channel => {
                let frames = eval(cx, "calc1")?.max(1) as f32;
                layer.plans.iter_mut().for_each(|flame| flame.range_frames = frames);
            }
            Self::FireWall => {
                let maker = cx.tables.missile(cx.skill.get("cltmissilea").map(String::as_str).unwrap_or(""))?;
                let sub = cx.named(maker, "SubMissile1")?.and_then(|r| r.get("Missile")).ok_or(format!("missile {} has no SubMissile1", maker.get("Missile").map(String::as_str).unwrap_or("")))?;
                cfg.extra = Some(add_missile(cx, layer, sub)?);
            }
            Self::Ring => {
                let name = cx.skill.get("cltmissilea").map(|v| v.trim()).filter(|v| !v.is_empty()).ok_or(format!("skills.txt {} has no cltmissilea", cx.name))?;
                let row = cx.tables.missile(name)?;
                let base = row_vel(cx, row);
                let passes = if cfg.count > 1 { 2 } else { 1 };
                for param in ["Param1", "Param2"].into_iter().take(passes) {
                    let vel = int(row, param).filter(|p| *p > 0).map_or(base, override_vel);
                    layer.plans.push(super::create::row_plan_for_generic(cx, row, Creation::Single, vel - base)?);
                    cfg.rings.push(layer.plans.len() - 1);
                }
                layer.children.extend(missile_layers(cx, name)?);
            }
            Self::Chain => {
                let b = cx.tables.missile(cx.skill.get("cltmissileb").map(String::as_str).unwrap_or(""))?;
                cfg.spacing = int(b, "Param1").unwrap_or(0).max(1);
                cfg.step_frames = int(b, "Param2").unwrap_or(0).max(1);
            }
            Self::RadialShake => {
                if let Some(idx) = cfg.slot[0] {
                    cfg.count = i32::from(layer.plans[idx].vel > 0);
                }
                if let Some(name) = cx.skill.get("castoverlay").map(|v| v.trim()).filter(|v| !v.is_empty()) {
                    match cx.overlay_plan(name) {
                        Ok(plan) => {
                            layer.plans.push(plan);
                            cfg.extra = Some(layer.plans.len() - 1);
                        }
                        Err(e) if cfg.slot[0].is_none() => return Err(e),
                        Err(_) => {}
                    }
                }
            }
            _ => {}
        }
        layer.nums = if self == Self::RadialShake {
            (1..=4).map(|k| i64::from(int(cx.skill, &format!("Param{k}")).unwrap_or(0))).collect()
        } else {
            vec![cfg.count as i64, cfg.radius as i64]
        };
        Ok(cfg)
    }
}

// ---------------------------------------------------------------- geometry

fn norm(dx: f32, dz: f32, fallback: [f32; 3]) -> [f32; 3] {
    let l = dx.hypot(dz);
    if l > 1e-4 { [dx / l, 0.0, dz / l] } else { fallback }
}

fn shifted(cast: &CastInput, p: [f32; 3], sx: f32, sz: f32) -> [f32; 3] {
    [p[0] + sx * SUBTILE, cast.origin[1], p[2] + sz * SUBTILE]
}

fn seed_of(cast: &CastInput) -> Seed {
    Seed { low: world_cell(cast.target)[0] as u32, high: PATH_HIGH_SEED }
}

fn below(seed: &mut Seed, n: i32) -> i32 {
    if n <= 0 { 0 } else { (seed.roll() % n as u32) as i32 }
}

/// The step pair (x, y) of SkillsMon LineMissileSpread by the sign octant of the relative target.
fn line_steps(rel: [i32; 2]) -> [i32; 2] {
    match (rel[0].signum(), rel[1].signum()) {
        (-1, -1) => [-2, 2],
        (0, -1) => [0, 2],
        (0, 1) => [0, -2],
        (1, -1) => [2, 2],
        (1, 0) => [2, 0],
        (1, 1) => [2, -2],
        (-1, 1) => [-2, -2],
        _ => [-2, 0],
    }
}

fn scatter_points(cast: &CastInput, seed: &mut Seed, centre: [f32; 3], radius: i32, count: i32) -> Vec<[f32; 3]> {
    (0..count)
        .map(|_| {
            let (x, z) = (below(seed, radius * 2) - radius, below(seed, radius * 2) - radius);
            shifted(cast, centre, x as f32, z as f32)
        })
        .collect()
}

impl Cfg {
    fn slot_plan(&self, slot: usize) -> Result<usize, String> {
        self.slot[slot].ok_or_else(|| format!("{:?}: cltmissile slot {slot} not planned", self.kind))
    }

    fn places(&self, cast: &CastInput) -> Result<Vec<Place>, String> {
        let at = |plan: usize, anchor: [f32; 3], dir: [f32; 3], delay_s: f32| Place { plan, anchor, dir, delay_s };
        let (o, t) = (cast.origin, cast.target);
        let a = self.slot_plan(0).ok();
        let face = cast.facing;
        let rel_sub = [((t[0] - o[0]) / SUBTILE).round() as i32, ((t[2] - o[2]) / SUBTILE).round() as i32];
        let mut seed = seed_of(cast);
        Ok(match self.kind {
            Kind::Inert | Kind::Spread { .. } | Kind::Lanes { .. } | Kind::Wave | Kind::Corpse => Vec::new(),
            Kind::Fall { .. } => self.slot.into_iter().flatten().chain(self.extra).map(|p| at(p, t, face, 0.0)).collect(),
            Kind::AtTarget { slots, .. } => {
                let mut out: Vec<Place> = slots.iter().filter_map(|&s| self.slot[s]).map(|p| at(p, t, face, 0.0)).collect();
                out.extend(self.extra.map(|p| at(p, t, face, 0.0)));
                out
            }
            Kind::AtCaster { slots } => slots.iter().filter_map(|&s| self.slot[s]).map(|p| at(p, o, face, 0.0)).collect(),
            Kind::Toward { .. } => vec![at(self.slot_plan(0)?, o, face, 0.0)],
            Kind::Jump => {
                let reach = (rel_sub[0].abs().max(rel_sub[1].abs()) as f32).min(4.0);
                let start = [o[0] + face[0] * reach * SUBTILE, o[1], o[2] + face[2] * reach * SUBTILE];
                vec![at(self.slot_plan(0)?, start, face, 0.0)]
            }
            Kind::Perpendicular => vec![at(self.slot_plan(0)?, o, [-face[2], 0.0, face[0]], 0.0)],
            Kind::FireWall => {
                let (maker, sub) = (self.slot_plan(0)?, self.extra.ok_or("fire wall sub-missile not planned")?);
                vec![at(maker, t, [face[2], 0.0, -face[0]], 0.0), at(maker, t, [-face[2], 0.0, face[0]], 0.0), at(sub, t, face, 0.0)]
            }
            Kind::Area => {
                let plan = self.slot_plan(0)?;
                let base = [t[0], o[1], t[2]];
                let mut out = Vec::new();
                for p in scatter_points(cast, &mut seed, base, self.radius, self.count) {
                    // Classic spawns only more than 2 subtiles from the caster (squared distance >= 4).
                    let d = [(p[0] - o[0]) / SUBTILE, (p[2] - o[2]) / SUBTILE];
                    if d[0] * d[0] + d[1] * d[1] >= 4.0 {
                        out.push(at(plan, p, face, 0.0));
                    }
                }
                out
            }
            Kind::Ring => {
                let table = |k: usize| norm(SPRAY_X[k] as f32, SPRAY_Z[k] as f32, face);
                let first = self.rings.first().copied().or(a).ok_or("ring plan not planned")?;
                let mut out: Vec<Place> = (0..16).step_by(2).map(|k| at(first, o, table(k), 0.0)).collect();
                if self.count > 1 {
                    let second = self.rings.get(1).copied().unwrap_or(first);
                    out.extend((0..).map(|k| 1 + k * self.count as usize).take_while(|&i| i < 16).map(|i| at(second, o, table(i), 0.0)));
                }
                out
            }
            Kind::Radial => {
                let plan = self.slot_plan(0)?;
                (0..RING_X.len()).map(|i| at(plan, o, ring_dir(i), 0.0)).collect()
            }
            Kind::Landing => {
                let landed = crate::world_host::others::leap_landing_s((t[0] - o[0]).hypot(t[2] - o[2])) - cast.release.time.max(0.0);
                a.into_iter().flat_map(|p| (0..RING_X.len()).map(move |i| at(p, t, ring_dir(i), landed.max(0.0)))).collect()
            }
            Kind::Body { part } => self.rings.get(usize::from(super::BODY.get()[part])).map(|&p| at(p, o, face, 0.0)).into_iter().collect(),
            Kind::Ranked => vec![at(self.slot_plan(0)?, t, face, 0.0)],
            Kind::Fan => {
                let bow = || BOW_MISSILES.iter().position(|(clip, _)| cast.clip.starts_with(clip)).map(|n| self.rings[n]);
                let side = side_step(rel_sub);
                // The first flies straight, the others on both sides by turns.
                let aim = |i: i32| {
                    let step = (i + 1) / 2 * if i % 2 == 1 { -1 } else { 1 };
                    norm((rel_sub[0] + side[0] * step) as f32, (rel_sub[1] + side[1] * step) as f32, face)
                };
                a.or_else(bow).into_iter().flat_map(|p| (0..self.count).map(move |i| at(p, o, aim(i), 0.0))).collect()
            }
            Kind::RadialShake => {
                let mut out = Vec::new();
                if let Some(p) = self.slot[0] {
                    if self.count > 0 {
                        out.extend((0..RING_X.len()).map(|i| at(p, o, ring_dir(i), 0.0)));
                    } else {
                        out.push(at(p, o, face, 0.0));
                    }
                }
                out.extend(self.extra.map(|p| at(p, o, face, 0.0)));
                out
            }
            Kind::Line => {
                if rel_sub == [0, 0] {
                    return Err("line missiles: the target is at the caster".into());
                }
                let plan = self.slot_plan(0)?;
                let [sx, sy] = line_steps(rel_sub);
                let half = self.count / 2;
                (0..self.count)
                    .map(|i| {
                        let r = [rel_sub[0] - half * sy + i * sy, rel_sub[1] - half * sx + i * sx];
                        let anchor = [o[0] + (r[0] / 6) as f32 * SUBTILE, o[1], o[2] + (r[1] / 6) as f32 * SUBTILE];
                        at(plan, anchor, norm(r[0] as f32, r[1] as f32, face), 0.0)
                    })
                    .collect()
            }
            Kind::Channel => {
                let second = self.slot[1].filter(|_| seed.roll() & 1 == 1);
                vec![at(second.or(self.slot[0]).ok_or("channel: no cltmissilea")?, o, face, 0.0)]
            }
            Kind::Dual => {
                let pick = |seed: &mut Seed| self.slot[1].filter(|_| seed.roll() & 1 == 1).or(self.slot[0]);
                (0..2).map(|_| pick(&mut seed).map(|p| at(p, o, face, 0.0))).collect::<Option<Vec<_>>>().ok_or("dual missile: no cltmissilea")?
            }
            Kind::Scatter => {
                let mut out: Vec<Place> = Vec::new();
                for (slot, radius, count) in [(0, 2, 1), (1, 4, 5)] {
                    if let Some(p) = self.slot[slot] {
                        out.extend(scatter_points(cast, &mut seed, o, radius, count).into_iter().map(|anchor| at(p, anchor, face, 0.0)));
                    }
                }
                out
            }
            Kind::Chain => {
                let link = self.slot_plan(1)?;
                let dist = (rel_sub[0] as f32).hypot(rel_sub[1] as f32).max(1.0);
                let dir = norm(rel_sub[0] as f32, rel_sub[1] as f32, face);
                let mut out = Vec::new();
                let mut reach = self.spacing;
                while (reach as f32) < dist {
                    let delay = out.len() as f32 * self.step_frames as f32 / CLASSIC_HZ;
                    out.push(at(link, [o[0] + dir[0] * reach as f32 * SUBTILE, o[1], o[2] + dir[2] * reach as f32 * SUBTILE], dir, delay));
                    reach += self.spacing;
                }
                // CastAttackWithDistanceCheck: the closing missile only within 100 subtiles.
                if let Some(p) = a.filter(|_| dist <= 100.0) {
                    out.push(at(p, t, dir, out.len() as f32 * self.step_frames as f32 / CLASSIC_HZ));
                }
                out
            }
        })
    }
}

// ---------------------------------------------------------------- units

fn motion_of<'a>(layer: &'a Layer, missile: &str) -> Option<(&'static dyn super::MissDo, &'a Layer)> {
    layer.children.iter().find_map(|b| match b {
        Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(missile) => Some((*h, l)),
        _ => None,
    })
}

fn lane_units(mp: &MissilePlan, cast: &CastInput, count: usize, random: bool) -> Vec<EffectUnit> {
    let (o, t) = (world_cell(cast.origin), world_cell(cast.target));
    let anchor = cell_centre_world(o, cast.origin[1]);
    let lifetime = (mp.range_frames.max(0.0) as u32).min(LIFETIME_CAP);
    let stored = charged_bolt_velocity(mp.vel);
    (0..count)
        .flat_map(|n| {
            let mut seed = Seed { low: (t[0] as u32).wrapping_add(n as u32), high: PATH_HIGH_SEED };
            // SetMissilePathRandom keeps a lane straight when the first roll % 100 <= 19.
            if random && seed.roll() % 100 <= 0x13 {
                return straight_units(mp, cast, &Launch { index: n, anchor: cast.origin, dir: cast.facing, delay_s: 0.0, spiral: false });
            }
            let path = waypoints(o, t, seed, lifetime);
            let positions = inner_positions(o, &path.points, stored, lifetime as usize).into_iter().map(|(p, _)| p).collect();
            let lane = ChargedLane { lane: n, origin_cell: o, target_cell: t, path, positions, lifetime_ticks: lifetime };
            let mut unit = EffectUnit::missile(mp, cast, anchor, cast.facing, 0.0);
            unit.life_s = lane.life_s();
            unit.missile_frames = Some((lifetime as f32, CLASSIC_HZ));
            unit.seed = Some(particle_seed(n));
            unit.motion = Arc::new(ChargedMotion::new(lane, anchor, cast.target));
            mp.effect_units(unit, cast.release_rel)
        })
        .collect()
}

impl CltDo for Family {
    fn ids(&self) -> &'static [u32] {
        self.ids
    }

    fn refused(&self) -> &'static [(u32, &'static str)] {
        self.refused
    }

    fn plan(&self, cx: &Ctx, func: u32) -> Result<Layer, String> {
        if !self.ids.contains(&func) {
            return Err(format!("cltdofunc {func}: not a registered id of this family"));
        }
        let mut layer = Layer::new(func, "");
        let cfg = self.kind.configure(cx, &mut layer)?;
        layer.data = Some(Arc::new(cfg));
        Ok(layer)
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        let cfg = layer.data.as_ref().and_then(|d| d.downcast_ref::<Cfg>()).ok_or_else(|| format!("cltdofunc {}: layer carries no plan", layer.func))?;
        match cfg.kind {
            Kind::Spread { .. } => return druid::spawn_spread(&layer.plans[0], cast),
            Kind::Wave => return Ok(cfg.wave.as_ref().map_or_else(Vec::new, |wave| wave.units(&layer.plans[0], layer.plans.get(1), cast))),
            Kind::Corpse => return corpse_explosion::connected_units(cast.target, cast.release.time),
            Kind::Lanes { random } => return Ok(lane_units(&layer.plans[cfg.slot_plan(0)?], cast, cfg.count as usize, random)),
            _ => {}
        }
        let mut out = Vec::new();
        for (index, place) in cfg.places(cast)?.into_iter().enumerate() {
            let mp = &layer.plans[place.plan];
            let launch = Launch { index, anchor: place.anchor, dir: place.dir, delay_s: place.delay_s, spiral: false };
            match motion_of(layer, &mp.missile) {
                Some((h, l)) => out.extend(h.spawn(l, plan, cast, &launch)?),
                None => {
                    let mut units = straight_units(mp, cast, &launch);
                    if let Some(fall) = cfg.fall.filter(|_| Some(place.plan) != cfg.extra) {
                        for unit in &mut units {
                            unit.motion = Arc::new(Fall { drop: fall.into_motion(), life_s: unit.life_s, facing: cast.facing });
                        }
                    }
                    out.extend(units);
                }
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- registry

const fn family(ids: &'static [u32], kind: Kind) -> Family {
    Family { ids, kind, refused: &[] }
}

/// 38 and 40 the search of a corpse: the animation only. 43 the leap of a monster: movement and height only. 103 War_Cleave: only a debug shape; the clip draws the sweep. 3 Ass_Melee_TargetValidate, 16 Ama_PlayDoSound, 21 Ama_Impale, 37 Pal_HolyBolt_Melee, 39 Bar_DoubleSwing_Sound, 45 Bar_Whirlwind_EndCollision, 46 Mon_ResetAnimSpeed, 47 Mon_AdvanceFrameMetrics, 49 Mon_SetSequenceFromCalc, 50 Mon_RemoveCollisionAtParam, 52 Mon_AdvanceFrameMetrics2, 59 Mon_ChargeAnim, 62 Mon_MeleeRepeat, 64 Mon_BaalTaunt_AnimCycle.
static INERT: Family = family(&[3, 16, 21, 37, 38, 39, 40, 43, 45, 46, 47, 49, 50, 52, 59, 62, 64, 103], Kind::Inert);
/// 31 Nec_TargetedMissileAtParam, 33 Nec_PoisonExplosion, 79 EMon_MissileAtParamSP1: cltmissilea at the target coordinates.
static AT_TARGET: Family = family(&[31, 33, 79], Kind::AtTarget { slots: &[0], overlay: false });
/// 78 EMon_MissileAtParam, 91 the prisons of the uber bosses: cltmissilea and cltmissileb at the target coordinates.
static AT_TARGET_AB: Family = family(&[78, 91], Kind::AtTarget { slots: &[0, 1], overlay: false });
/// 36 Pal_FistOfHeavens: cltmissilea at the target and the prgoverlay on it.
static FIST: Family = family(&[36], Kind::AtTarget { slots: &[0], overlay: true });
/// 14, an event only: the missile of the released charge at its target.
static RELEASE: Family = family(&[14], Kind::AtTarget { slots: &[0], overlay: true });
/// 84, an event only: the lightning of Thunder Storm.
static STRIKE: Family = family(&[84], Kind::Fall { strike: true });
/// 92, an event only: the meteors of Armageddon and the effects of items.
static FALL: Family = family(&[92], Kind::Fall { strike: false });
/// 6 Ass_AuraLevel_SpawnMissileCharge: cltmissilea at the caster (a fresh cast, charge counter 0).
static AT_CASTER: Family = family(&[6], Kind::AtCaster { slots: &[0] });
/// 73 EMon_CastAttackMissileB: cltmissileb at the caster.
static AT_CASTER_B: Family = family(&[73], Kind::AtCaster { slots: &[1] });
/// 24 Sor_Inferno: the holder of the cast repeats it.
static CHANNEL: Family = family(&[24], Kind::Channel);
/// 18 Ama_GuidedArrow, 27 Sor_MissileWithChargeCount, 29 Sor_SimpleMakeMissile, 57 Mon_DirectionalBeam, 66 Mon_ArrowModifier_MakeMissile, 113 bolt: cltmissilea from the caster toward the target.
static TOWARD: Family = family(&[18, 27, 29, 57, 66, 113], Kind::Toward { no_lift: false });
/// 72 EMon_MissileAtOwnerWithZ: cltmissilea at the owner (lob rows), no Z drop.
static TOWARD_OWNER: Family = family(&[72], Kind::Toward { no_lift: true });
/// 51 Mon_JumpMissileTowardTarget.
static JUMP: Family = family(&[51], Kind::Jump);
/// 70 EMon_PerpendicularMissile, 81 EMon_PerpendicularMissile2.
static PERPENDICULAR: Family = family(&[70, 81], Kind::Perpendicular);
/// 26 Sor_FrostNova (the Fire Wall maker pair body): two makers from the target along the perpendicular and the sub-missile.
static FIRE_WALL: Family = family(&[26], Kind::FireWall);
/// 5 Ass_AuraLevel_SpawnMissileRandom (SKILL_SpawnRandomMissilesInArea).
static AREA: Family = family(&[5], Kind::Area);
/// 23 Sor_LinearMissileCount (SKILLSMON_SetMissilePathLinear).
static LANES: Family = family(&[23], Kind::Lanes { random: false });
/// 58 Mon_RandomScatterMissiles (SKILLSMON_SetMissilePathRandom).
static LANES_RANDOM: Family = family(&[58], Kind::Lanes { random: true });
/// 55 Mon_RingMissileSpray.
static RING: Family = family(&[55], Kind::Ring);
/// 61 Mon_RadialMissileExplosion.
static RADIAL: Family = family(&[61], Kind::Radial);
/// 75 EMon_ScreenShake: radial cltmissilea and/or castoverlay at the caster.
static RADIAL_SHAKE: Family = family(&[75], Kind::RadialShake);
/// 83: returns 0 without a confirmed target unit and falls through to srvmissile[0] when present.
static TARGET_FALLBACK: Family = family(&[83], Kind::Inert);
/// 60 Mon_LineMissileSpread.
static LINE: Family = family(&[60], Kind::Line);
/// 54 Mon_RandomDualMissile.
static DUAL: Family = family(&[54], Kind::Dual);
/// 63 Mon_ScatterDoubleMissile (SKILLS_CreateMissileScatter radius 2 x 1 and radius 4 x 5; the 16-unit quadrant sub-offsets are not applied).
static SCATTER: Family = family(&[63], Kind::Scatter);
/// 76 EMon_DelayedLineMissileChain.
static CHAIN: Family = family(&[76], Kind::Chain);
/// 67 Dru_ShapeShift_FwdArc (Firestorm lead), 68 / 69 Twister and Tornado spreads (SKILLSDRU_CltCreateElementalMissiles).
static SPREAD_LEAD: Family = family(&[67], Kind::Spread { lead: true });
/// 32 Nec_CorpseExplosion, 98 its trap form.
static CORPSE: Family = family(&[32, 98], Kind::Corpse);
/// 100 War_FlameWave.
static WAVE: Family = family(&[100], Kind::Wave);
/// 44 Leap.
static LANDING: Family = family(&[44], Kind::Landing);
/// 74 the imp's teleport: cltmissileb where the imp goes.
static AT_TARGET_B: Family = family(&[74], Kind::AtTarget { slots: &[1], overlay: false });
/// 94 the skull of an Oblivion Knight, 95 the missile of a skeleton mage.
static BODY_10: Family = family(&[94], Kind::Body { part: 10 });
static BODY_11: Family = family(&[95], Kind::Body { part: 11 });
/// 101 the sigils.
static RANKED: Family = family(&[101], Kind::Ranked);
/// 104 Mirrored Blades, Echoing Strike and Blade Warp.
static FAN: Family = family(&[104], Kind::Fan);
static SPREAD: Family = family(&[68, 69], Kind::Spread { lead: false });

const WEAPON: &str = "reads the equipped weapon and ammo; the attack and throw modules draw it from the caster's item";
const STREAM: &str = "one missile of a stream per call; the monster missile module draws the whole stream from the server function";
const PETS: &str = "one missile per summoned demon; the Warlock module draws it";
const OWN: &str = "only skills of the installed game use it, each with a module of its own";

/// Slots another module draws.
static REFUSALS: Family = Family {
    ids: &[],
    kind: Kind::Inert,
    refused: &[
        (1, WEAPON),
        (2, WEAPON),
        (42, WEAPON),
        (48, STREAM),
        (56, STREAM),
        (71, STREAM),
        (97, OWN),
        (99, OWN),
        (102, PETS),
        (105, PETS),
        (106, "a missile only when the skill names one, for calc1 frames; the Warlock module draws the binding"),
        (108, OWN),
        (109, "a nova only while the unit carries the flag of a charged blast; the Warlock module draws it"),
    ],
};

static ENTRIES: Registry<dyn CltDo> = &[
    &CHANNEL,
    &CORPSE,
    &WAVE,
    &INERT,
    &AT_TARGET,
    &AT_TARGET_AB,
    &FIST,
    &RELEASE,
    &STRIKE,
    &FALL,
    &AT_CASTER,
    &AT_CASTER_B,
    &TOWARD,
    &TOWARD_OWNER,
    &JUMP,
    &PERPENDICULAR,
    &FIRE_WALL,
    &AREA,
    &LANES,
    &LANES_RANDOM,
    &RING,
    &RADIAL,
    &RADIAL_SHAKE,
    &TARGET_FALLBACK,
    &LINE,
    &DUAL,
    &SCATTER,
    &CHAIN,
    &SPREAD_LEAD,
    &SPREAD,
    &LANDING,
    &AT_TARGET_B,
    &BODY_10,
    &BODY_11,
    &RANKED,
    &FAN,
    &REFUSALS,
];

pub(crate) fn register() -> Registry<dyn CltDo> {
    ENTRIES
}

#[cfg(test)]
mod tests {
    use super::super::{audit, coverage, lookup, FuncKind, Tables};
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    /// Every distinct non-zero cltdofunc id of the installed skills table outside family A.
    const TABLE_IDS: [u32; 70] = [
        1, 2, 3, 5, 6, 16, 18, 21, 23, 24, 26, 27, 29, 31, 32, 33, 36, 37, 39, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 66, 68, 69, 70, 71, 72, 73, 74, 75, 76, 78, 79, 81, 83, 94, 95, 97, 98, 99, 100, 101,
        102, 103, 104, 105, 106, 108, 109, 113,
    ];
    const FAMILY_A: [u32; 5] = [17, 28, 19, 25, 30];

    const SKILLS: &str = "skill\t*Id\tcltdofunc\tcltmissilea\tcltmissileb\tParam1\tParam2\tcalc1\tcalc2\tcltcalc2\tprgcalc1\taurarangecalc\n\
        inert\t801\t3\t\t\t\t\t\t\t\t\t\n\
        counted\t802\t23\tbolt\t\t4\t2\tpar1+(lvl-1)*par2\t\t\t\t\n\
        bad\t803\t23\tbolt\t\t\t\trand(1,2)\t\t\t\t\n\
        lifted\t804\t72\tbolt\t\t\t\t\t\t7\t\t\n";
    const MISSILES: &str = "Missile\tVel\tRange\nbolt\t10\t30\n";

    fn files() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (SKILLS_TXT.to_string(), SKILLS.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), MISSILES.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({}).to_string().into_bytes()),
        ])
    }

    fn with_ctx<T>(id: u32, f: impl FnOnce(&Ctx) -> T) -> T {
        let files = files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let tables = Tables::read(&read).unwrap();
        let skill = tables.skill(id).unwrap();
        let cx = Ctx { read: &read, tables: &tables, skill, id, name: skill.get("skill").map(String::as_str).unwrap_or(""), lvl: 3 };
        f(&cx)
    }

    fn cast() -> CastInput {
        CastInput {
            origin: [100.0, 0.0, 100.0],
            target: [120.0, 0.0, 100.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.0, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        }
    }

    fn cfg(kind: Kind) -> Cfg {
        Cfg { kind, slot: [Some(0), Some(1), None, None], extra: Some(2), count: 3, radius: 4, spacing: 2, step_frames: 5, rings: Vec::new(), wave: None, fall: None }
    }

    #[test]
    fn ids_and_refusals_are_disjoint_and_leave_family_a_alone() {
        assert_eq!(audit(), Vec::<String>::new());
        let (ids, refused) = coverage(FuncKind::CltDo);
        let ours: BTreeSet<u32> = register().iter().flat_map(|h| h.ids()).copied().collect();
        let refusals: BTreeSet<u32> = register().iter().flat_map(|h| h.refused()).map(|(id, _)| *id).collect();
        assert!(ours.is_disjoint(&refusals));
        assert!(FAMILY_A.iter().all(|a| !ours.contains(a) && !refusals.contains(a)));
        assert!(ours.iter().all(|id| ids.contains(id)) && refusals.iter().all(|id| refused.iter().any(|(r, _)| r == id)));
        assert!(register().iter().flat_map(|h| h.refused()).all(|(_, why)| why.len() > 20));
    }

    #[test]
    fn every_table_id_outside_family_a_is_ported_or_refused() {
        let decided: BTreeSet<u32> = register().iter().flat_map(|h| h.ids().iter().copied().chain(h.refused().iter().map(|(id, _)| *id))).collect();
        let missing: Vec<u32> = TABLE_IDS.iter().copied().filter(|id| !decided.contains(id)).collect();
        assert_eq!(missing, Vec::<u32>::new());
        assert_eq!(TABLE_IDS.iter().collect::<BTreeSet<_>>().len(), TABLE_IDS.len());
    }

    #[test]
    fn lookup_names_the_reason_of_a_refused_id() {
        let all = || register().iter().copied();
        let err = |f| lookup(FuncKind::CltDo, f, all(), |h| h.ids(), |h| h.refused()).map(|_| ()).unwrap_err();
        assert!(err(97).contains("a module of its own"));
        assert!(err(56).starts_with("cltdofunc 56 refused: one missile of a stream"));
        for ported in [24, 26, 32, 33, 91, 75, 83, 113] {
            assert!(lookup(FuncKind::CltDo, ported, all(), |h| h.ids(), |h| h.refused()).is_ok(), "{ported}");
        }
    }

    #[test]
    fn calc_columns_use_the_shared_evaluator() {
        with_ctx(802, |cx| assert_eq!(eval(cx, "calc1"), Ok(8)));
        with_ctx(802, |cx| assert_eq!(count_of(cx, "calc1"), Ok(8)));
        let err = with_ctx(803, |cx| eval(cx, "calc1")).unwrap_err();
        assert!(err.contains("bad") && err.contains("calc1"), "{err}");
    }

    #[test]
    fn inert_family_plans_without_units_and_a_z_lift_is_refused() {
        let layer = with_ctx(801, |cx| INERT.plan(cx, 3)).unwrap();
        assert!(layer.plans.is_empty() && layer.children.is_empty());
        let cfg = layer.data.as_ref().and_then(|d| d.downcast_ref::<Cfg>()).unwrap();
        assert_eq!(cfg.places(&cast()), Ok(Vec::new()));
        let err = with_ctx(804, |cx| TOWARD_OWNER.plan(cx, 72)).unwrap_err();
        assert!(err.contains("cltcalc2 = 7"), "{err}");
        assert!(with_ctx(801, |cx| TOWARD.plan(cx, 3)).unwrap_err().contains("not a registered id"));
    }

    #[test]
    fn fire_wall_makers_leave_the_target_both_ways_with_the_sub_missile() {
        let places = cfg(Kind::FireWall).places(&cast()).unwrap();
        assert_eq!(places.len(), 3);
        assert_eq!((places[0].dir, places[1].dir), ([0.0, 0.0, -1.0], [0.0, 0.0, 1.0]));
        assert!(places.iter().all(|p| p.anchor == cast().target));
        assert_eq!(places[2].plan, 2);
    }

    #[test]
    fn perpendicular_and_toward_start_at_the_caster() {
        let perpendicular = cfg(Kind::Perpendicular).places(&cast()).unwrap();
        assert_eq!((perpendicular[0].anchor, perpendicular[0].dir), (cast().origin, [0.0, 0.0, 1.0]));
        let toward = cfg(Kind::Toward { no_lift: false }).places(&cast()).unwrap();
        assert_eq!(toward[0].dir, [1.0, 0.0, 0.0]);
        let target = cfg(Kind::AtTarget { slots: &[0, 1], overlay: true }).places(&cast()).unwrap();
        assert_eq!(target.iter().map(|p| p.plan).collect::<Vec<_>>(), vec![0, 1, 2]);
        let jump = cfg(Kind::Jump).places(&cast()).unwrap();
        assert_eq!(jump[0].anchor, [108.0, 0.0, 100.0]);
    }

    #[test]
    fn area_points_are_seeded_inside_the_radius_and_clear_of_the_caster() {
        let c = cfg(Kind::Area);
        let (a, b) = (c.places(&cast()).unwrap(), c.places(&cast()).unwrap());
        assert_eq!(a, b);
        assert!(a.len() <= 3);
        for p in &a {
            assert!((p.anchor[0] - 120.0).abs() <= 4.0 * SUBTILE && (p.anchor[2] - 100.0).abs() <= 4.0 * SUBTILE);
            let d = [(p.anchor[0] - 100.0) / SUBTILE, (p.anchor[2] - 100.0) / SUBTILE];
            assert!(d[0] * d[0] + d[1] * d[1] >= 4.0);
        }
    }

    #[test]
    fn ring_spray_and_radial_tables() {
        let mut c = cfg(Kind::Ring);
        c.count = 1;
        let one = c.places(&cast()).unwrap();
        assert_eq!(one.len(), 8);
        assert_eq!(one[0].dir, [0.0, 0.0, 1.0]);
        c.count = 2;
        assert_eq!(c.places(&cast()).unwrap().len(), 16);
        let radial = cfg(Kind::Radial).places(&cast()).unwrap();
        assert_eq!(radial.len(), 64);
        assert!(radial.iter().all(|p| (p.dir[0].hypot(p.dir[2]) - 1.0).abs() < 1e-4));
    }

    #[test]
    fn line_spread_steps_follow_the_target_octant() {
        assert_eq!(line_steps([5, 0]), [2, 0]);
        assert_eq!(line_steps([-5, 0]), [-2, 0]);
        assert_eq!(line_steps([0, -3]), [0, 2]);
        assert_eq!(line_steps([-4, -4]), [-2, 2]);
        assert_eq!(line_steps([3, 3]), [2, -2]);
        let line = cfg(Kind::Line).places(&cast()).unwrap();
        assert_eq!(line.len(), 3);
        let mut at_caster = cast();
        at_caster.target = at_caster.origin;
        assert!(cfg(Kind::Line).places(&at_caster).unwrap_err().contains("at the caster"));
    }

    #[test]
    fn chain_links_are_spaced_delayed_and_closed_by_the_target_missile() {
        let places = cfg(Kind::Chain).places(&cast()).unwrap();
        assert_eq!(places.iter().filter(|p| p.plan == 1).count(), 4);
        assert_eq!(places.last().unwrap().plan, 0);
        assert!((places[1].delay_s - 5.0 / CLASSIC_HZ).abs() < 1e-6 && places[1].anchor == [108.0, 0.0, 100.0]);
        assert_eq!(places.last().unwrap().anchor, cast().target);
    }

    #[test]
    fn a_leap_rings_the_landing_point_when_it_lands() {
        let places = cfg(Kind::Landing).places(&cast()).unwrap();
        assert_eq!(places.len(), 64);
        assert!(places.iter().all(|p| p.anchor == cast().target && p.plan == 0));
        // 10 subtiles at 14.0625 a second after a take-off of 5 frames.
        assert!((places[0].delay_s - (0.2 + 10.0 / 14.0625)).abs() < 1e-4, "{}", places[0].delay_s);
        let mut none = cfg(Kind::Landing);
        none.slot = [None; 4];
        assert!(none.places(&cast()).unwrap().is_empty(), "MonLeapAttack names no missile");
    }

    #[test]
    fn a_monsters_body_part_picks_the_missile() {
        let mut mage = cfg(Kind::Body { part: 11 });
        mage.rings = vec![7, 8, 9];
        let shot = |choice: u8| {
            let mut body = [0; 16];
            body[11] = choice;
            super::super::with_body(body, || mage.places(&cast())).unwrap()
        };
        assert_eq!((shot(0)[0].plan, shot(2)[0].plan, shot(2)[0].anchor), (7, 9, cast().origin));
        assert!(shot(3).is_empty(), "no such missile");
        assert_eq!(mage.places(&cast()).unwrap()[0].plan, 7, "the part of one cast is not kept");
    }

    #[test]
    fn a_fan_spreads_by_turns_on_both_sides_of_the_aim() {
        assert_eq!((side_step([10, 0]), side_step([0, 10]), side_step([1, 0])), ([0, -1], [1, 0], [0, -1]));
        let mut fan = cfg(Kind::Fan);
        fan.count = 5;
        let z: Vec<f32> = fan.places(&cast()).unwrap().iter().map(|p| p.dir[2] / p.dir[0] * 10.0).map(f32::round).collect();
        assert_eq!(z, [0.0, 1.0, -1.0, 2.0, -2.0]);
        fan.slot = [None; 4];
        fan.rings = vec![3, 4];
        assert!(fan.places(&cast()).unwrap().is_empty(), "a melee weapon shoots nothing");
        let mut bow = cast();
        bow.clip = "xbw_attack1".into();
        assert!(fan.places(&bow).unwrap().iter().all(|p| p.plan == 4));
    }

    #[test]
    fn dual_and_scatter_are_deterministic_per_cast() {
        let (a, b) = (cfg(Kind::Dual).places(&cast()).unwrap(), cfg(Kind::Dual).places(&cast()).unwrap());
        assert_eq!((a.len(), a), (2, b));
        let scatter = cfg(Kind::Scatter).places(&cast()).unwrap();
        assert_eq!((scatter.iter().filter(|p| p.plan == 0).count(), scatter.iter().filter(|p| p.plan == 1).count()), (1, 5));
    }

    #[test]
    fn the_ring_velocity_override_is_a_stored_velocity() {
        assert_eq!((override_vel(12), override_vel(3), override_vel(1)), (4, 1, 1));
    }

    fn ported_files() -> BTreeMap<String, Vec<u8>> {
        let skills = "skill\t*Id\tsrvdofunc\tlob\tsrvmissile\tcltdofunc\tcltmissilea\tcastoverlay\tParam1\tParam2\tParam3\tParam4\n\
            burst33\t811\t63\t\t\t33\tburst\t\t\t\t\t\n\
            shake75_ring\t812\t20\t\t\t75\tbolt\t\t4\t5\t20\t15\n\
            shake75_ovl\t813\t20\t\t\t75\t\tstomp_dust\t4\t5\t25\t15\n\
            fall83\t814\t65\t\tbolt\t83\t\t\t\t\t\t\n\
            fall83_lob\t815\t65\t1\tbolt\t83\t\t\t\t\t\t\n\
            fall83_bare\t816\t65\t\t\t83\t\t\t\t\t\t\n\
            bolt113\t817\t8\t\t\t113\tbolt\t\t\t\t\t\n";
        let missiles = "Missile\tVel\tRange\nbolt\t12\t30\nburst\t0\t15\n";
        let overlays = "overlay\tFilename\tAnimRate\tCharacter\nstomp_dust\tstompdust\t256\tcommon\n";
        let vfx = |fx: &str| json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": fx}]}]}).to_string().into_bytes();
        BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (MISSILES_JSON.to_string(), json!({"bolt": "ent_bolt", "burst": "ent_burst"}).to_string().into_bytes()),
            ("data/hd/missiles/ent_bolt.json".to_string(), vfx("fx/bolt.particles")),
            ("data/hd/missiles/ent_burst.json".to_string(), vfx("fx/burst.particles")),
            ("data/global/excel/overlay.txt".to_string(), overlays.as_bytes().to_vec()),
            ("data/hd/overlays/common/stomp_dust.json".to_string(), vfx("fx/stomp_dust.particles")),
            ("data/global/overlays/stompdust.dcc".to_string(), vec![0x74, 6, 1, 14, 0, 0, 0]),
        ])
    }

    #[test]
    fn cltdofunc_33_75_83_and_113_resolve_and_spawn() {
        let files = ported_files();
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let c = cast();
        let burst = super::super::plan(&read, 811, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(burst.len(), 1);
        assert_eq!((burst[0].anchor, burst[0].program.as_str()), (c.target, "fx/burst.particles"));

        let ring_gp = super::super::plan(&read, 812, 1).unwrap();
        let ring_nums = ring_gp.layers.iter().find_map(|b| match b {
            Bound::CltDo(_, l) => Some(l.nums.clone()),
            _ => None,
        });
        assert_eq!(ring_nums, Some(vec![4, 5, 20, 15]));
        let ring_units = ring_gp.spawn(&c).unwrap();
        assert_eq!(ring_units.len(), 64);
        assert!(ring_units.iter().all(|u| u.anchor == c.origin && u.program == "fx/bolt.particles"));

        let ovl_units = super::super::plan(&read, 813, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(ovl_units.len(), 1);
        assert_eq!((ovl_units[0].anchor, ovl_units[0].program.as_str()), (c.origin, "fx/stomp_dust.particles"));

        let f83 = super::super::plan(&read, 814, 1).unwrap();
        let f83_units = f83.spawn(&c).unwrap();
        assert_eq!(f83_units.len(), 1);
        assert_eq!((f83_units[0].anchor, f83_units[0].program.as_str()), (c.origin, "fx/bolt.particles"));
        let f83_lob = super::super::plan(&read, 815, 1).unwrap();
        assert!(f83_lob.create.lob());
        assert_eq!(f83_lob.spawn(&c).unwrap().len(), 1);
        assert!(super::super::plan(&read, 816, 1).unwrap_err().contains("srvdofunc 65"));

        let b113 = super::super::plan(&read, 817, 1).unwrap().spawn(&c).unwrap();
        assert_eq!(b113.len(), 1);
        assert_eq!((b113[0].anchor, b113[0].motion.path(0.2).1, b113[0].program.as_str()), (c.origin, c.facing, "fx/bolt.particles"));
    }

    #[test]
    fn cltdo_b_allows_multi_hop_always_explode_carrier_and_rejects_orphan_null() {
        let skills = "skill\t*Id\tsrvdofunc\tcltdofunc\tcltmissilea\n\
            hop_exp\t818\t8\t29\thop_a\n\
            dead_null\t819\t8\t29\tdead_a\n";
        let missiles = "Missile\t*ID\tCelFile\tVel\tRange\tpCltDoFunc\tpCltHitFunc\tCltHitSubMissile1\tAlwaysExplode\tExplosionMissile\n\
            hop_a\t1\tnull\t10\t4\t1\t3\thop_b\t\t\n\
            hop_b\t2\tnull\t10\t4\t1\t\t\t1\tburst\n\
            dead_a\t3\tnull\t10\t4\t1\t3\t\t\t\n\
            burst\t4\t\t0\t12\t\t\t\t\t\n";
        let vfx = json!({"entities": [{"name": "entity_root", "components": [{"type": "VfxDefinitionComponent", "filename": "fx/burst.particles"}]}]}).to_string().into_bytes();
        let empty = json!({"entities": []}).to_string().into_bytes();
        let files = BTreeMap::from([
            (SKILLS_TXT.to_string(), skills.as_bytes().to_vec()),
            (MISSILES_TXT.to_string(), missiles.as_bytes().to_vec()),
            (
                MISSILES_JSON.to_string(),
                json!({"hop_a": "null", "hop_b": "null", "dead_a": "null", "burst": "ent_burst"}).to_string().into_bytes(),
            ),
            ("data/hd/missiles/ent_burst.json".to_string(), vfx),
            ("data/hd/missiles/null.json".to_string(), empty),
        ]);
        let read = |rel: &str| files.get(rel).cloned().ok_or(format!("{rel}: missing"));
        let gp = super::super::plan(&read, 818, 1).unwrap();
        let units = gp.spawn(&cast()).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].program, "fx/burst.particles");
        assert_eq!(super::super::plan(&read, 819, 1).unwrap_err(), "data/hd/missiles/null.json: no program");
    }
}

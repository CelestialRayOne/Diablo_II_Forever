//! cltdofunc 17 (fan), 19 (spray), 20 (volley), 22 (blade), 25 (ring), 28 (target drop), 30 (curse) and 35 (spiral): the client
//! missiles of one cast. Also the start function 47, whose missile falls onto the target.
use super::{missile_layers, straight_units, Bound, CltDo, Ctx, GenericPlan, Launch, Layer, Registry, Row};
use crate::classfx::amazon::{fan, strike_lanes_with_facing};
use crate::classfx::charged_bolt_path;
use crate::map_particles::cast::{int, Creation, MissilePlan};
use crate::map_particles::castapi::chargedbolt::{cell_centre_world, charged_bolt_velocity, world_cell, ChargedPlan, LIFETIME_CAP};
use crate::map_particles::castapi::meteor::MeteorFall;
use crate::map_particles::castapi::{CastInput, EffectUnit};
use crate::map_particles::diablo::{ring_dir, RING_X};
use super::formula;
use std::sync::Arc;

const FAN: u32 = 17;
const SPRAY: u32 = 19;
const VOLLEY: u32 = 20;
const BLADE: u32 = 22;
const RING: u32 = 25;
const DROP: u32 = 28;
const CURSE: u32 = 30;
const SPIRAL: u32 = 35;
/// The start function (cltstfunc) of the catapults.
const FALL: i32 = 47;
/// Most missiles one fan or spray creates; a larger calc1 is refused, not clamped.
const MAX_COUNT: i32 = 64;
/// The missiles.txt row the curse function creates at the target; its pCltDoFunc 17 scatters the drops.
const CURSE_CENTRE: &str = "cursecenter";
/// Clip prefix of a crossbow cast: the fan then shoots cltmissileb instead of cltmissilea.
const CROSSBOW_CLIP: &str = "xbw_";

pub(crate) struct CltDoA;
pub(crate) static HANDLER: CltDoA = CltDoA;

/// What a planned layer draws; `Layer::plans` holds the missiles it names.
enum Shape {
    /// No client missile, a zero count, or a ring the creation stage already draws.
    Empty,
    /// 17: `count` missiles; `other` is the index of cltmissileb in `plans` (0 when it is the same row), `start` that of the
    /// missile of the start function.
    Fan { count: usize, other: usize, start: Option<usize> },
    /// 19: `count` missiles created at the target, `size` the collision footprint of the path stop.
    Spray { count: usize, size: u8 },
    /// 20: `count` missiles one after another, each at the next monster within `range` subtiles; the animation goes back by
    /// `rollback` percent between two.
    Volley { count: usize, other: usize, range: i32, rollback: i32 },
    Ring,
    Drop,
    Spiral,
    /// Start function 47: the missile comes down by `rate` units of height a frame.
    Fall { rate: i32 },
    /// 30: `cast` = the cltmissilec of the start function, `area` = the cursecenter at the target.
    Curse { cast: bool, area: bool },
}

impl CltDo for CltDoA {
    fn ids(&self) -> &'static [u32] {
        &[FAN, SPRAY, VOLLEY, BLADE, RING, DROP, CURSE, SPIRAL]
    }

    fn plan(&self, cx: &Ctx, func: u32) -> Result<Layer, String> {
        match func {
            FAN => fan_plan(cx),
            SPRAY => spray_plan(cx),
            VOLLEY => volley_plan(cx),
            BLADE => blade_plan(cx),
            RING => ring_plan(cx),
            DROP => drop_plan(cx),
            CURSE => curse_plan(cx),
            SPIRAL => spiral_plan(cx),
            other => Err(format!("cltdofunc {other} is not a cltdo_a id")),
        }
    }

    fn spawn(&self, layer: &Layer, plan: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
        let shape = layer.data.as_ref().and_then(|d| d.downcast_ref::<Shape>()).ok_or(format!("cltdofunc {}: layer without its plan data", layer.func))?;
        let mut units = match shape {
            Shape::Empty => Vec::new(),
            Shape::Fan { count, other, start } => {
                let mut units = fan_units(layer, plan, cast, *count, *other)?;
                if let Some(index) = *start {
                    units.extend(fly(layer, plan, plan_at(layer, index)?, cast, &at_start(cast, index, 2.0), false)?);
                }
                units
            }
            Shape::Spray { count, size } => spray_units(layer, plan, cast, *count, *size)?,
            Shape::Volley { count, other, range, rollback } => volley_units(layer, plan, cast, (*count, *other), *range, *rollback)?,
            Shape::Ring => ring_units(layer, plan, cast)?,
            Shape::Spiral => {
                let launch = Launch { spiral: true, ..launch(0, cast.origin, cast.facing) };
                fly(layer, plan, plan_at(layer, 0)?, cast, &launch, false)?
            }
            Shape::Drop => fly(layer, plan, plan_at(layer, 0)?, cast, &launch(0, target_cell(cast), cast.facing), false)?,
            Shape::Fall { rate } => falling_units(layer, plan, cast, *rate)?,
            Shape::Curse { cast: flies, area } => curse_units(layer, plan, cast, *flies, *area)?,
        };
        if let Some(first) = units.first_mut() {
            first.policies.push(rule(layer.func).to_string());
        }
        Ok(units)
    }
}

static ENTRIES: Registry<dyn CltDo> = &[&HANDLER];

pub(crate) fn register() -> Registry<dyn CltDo> {
    ENTRIES
}

/// What the start function of a skill draws when it has a layer of its own.
pub(super) fn start_layer(cx: &Ctx) -> Result<Option<Bound>, String> {
    let name = text(cx.skill, "cltmissilea");
    if int(cx.skill, "cltstfunc") != Some(FALL) || name.is_empty() {
        return Ok(None);
    }
    let rate = calc(cx, "cltcalc1")?;
    Ok(Some(Bound::CltDo(&HANDLER, layer_of(cx, FALL as u32, vec![missile_plan(cx, name, 0)?], Shape::Fall { rate })?)))
}

fn rule(func: u32) -> &'static str {
    match func {
        FAN => "cltdofunc 17 Ama_MultiShotArrows (legacy client reconstruction): calc1 missiles fan across the target by the perpendicular rule, cltmissilea or (crossbow clip, HYPOTHESIS) cltmissileb, from the caster root",
        SPRAY => "cltdofunc 19 Ama_LinearMissileSpray (legacy client reconstruction): calc1 cltmissilea created at the target and aimed at 2 * target - caster on the charged-bolt linear path",
        RING => "cltdofunc 25 Nova (legacy client reconstruction): the 64-entry ring of cltmissilea from the caster at Vel + VelLev * lvl / 8 + cltcalc1",
        VOLLEY => "cltdofunc 20: calc1 missiles, the first at the target and the next ones at the monsters within aurarangecalc by their unit number, Param6 percent of the action time apart; cltmissilea or (crossbow clip) cltmissileb",
        BLADE => "cltdofunc 22: cltmissilea at the struck target for calc2 frames",
        47 => "cltstfunc 47: cltmissilea falls onto the target for its Range, cltcalc1 units a frame, from the side of the caster's number in its monster chain",
        SPIRAL => "cltdofunc 35: cltmissilea from the caster out along path type 14",
        DROP => "cltdofunc 28 (legacy client reconstruction): cltmissilea created at the target cell at the release, its Range the missile clock",
        _ => "cltdofunc 30 Curse (legacy client reconstruction): cltmissilec from the caster toward the target as the cast starts (cltstfunc 18) and the cursecenter (pCltDoFunc 17) at the target when cltmissilea names the drop",
    }
}

fn text<'a>(row: &'a Row, column: &str) -> &'a str {
    row.get(column).map(|s| s.trim().trim_matches('"')).unwrap_or("")
}

/// A skills.txt formula column at the skill's level and parameters; empty is 0, an unported term is `Err`.
fn calc(cx: &Ctx, column: &str) -> Result<i32, String> {
    formula(cx, text(cx.skill, column)).map_err(|e| format!("{} {column}: {e}", cx.name))
}

fn count_of(cx: &Ctx) -> Result<usize, String> {
    let n = calc(cx, "calc1")?;
    if !(0..=MAX_COUNT).contains(&n) {
        return Err(format!("{}: calc1 {n} outside 0..={MAX_COUNT} missiles", cx.name));
    }
    Ok(n as usize)
}

/// The missiles.txt row `name` with a formula Range (`par2`, `5+2*lvl`) evaluated at the skill's parameters.
fn missile_row(cx: &Ctx, name: &str) -> Result<Row, String> {
    let mut row = cx.tables.missile(name)?.clone();
    let range = text(&row, "Range").to_string();
    if !range.is_empty() && range.parse::<i32>().is_err() {
        let frames = formula(cx, &range).map_err(|e| format!("missile {name} Range {range:?}: {e}"))?;
        if frames <= 0 {
            return Err(format!("missile {name} Range {range:?} evaluates to {frames}"));
        }
        row.insert("Range".into(), frames.to_string());
    }
    Ok(row)
}

/// A flying plan when the row has a velocity (`extra_vel` included), else a standing unit whose Range is its clock.
fn missile_plan(cx: &Ctx, name: &str, extra_vel: i32) -> Result<MissilePlan, String> {
    let row = missile_row(cx, name)?;
    super::create::row_plan_for_generic(cx, &row, Creation::Single, extra_vel)
}

/// The layer of `plans` with the client functions of their missile rows resolved as children.
fn layer_of(cx: &Ctx, func: u32, plans: Vec<MissilePlan>, shape: Shape) -> Result<Layer, String> {
    let mut layer = Layer::new(func, "");
    let mut seen = Vec::new();
    for p in &plans {
        if !seen.contains(&p.missile.to_ascii_lowercase()) {
            seen.push(p.missile.to_ascii_lowercase());
            layer.children.extend(missile_layers(cx, &p.missile)?);
        }
    }
    layer.nums = match shape {
        Shape::Fan { count, .. } | Shape::Spray { count, .. } | Shape::Volley { count, .. } => vec![count as i64],
        _ => Vec::new(),
    };
    layer.plans = plans;
    layer.data = Some(Arc::new(shape));
    Ok(layer)
}

fn empty_layer(func: u32) -> Layer {
    Layer { data: Some(Arc::new(Shape::Empty)), ..Layer::new(func, "") }
}

/// The creation stage (srvdofunc 22 over the same srvmissilea) already draws this ring.
fn creation_draws(skill: &Row, missile: &str) -> bool {
    int(skill, "srvdofunc") == Some(22) && text(skill, "srvmissilea").eq_ignore_ascii_case(missile)
}

/// 17: calc1 missiles; cltmissilea shoots from a bow, cltmissileb from any other weapon class.
fn fan_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 17 without cltmissilea", cx.name));
    }
    let count = count_of(cx)?;
    if count == 0 {
        return Ok(empty_layer(FAN));
    }
    let mut plans = vec![missile_plan(cx, a, 0)?];
    let b = Some(text(cx.skill, "cltmissileb")).filter(|b| !b.is_empty() && !b.eq_ignore_ascii_case(a));
    let other = match b {
        Some(b) => {
            plans.push(missile_plan(cx, b, 0)?);
            1
        }
        None => 0,
    };
    let c = text(cx.skill, "cltmissilec");
    let start = (int(cx.skill, "cltstfunc") == Some(19) && !c.is_empty()).then_some(plans.len());
    if start.is_some() {
        plans.push(missile_plan(cx, c, 0)?);
    }
    layer_of(cx, FAN, plans, Shape::Fan { count, other, start })
}

/// 20: calc1 missiles, cltmissilea from a bow and cltmissileb from any other weapon.
fn volley_plan(cx: &Ctx) -> Result<Layer, String> {
    let (a, b) = (text(cx.skill, "cltmissilea"), text(cx.skill, "cltmissileb"));
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 20 without cltmissilea", cx.name));
    }
    let mut plans = vec![missile_plan(cx, a, 0)?];
    if !b.is_empty() && !b.eq_ignore_ascii_case(a) {
        plans.push(missile_plan(cx, b, 0)?);
    }
    let (count, other) = (count_of(cx)?, plans.len() - 1);
    let (range, rollback) = (calc(cx, "aurarangecalc")?, int(cx.skill, "Param6").unwrap_or(0).max(0));
    layer_of(cx, VOLLEY, plans, Shape::Volley { count, other, range, rollback })
}

/// 22: cltmissilea at the struck target, for calc2 frames.
fn blade_plan(cx: &Ctx) -> Result<Layer, String> {
    let name = text(cx.skill, "cltmissilea");
    if name.is_empty() {
        return Ok(empty_layer(BLADE));
    }
    let frames = calc(cx, "calc2")?;
    let plan = MissilePlan { range_frames: frames.max(1) as f32, ..missile_plan(cx, name, 0)? };
    layer_of(cx, BLADE, vec![plan], Shape::Drop)
}

/// 35: cltmissilea from the caster out along the spiral of Blessed Hammer.
fn spiral_plan(cx: &Ctx) -> Result<Layer, String> {
    let name = text(cx.skill, "cltmissilea");
    if name.is_empty() {
        return Err(format!("{}: cltdofunc 35 without cltmissilea", cx.name));
    }
    layer_of(cx, SPIRAL, vec![missile_plan(cx, name, 0)?], Shape::Spiral)
}

/// 19: calc1 cltmissilea created at the target; moving rows follow the charged-bolt linear path.
fn spray_plan(cx: &Ctx) -> Result<Layer, String> {
    let name = text(cx.skill, "cltmissilea");
    if name.is_empty() {
        return Ok(empty_layer(SPRAY));
    }
    let count = count_of(cx)?;
    if count == 0 {
        return Ok(empty_layer(SPRAY));
    }
    let size = int(&missile_row(cx, name)?, "Size").unwrap_or(1).clamp(0, 255) as u8;
    layer_of(cx, SPRAY, vec![missile_plan(cx, name, 0)?], Shape::Spray { count, size })
}

/// 25: the 64-missile ring of cltmissilea; cltcalc1 adds to its velocity.
fn ring_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Err(format!("{}: cltdofunc 25 without cltmissilea", cx.name));
    }
    if creation_draws(cx.skill, a) {
        return Ok(empty_layer(RING));
    }
    let plan = missile_plan(cx, a, calc(cx, "cltcalc1")?)?;
    if plan.vel <= 0 {
        return Err(format!("{}: cltdofunc 25 ring missile {a} has no velocity", cx.name));
    }
    layer_of(cx, RING, vec![plan], Shape::Ring)
}

/// 28: cltmissilea created at the target cell; a row without one only keeps the caster overlay of the creation stage.
fn drop_plan(cx: &Ctx) -> Result<Layer, String> {
    let a = text(cx.skill, "cltmissilea");
    if a.is_empty() {
        return Ok(empty_layer(DROP));
    }
    layer_of(cx, DROP, vec![missile_plan(cx, a, 0)?], Shape::Drop)
}

/// 30: the start function 18 flies cltmissilec from the caster; cltmissilea names the drop that the cursecenter's client function scatters.
fn curse_plan(cx: &Ctx) -> Result<Layer, String> {
    let c = if int(cx.skill, "cltstfunc") == Some(18) { text(cx.skill, "cltmissilec") } else { "" };
    let a = text(cx.skill, "cltmissilea");
    let plans = if c.is_empty() { Vec::new() } else { vec![missile_plan(cx, c, 0)?] };
    let mut layer = layer_of(cx, CURSE, plans, Shape::Curse { cast: !c.is_empty(), area: !a.is_empty() })?;
    if !a.is_empty() {
        let centre = missile_layers(cx, CURSE_CENTRE)?;
        if !centre.iter().any(|b| matches!(b, Bound::MissDo(..))) {
            return Err(format!("{}: missile {CURSE_CENTRE} has no pCltDoFunc, nothing scatters {a}", cx.name));
        }
        layer.children.extend(centre);
    }
    Ok(layer)
}

fn plan_at(layer: &Layer, index: usize) -> Result<&MissilePlan, String> {
    layer.plans.get(index).ok_or(format!("cltdofunc {}: no planned missile {index}", layer.func))
}

fn launch(index: usize, anchor: [f32; 3], dir: [f32; 3]) -> Launch {
    Launch { index, anchor, dir, delay_s: 0.0, spiral: false }
}

/// The missile a start function creates when the cast begins, `out` subtiles from the caster toward the target.
fn at_start(cast: &CastInput, index: usize, out: f32) -> Launch {
    let dir = heading(cast.origin, cast.target).unwrap_or(cast.facing);
    let anchor = [0, 1, 2].map(|i| cast.origin[i] + dir[i] * out * 2.0);
    Launch { delay_s: -cast.release.time.max(0.0), ..launch(index, anchor, dir) }
}

fn target_cell(cast: &CastInput) -> [f32; 3] {
    cell_centre_world(world_cell(cast.target), cast.target[1])
}

fn heading(from: [f32; 3], to: [f32; 3]) -> Option<[f32; 3]> {
    let (dx, dz) = (to[0] - from[0], to[2] - from[2]);
    let n = (dx * dx + dz * dz).sqrt();
    (n > 1e-4).then(|| [dx / n, 0.0, dz / n])
}

/// The units of one launch of `mp`: its registered pCltDoFunc layer, else the plain flight (`table` keeps an Accel ring step).
fn fly(layer: &Layer, gp: &GenericPlan, mp: &MissilePlan, cast: &CastInput, launch: &Launch, table: bool) -> Result<Vec<EffectUnit>, String> {
    let child = layer.children.iter().find_map(|b| match b {
        Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(&mp.missile) => Some((*h, l)),
        _ => None,
    });
    if let Some((h, l)) = child {
        return h.spawn(l, gp, cast, launch);
    }
    if launch.spiral && mp.vel > 0 {
        return Ok(super::missdo::spiral_units(mp, cast, launch));
    }
    if table && mp.accel != 0 {
        return Ok(mp.table_units(launch.anchor, launch.dir, Vec::new(), cast.release.time.max(0.0) + launch.delay_s, mp.range_s(), None));
    }
    Ok(straight_units(mp, cast, launch))
}

fn fan_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, count: usize, other: usize) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, if cast.clip.starts_with(CROSSBOW_CLIP) { other } else { 0 })?;
    let mut out = Vec::new();
    for (i, aim) in fan(world_cell(cast.origin), world_cell(cast.target), count as i32).into_iter().enumerate() {
        let dir = heading(cast.origin, cell_centre_world(aim, cast.origin[1])).unwrap_or(cast.facing);
        out.extend(fly(layer, gp, mp, cast, &launch(i, cast.origin, dir), false)?);
    }
    Ok(out)
}

/// The living monsters a volley can shoot at, with their server numbers.
pub(crate) fn volley_monsters() -> Vec<(u32, [f32; 3])> {
    crate::map_external_units::with_external_units(|store| {
        store.iter()
            .filter(|(_, unit)| unit.mode.live() && unit.life > 0.0 && !crate::classfx::amazon::is_friendly_or_trap(&unit.monstats))
            .map(|(key, unit)| (key as u32, unit.pos))
            .collect()
    })
}

/// The aim of every missile of a volley. The game shoots at the target and then takes, `radius` world units around the
/// caster, the unit with the next higher number each time; after the highest it begins again at the lowest. A volley
/// at the ground begins at the lowest, or goes to the point when nobody is near.
pub(crate) fn volley_aims(origin: [f32; 3], target: [f32; 3], radius: f32, monsters: &[(u32, [f32; 3])], count: usize) -> Vec<[f32; 3]> {
    let apart = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
    let aimed = monsters.iter().filter(|m| apart(m.1, target) <= 2.0).min_by(|a, b| apart(a.1, target).total_cmp(&apart(b.1, target)));
    let mut near: Vec<_> = monsters.iter().filter(|m| apart(m.1, origin) <= radius).copied().collect();
    near.sort_by_key(|m| m.0);
    let Some(&(first, _)) = aimed else {
        return if near.is_empty() { vec![target; count] } else { near.iter().cycle().take(count).map(|m| m.1).collect() };
    };
    let next = near.partition_point(|m| m.0 <= first);
    std::iter::once(target).chain(near.iter().cycle().skip(next).map(|m| m.1)).take(count).collect()
}

fn volley_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, (count, other): (usize, usize), range: i32, rollback: i32) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, if cast.clip.starts_with(CROSSBOW_CLIP) { other } else { 0 })?;
    // A monster's cast comes without a clip, and the monsters around it are no targets.
    let monsters = if cast.clip.is_empty() { Vec::new() } else { volley_monsters() };
    let step_s = cast.release.time.max(0.0) * rollback as f32 / 100.0;
    let mut out = Vec::new();
    for (i, aim) in volley_aims(cast.origin, cast.target, range as f32 * 2.0, &monsters, count).into_iter().enumerate() {
        let dir = heading(cast.origin, aim).unwrap_or(cast.facing);
        out.extend(fly(layer, gp, mp, cast, &Launch { delay_s: i as f32 * step_s, ..launch(i, cast.origin, dir) }, false)?);
    }
    Ok(out)
}

fn ring_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, 0)?;
    let mut out = Vec::new();
    for i in 0..RING_X.len() {
        out.extend(fly(layer, gp, mp, cast, &launch(i, cast.origin, ring_dir(i)), true)?);
    }
    Ok(out)
}

fn spray_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, count: usize, size: u8) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, 0)?;
    let (origin, target) = (world_cell(cast.origin), world_cell(cast.target));
    let anchor = target_cell(cast);
    let has_motion = layer.children.iter().any(|b| matches!(b, Bound::MissDo(_, l) if l.missile.eq_ignore_ascii_case(&mp.missile)));
    let cp = ChargedPlan {
        skill_name: mp.skill_name.clone(),
        level: gp.lvl as i32,
        count,
        missile: mp.missile.clone(),
        vel: mp.vel,
        stored_vel: charged_bolt_velocity(mp.vel),
        range_frames: mp.range_frames as i32,
        lifetime_ticks: (mp.range_frames.max(0.0) as u32).min(LIFETIME_CAP),
        light: mp.light,
        entity: mp.entity.clone(),
        program: mp.program.clone(),
        offset: mp.offset,
    };
    let mut lanes = strike_lanes_with_facing(&cp, origin, target, cast.facing);
    let Some(aim_cell) = lanes.first().map(|l| l.target_cell) else { return Ok(Vec::new()) };
    let aim = cell_centre_world(aim_cell, cast.target[1]);
    let dir = heading(anchor, aim).unwrap_or(cast.facing);
    if mp.vel <= 0 || has_motion {
        let mut out = Vec::new();
        for i in 0..count {
            out.extend(fly(layer, gp, mp, cast, &launch(i, anchor, dir), false)?);
        }
        return Ok(out);
    }
    charged_bolt_path::wall_stops(&mut lanes, size);
    let mut out = Vec::new();
    for lane in lanes {
        let n = lane.lane;
        let unit = EffectUnit {
            missile: Some(mp.missile.clone()),
            program: mp.program.clone(),
            anchor,
            delay_s: cast.release.time.max(0.0),
            life_s: lane.life_s(),
            offset: mp.offset,
            track: None,
            missile_frames: Some(cp.missile_frames()),
            motion: charged_bolt_path::motion(lane, anchor, aim, cp.stored_vel),
            running_for_life: false,
            hide_at_end: false,
            light: true,
            label: format!("{} {n}", mp.skill_name),
            host_ints: Vec::new(),
            seed: Some(n as u32 + 1),
            policies: Vec::new(),
            model_missile: mp.model_missile,
        };
        out.extend(mp.effect_units(unit, cast.release_rel));
    }
    Ok(out)
}

/// The missile falls for its whole Range and lands on the target; `facing` is the side of the catapult.
fn falling_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, rate: i32) -> Result<Vec<EffectUnit>, String> {
    let mp = plan_at(layer, 0)?;
    let (frames, rate) = ((mp.range_frames as i64).max(1), i64::from(rate));
    let [x, y] = [cast.facing[0], cast.facing[2]].map(|v| v.round() as i64);
    let moved = |frames: i64| [(x - y) * 16 * frames * 2048, (x + y) * 8 * frames * 2048, -rate * frames * 2048];
    let fall = MeteorFall::from_payload(moved(-frames), moved(1), frames as u32);
    let target = target_cell(cast);
    let anchor = [0, 1, 2].map(|i| target[i] + fall.start[i]);
    let mut units = fly(layer, gp, mp, cast, &Launch { anchor, ..at_start(cast, 0, 0.0) }, false)?;
    for unit in &mut units {
        unit.motion = Arc::new(fall);
    }
    Ok(units)
}

fn curse_units(layer: &Layer, gp: &GenericPlan, cast: &CastInput, flies: bool, area: bool) -> Result<Vec<EffectUnit>, String> {
    let mut out = Vec::new();
    if flies {
        out.extend(fly(layer, gp, plan_at(layer, 0)?, cast, &at_start(cast, 0, 0.0), false)?);
    }
    if area {
        let centre = layer.children.iter().find_map(|b| match b {
            Bound::MissDo(h, l) if l.missile.eq_ignore_ascii_case(CURSE_CENTRE) => Some((*h, l)),
            _ => None,
        });
        let (h, l) = centre.ok_or(format!("cltdofunc 30: {CURSE_CENTRE} layer missing"))?;
        out.extend(h.spawn(l, gp, cast, &launch(0, target_cell(cast), cast.facing))?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::{audit, coverage, plan, FuncKind};
    use super::*;
    use crate::map_particles::cast::{Release, MISSILES_JSON, MISSILES_TXT, SKILLS_TXT};
    use crate::map_particles::diablo::CLASSIC_HZ;
    use serde_json::json;
    use std::collections::BTreeMap;

    const SKILL_HEAD: &str = "skill\t*Id\tsrvdofunc\tsrvmissile\tsrvmissilea\tcltdofunc\tcltmissilea\tcltmissileb\tcltmissilec\tcltcalc1\tcalc1\tParam1\tParam2\tcltstfunc\tcltmissile\tcalc2\taurarangecalc\tParam6";
    const MISSILE_HEAD: &str = "Missile\t*ID\tpSrvDoFunc\tpCltDoFunc\tVel\tVelLev\tRange\tAccel\tSize\tLight\tCelFile\tCltSubMissile1\tCltParam1\tCltParam2";
    const MISSILE_ROWS: [&str; 12] = [
        "basebolt\t1\t1\t\t10\t\t30\t\t1\t",
        "fanarrow\t2\t\t\t24\t\t50\t\t1\t",
        "fanbolt\t3\t\t\t20\t\t40\t\t1\t",
        "spraybolt\t4\t\t\t8\t\t50\t\t1\t",
        "spraymark\t5\t\t\t\t\t6\t\t1\t",
        "novaring\t6\t1\t\t24\t\t14\t-1000\t1\t",
        "centrerock\t7\t\t\t\t\tpar2\t\t3\t",
        "cursecast\t8\t\t\t3\t\t20\t\t1\t",
        "cursemark\t9\t\t\t\t\t20\t\t1\t",
        "burst\t10\t\t\t\t\t11\t\t\t",
        "stampbolt\t11\t\t\t24\t\t5+2*lvl\t\t1\t",
        "unseen\t12\t\t19\t60\t\t30\t\t1\t\tblessedhammer\tburst\t3\t1",
    ];

    /// One skills.txt row over `SKILL_HEAD`; srvdofunc 0 creates `basebolt`.
    #[derive(Default)]
    struct S {
        id: u32,
        srvdo: &'static str,
        srva: &'static str,
        func: u32,
        a: &'static str,
        b: &'static str,
        c: &'static str,
        cltcalc: &'static str,
        calc: &'static str,
        p1: &'static str,
        p2: &'static str,
        start: u32,
        clt: &'static str,
        calc2: &'static str,
        range: &'static str,
        p6: &'static str,
    }

    impl S {
        fn row(&self) -> String {
            let base = if self.srvdo.is_empty() || self.srvdo == "0" { "basebolt" } else { "" };
            format!(
                "t{id}\t{id}\t{srvdo}\t{base}\t{srva}\t{func}\t{a}\t{b}\t{c}\t{cc}\t{calc}\t{p1}\t{p2}\t{start}\t{clt}\t{calc2}\t{range}\t{p6}",
                id = self.id, srvdo = self.srvdo, srva = self.srva, func = self.func, a = self.a, b = self.b, c = self.c, cc = self.cltcalc, calc = self.calc, p1 = self.p1, p2 = self.p2, start = self.start, clt = self.clt, calc2 = self.calc2, range = self.range, p6 = self.p6
            )
        }
    }

    fn entity(programs: &[(&str, Option<f64>)]) -> String {
        let entities: Vec<_> = programs
            .iter()
            .enumerate()
            .map(|(i, (name, scale))| {
                let mut components = vec![json!({"type": "VfxDefinitionComponent", "filename": format!("data/hd/vfx/particles/test/{name}_{i}.particles")})];
                if let Some(s) = scale {
                    components.push(json!({"type": "TransformDefinitionComponent", "scale": {"x": s, "y": s, "z": s}}));
                }
                json!({"name": format!("{name}{i}"), "components": components})
            })
            .collect();
        json!({"entities": entities}).to_string()
    }

    /// The tables of `skills` and the centre row (`None` = no cursecenter row, `Some(f)` = its pCltDoFunc).
    fn files(skills: &[S], centre: Option<&str>, two_programs: bool) -> BTreeMap<String, Vec<u8>> {
        let mut missiles: Vec<String> = MISSILE_ROWS.iter().map(|r| r.to_string()).collect();
        if let Some(f) = centre {
            missiles.push(format!("cursecenter\t191\t\t{f}\t\t\t20\t\t\t"));
        }
        let skills: Vec<String> = skills.iter().map(S::row).collect();
        let names = ["basebolt", "fanarrow", "fanbolt", "spraybolt", "spraymark", "novaring", "centrerock", "cursecast", "cursemark", "burst", "stampbolt"];
        let mut map = serde_json::Map::new();
        let mut out = BTreeMap::new();
        for name in names {
            map.insert(name.to_string(), json!(name));
            let doubled = two_programs && name == "fanarrow";
            let def = if doubled { entity(&[(name, None), (name, Some(2.0))]) } else { entity(&[(name, None)]) };
            out.insert(format!("data/hd/missiles/{name}.json"), def.into_bytes());
        }
        out.insert(SKILLS_TXT.to_string(), format!("{SKILL_HEAD}\n{}\n", skills.join("\n")).into_bytes());
        out.insert(MISSILES_TXT.to_string(), format!("{MISSILE_HEAD}\n{}\n", missiles.join("\n")).into_bytes());
        out.insert(MISSILES_JSON.to_string(), serde_json::Value::Object(map).to_string().into_bytes());
        out
    }

    fn resolve(files: &BTreeMap<String, Vec<u8>>, id: u32, lvl: u32) -> Result<GenericPlan, String> {
        plan(&|rel| files.get(rel).cloned().ok_or(format!("{rel}: missing")), id, lvl)
    }

    fn cast(clip: &str) -> CastInput {
        CastInput {
            origin: [0.0; 3],
            target: [20.0, 0.0, 0.0],
            facing: [1.0, 0.0, 0.0],
            release: Release { time: 0.5, bone: String::new(), offset: [0.0; 3] },
            release_rel: None,
            clip: clip.into(),
            clip_s: 1.0,
            caster: None,
            grid: None,
        }
    }

    fn of_program<'a>(units: &'a [EffectUnit], name: &str) -> Vec<&'a EffectUnit> {
        units.iter().filter(|u| u.program.contains(&format!("/{name}_"))).collect()
    }

    fn layer_of_plan(gp: &GenericPlan) -> &Layer {
        gp.layers.iter().find_map(|b| match b {
            Bound::CltDo(_, l) => Some(l),
            _ => None,
        }).expect("a cltdofunc layer")
    }

    #[test]
    fn a_volley_shoots_one_missile_after_another() {
        let s = S { id: 9001, func: 20, a: "fanarrow", b: "fanbolt", calc: "3", range: "35", p6: "25", ..S::default() };
        let gp = resolve(&files(&[s], None, false), 9001, 1).unwrap();
        // Without a clip it is a monster's: every missile goes at its target.
        let units = gp.spawn(&cast("")).unwrap();
        let arrows = of_program(&units, "fanarrow");
        // A quarter of the half second to the action between two.
        assert_eq!(arrows.iter().map(|u| u.delay_s).collect::<Vec<_>>(), [0.5, 0.625, 0.75]);
        assert_eq!(of_program(&gp.spawn(&cast("xbw_a1")).unwrap(), "fanbolt").len(), 3);
    }

    #[test]
    fn a_volley_takes_the_target_first_and_then_the_others_by_their_number() {
        let [target, low, high, away] = [[20.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 30.0], [0.0, 0.0, 80.0]];
        let monsters = [(7, [20.5, 0.0, 0.0]), (9, high), (3, low), (8, away)];
        let aims = |target, monsters: &[_], count| volley_aims([0.0; 3], target, 70.0, monsters, count);
        assert_eq!(aims(target, &monsters, 5), [target, high, low, monsters[0].1, high]);
        // At the ground: from the lowest number on.
        assert_eq!(aims([10.0, 0.0, 10.0], &monsters, 2), [low, monsters[0].1]);
        assert_eq!(aims(target, &[], 2), [target, target]);
    }

    #[test]
    fn the_missile_of_a_skill_flies_beside_those_of_its_client_function() {
        let shot = |calc| {
            let s = S { id: 9001, srvdo: "8", func: 17, clt: "stampbolt", a: "fanarrow", calc, ..S::default() };
            let units = resolve(&files(&[s], None, false), 9001, 1).unwrap().spawn(&cast("bow_a1")).unwrap();
            (of_program(&units, "stampbolt").len(), of_program(&units, "fanarrow").len())
        };
        assert_eq!((shot("0"), shot("3")), ((1, 0), (1, 3)));
        // 19 and 22 read cltmissilea only.
        for func in [19, 22] {
            let s = S { id: 9001, srvdo: "14", func, clt: "stampbolt", calc: "2", calc2: "5", ..S::default() };
            let units = resolve(&files(&[s], None, false), 9001, 1).unwrap().spawn(&cast("a1")).unwrap();
            assert_eq!(units.len(), 1, "cltdofunc {func}");
        }
    }

    #[test]
    fn the_blade_stands_at_the_target_for_calc2_frames() {
        let s = S { id: 9001, func: 22, a: "burst", calc2: "4+lvl", ..S::default() };
        let units = resolve(&files(&[s], None, false), 9001, 6).unwrap().spawn(&cast("a1")).unwrap();
        let blade = of_program(&units, "burst");
        assert_eq!((blade.len(), blade[0].life_s, blade[0].delay_s), (1, 10.0 / CLASSIC_HZ, 0.5));
        assert!((blade[0].anchor[0] - 20.0).abs() <= 1.0, "{:?}", blade[0].anchor);
    }

    #[test]
    fn a_catapult_ball_falls_onto_the_target_from_its_side() {
        let s = S { id: 9001, srvdo: "28", start: 47, a: "burst", cltcalc: "16", ..S::default() };
        let units = resolve(&files(&[s], None, false), 9001, 1).unwrap().spawn(&CastInput { facing: [0.0, 0.0, 1.0], ..cast("a1") }).unwrap();
        let ball = of_program(&units, "burst")[0];
        assert_eq!((units.len(), ball.delay_s), (1, 0.0), "it starts with the cast");
        let at = |t: f32| { let moved = ball.motion.path(t).0; [0, 1, 2].map(|i| ball.anchor[i] + moved[i]) };
        let target = target_cell(&cast("a1"));
        assert!(at(0.0)[1] > 10.0 && at(0.0)[0] > target[0] && at(0.0)[2] < target[2], "{:?}", at(0.0));
        assert!((0..3).all(|i| (at(ball.life_s)[i] - target[i]).abs() < 1e-3), "{:?}", at(ball.life_s));
    }

    #[test]
    fn a_spiral_winds_out_from_the_caster() {
        let s = S { id: 9001, func: 35, a: "fanarrow", ..S::default() };
        let units = resolve(&files(&[s], None, false), 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let hammer = of_program(&units, "fanarrow")[0];
        let at = |frame: f32| hammer.motion.path(frame / CLASSIC_HZ).0;
        let radius = |frame| at(frame)[0].hypot(at(frame)[2]);
        assert!(radius(10.0) > 0.0 && radius(10.0) < radius(45.0));
        let headings: Vec<_> = [2.0, 12.0, 24.0, 40.0].map(|frame| hammer.motion.path(frame / CLASSIC_HZ).1).into();
        assert!(headings.windows(2).all(|w| w[0][0] * w[1][0] + w[0][2] * w[1][2] < 0.99), "{headings:?}");
    }

    #[test]
    fn a_spiral_that_is_not_seen_leaves_its_missiles_along_the_way() {
        let s = S { id: 9001, func: 35, a: "unseen", ..S::default() };
        let units = resolve(&files(&[s], None, false), 9001, 1).unwrap().spawn(&cast("")).unwrap();
        let left = of_program(&units, "burst");
        // Every third of its thirty frames.
        assert_eq!(left.len(), 10);
        let far = |unit: &EffectUnit| unit.anchor[0].hypot(unit.anchor[2]);
        assert!(far(left[1]) > 0.0 && far(left[1]) < far(left[9]), "{:?}", left.iter().map(|u| u.anchor).collect::<Vec<_>>());
    }

    #[test]
    fn registers_exactly_its_ids_without_audit_findings() {
        let (ids, refused) = coverage(FuncKind::CltDo);
        for id in [17, 19, 20, 22, 25, 28, 30, 35] {
            assert!(ids.contains(&id), "{id}");
            assert!(refused.iter().all(|(r, _)| *r != id), "{id}");
        }
        assert_eq!(audit(), Vec::<String>::new());
        assert_eq!(register().len(), 1);
    }

    #[test]
    fn fan_17_counts_by_calc1_and_spreads_across_the_target() {
        let s = S { id: 9001, func: 17, a: "fanarrow", b: "fanbolt", calc: "min(ln12,24)", p1: "3", p2: "1", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 2).unwrap();
        let units = gp.spawn(&cast("bow_sc")).unwrap();
        let arrows = of_program(&units, "fanarrow");
        assert_eq!(arrows.len(), 4);
        assert!(of_program(&units, "fanbolt").is_empty());
        let dirs: Vec<[f32; 3]> = arrows.iter().map(|u| u.motion.path(1.0).1).collect();
        assert!(dirs.iter().all(|d| d[0] > 0.9 && d[1] == 0.0));
        assert!(dirs.windows(2).all(|w| w[0][2] > w[1][2]), "{dirs:?}");
        assert!(arrows.iter().all(|u| u.anchor == [0.0; 3] && u.delay_s == 0.5));
        assert_eq!(arrows[0].policies.len(), 1);
        assert!(arrows[0].policies[0].contains("cltdofunc 17"));
    }

    #[test]
    fn fan_17_crossbow_clip_shoots_cltmissileb_and_a_level_raises_the_count() {
        let s = S { id: 9001, func: 17, a: "fanarrow", b: "fanbolt", calc: "min(ln12,24)", p1: "3", p2: "1", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 4).unwrap().spawn(&cast("xbw_sc")).unwrap();
        assert!(of_program(&units, "fanarrow").is_empty());
        assert_eq!(of_program(&units, "fanbolt").len(), 6);
    }

    #[test]
    fn a_fan_of_start_function_19_opens_with_cltmissilec() {
        let row = |start| S { id: 9001, func: 17, start, a: "fanarrow", c: "burst", calc: "3", ..S::default() };
        let units = |start| resolve(&files(&[row(start)], None, false), 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let opened = units(19);
        let burst = of_program(&opened, "burst");
        assert_eq!((burst.len(), burst[0].anchor, burst[0].delay_s), (1, [4.0, 0.0, 0.0], 0.0));
        assert_eq!(of_program(&opened, "fanarrow").len(), 3);
        assert!(of_program(&units(11), "burst").is_empty());
    }

    #[test]
    fn fan_17_refuses_a_count_out_of_range_or_an_unported_formula_and_skips_zero() {
        let big = S { id: 9001, func: 17, a: "fanarrow", calc: "100", ..S::default() };
        let stat = S { id: 9002, func: 17, a: "fanarrow", calc: "unported('x'.accr)", ..S::default() };
        let zero = S { id: 9003, func: 17, a: "fanarrow", calc: "0", ..S::default() };
        let none = S { id: 9004, func: 17, calc: "1", ..S::default() };
        let files = files(&[big, stat, zero, none], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("calc1 100"));
        assert!(resolve(&files, 9002, 1).unwrap_err().contains("calc1"));
        assert!(resolve(&files, 9004, 1).unwrap_err().contains("cltmissilea"));
        let units = resolve(&files, 9003, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        assert!(of_program(&units, "fanarrow").is_empty());
    }

    #[test]
    fn fan_17_resolves_a_formula_range_and_scales_every_program_of_a_multi_program_entity() {
        let s = S { id: 9001, func: 17, a: "stampbolt", calc: "2", ..S::default() };
        let twin = S { id: 9002, func: 17, a: "fanarrow", calc: "1", ..S::default() };
        let files = files(&[s, twin], None, true);
        let gp = resolve(&files, 9001, 3).unwrap();
        assert_eq!(layer_of_plan(&gp).plans[0].range_frames, 11.0);
        let units = resolve(&files, 9002, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        let plain = of_program(&units, "fanarrow");
        assert_eq!(plain.len(), 2);
        let scales: Vec<f32> = plain.iter().map(|u| u.motion.scale_at(0.0)).collect();
        assert!(scales.contains(&1.0) && scales.contains(&2.0), "{scales:?}");
    }

    #[test]
    fn spray_19_creates_calc1_bolts_at_the_target_on_the_linear_path() {
        let s = S { id: 9001, func: 19, a: "spraybolt", b: "spraybolt", c: "spraybolt", calc: "par1+lvl/par2", p1: "3", p2: "2", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 2).unwrap().spawn(&cast("bow_sc")).unwrap();
        let bolts = of_program(&units, "spraybolt");
        assert_eq!(bolts.len(), 4);
        for (n, u) in bolts.iter().enumerate() {
            assert_eq!(u.anchor, [21.0, 0.0, 1.0]);
            assert_eq!(u.delay_s, 0.5);
            assert_eq!(u.seed, Some(n as u32 + 1));
            assert_eq!(u.missile_frames, Some((50.0, 25.0)));
        }
        assert!(bolts[0].policies[0].contains("cltdofunc 19"));
        assert!(bolts.iter().any(|u| u.motion.path(0.4).0 != [0.0; 3]), "the bolts leave the target");
    }

    #[test]
    fn spray_19_stands_a_velocity_less_missile_at_the_target_for_its_range() {
        let s = S { id: 9001, func: 19, a: "spraymark", calc: "2", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("bow_sc")).unwrap();
        let marks = of_program(&units, "spraymark");
        assert_eq!(marks.len(), 2);
        assert!(marks.iter().all(|u| u.anchor == [21.0, 0.0, 1.0] && u.motion.speed_at(0.1) == 0.0));
        assert!(marks.iter().all(|u| (u.life_s - 6.0 / 25.0).abs() < 1e-6));
    }

    #[test]
    fn ring_25_launches_the_64_entry_ring_with_the_cltcalc1_velocity() {
        let s = S { id: 9001, func: 25, a: "novaring", cltcalc: "2*par1", p1: "3", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        assert_eq!(layer_of_plan(&gp).plans[0].vel, 30);
        let units = gp.spawn(&cast("sc")).unwrap();
        let ring = of_program(&units, "novaring");
        assert_eq!(ring.len(), 64);
        for (i, u) in ring.iter().enumerate() {
            let d = ring_dir(i);
            let h = u.motion.path(0.2).1;
            assert!((0..3).all(|k| (h[k] - d[k]).abs() < 1e-5), "{i}");
        }
        assert!(ring[0].motion.speed_at(0.0) > 0.0);
        assert!(ring.iter().all(|u| u.delay_s == 0.5));
    }

    #[test]
    fn ring_25_leaves_the_ring_to_the_creation_stage_when_it_draws_the_same_missile() {
        let s = S { id: 9001, srvdo: "22", srva: "novaring", func: 25, a: "novaring", calc: "0", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        let units = gp.spawn(&cast("sc")).unwrap();
        assert_eq!(of_program(&units, "novaring").len(), 64, "one ring, not two");
    }

    #[test]
    fn ring_25_refuses_a_missile_without_velocity() {
        let s = S { id: 9001, func: 25, a: "spraymark", ..S::default() };
        let files = files(&[s], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("no velocity"));
    }

    #[test]
    fn drop_28_places_cltmissilea_at_the_target_cell_for_its_formula_range() {
        let s = S { id: 9001, func: 28, a: "centrerock", p2: "7", ..S::default() };
        let files = files(&[s], None, false);
        let gp = resolve(&files, 9001, 1).unwrap();
        let units = gp.spawn(&cast("sc")).unwrap();
        let rock = of_program(&units, "centrerock");
        assert_eq!(rock.len(), 1);
        assert_eq!(rock[0].anchor, [21.0, 0.0, 1.0]);
        assert_eq!(rock[0].delay_s, 0.5);
        assert_eq!(rock[0].missile_frames, Some((7.0, 25.0)));
        assert_eq!(rock[0].motion.speed_at(0.0), 0.0);
        assert!(rock[0].policies[0].contains("cltdofunc 28"));
    }

    #[test]
    fn drop_28_without_a_client_missile_draws_nothing() {
        let s = S { id: 9001, func: 28, ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        assert!(of_program(&units, "centrerock").is_empty());
        assert!(units.iter().all(|u| u.program.contains("/basebolt_")));
    }

    #[test]
    fn drop_28_refuses_a_range_formula_that_is_empty_or_unported() {
        let s = S { id: 9001, func: 28, a: "centrerock", p2: "", ..S::default() };
        let files = files(&[s], None, false);
        assert!(resolve(&files, 9001, 1).unwrap_err().contains("evaluates to 0"));
        let mut bad = files.clone();
        let rows = String::from_utf8(bad[MISSILES_TXT].clone()).unwrap().replace("\tpar2\t", "\tstat('x'.accr)\t");
        bad.insert(MISSILES_TXT.to_string(), rows.into_bytes());
        assert!(resolve(&bad, 9001, 1).unwrap_err().contains("Range"));
    }

    #[test]
    fn curse_30_flies_cltmissilec_from_the_caster_toward_the_target() {
        let s = S { id: 9001, func: 30, start: 18, c: "cursecast", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let cast_units = of_program(&units, "cursecast");
        assert_eq!(cast_units.len(), 1);
        assert_eq!(cast_units[0].anchor, [0.0; 3]);
        assert_eq!(cast_units[0].delay_s, 0.0, "as the cast starts, not at its release");
        assert!(cast_units[0].motion.speed_at(0.0) > 0.0);
        assert!(cast_units[0].policies[0].contains("cltdofunc 30"));
    }

    #[test]
    fn curse_30_stands_a_velocity_less_cltmissilec_at_the_caster() {
        let s = S { id: 9001, func: 30, start: 18, c: "burst", ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        let burst = of_program(&units, "burst");
        assert_eq!(burst.len(), 1);
        assert_eq!(burst[0].motion.speed_at(0.0), 0.0);
        assert_eq!(burst[0].missile_frames, Some((11.0, 25.0)));
    }

    #[test]
    fn curse_30_without_missiles_is_the_overlay_only_row() {
        let s = S { id: 9001, func: 30, ..S::default() };
        let files = files(&[s], None, false);
        let units = resolve(&files, 9001, 1).unwrap().spawn(&cast("sc")).unwrap();
        assert!(units.iter().all(|u| u.program.contains("/basebolt_")));
    }

    #[test]
    fn curse_30_area_needs_the_cursecenter_row_and_its_client_function() {
        let s = S { id: 9001, func: 30, start: 18, a: "cursemark", c: "cursecast", ..S::default() };
        let absent = files(std::slice::from_ref(&s), None, false);
        assert!(resolve(&absent, 9001, 1).unwrap_err().contains("cursecenter"));
        let inert = files(&[s], Some(""), false);
        assert!(resolve(&inert, 9001, 1).unwrap_err().contains("no pCltDoFunc"));
    }
}

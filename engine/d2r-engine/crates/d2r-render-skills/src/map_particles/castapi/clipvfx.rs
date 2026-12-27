//! The effects a hero's own cast clip spawns (`SpawnVFX` of its timeline) for the skills the class state machines name.

use super::super::cast::{int, json_of, MissilePlan, Read};
use super::super::generic::{row_formula, Caster, Kit, Row};
use super::diabclip::{clip_fx, clip_plan, ClipFx};
use super::{CastInput, EffectUnit, Fixed};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

const CLASSES: [&str; 8] = ["amazon", "sorceress", "necromancer", "paladin", "barbarian", "druid", "assassin", "warlock"];
/// cltstfunc 59: the clip's sweep shows the arc the skill strikes.
const START_CLEAVE: i32 = 59;

/// Clip name -> its spawn events and its length (s).
pub(crate) type Clips = BTreeMap<String, (Vec<ClipFx>, f32)>;

/// Skill id -> the clips its class state machine plays.
fn book(read: Read) -> Arc<BTreeMap<u32, Arc<Clips>>> {
    static BOOK: Mutex<Option<(Vec<u8>, Arc<BTreeMap<u32, Arc<Clips>>>)>> = Mutex::new(None);
    let graph = |class: &str| format!("data/hd/character/player/{class}/{class}_state_machine.json");
    // The Warlock graph tells one set of game files from another.
    let Ok(id) = read(&graph("warlock")) else { return Arc::default() };
    let mut known = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, book)) = known.as_ref().filter(|(of, _)| *of == id) {
        return book.clone();
    }
    let mut all: BTreeMap<u32, Clips> = BTreeMap::new();
    for class in CLASSES {
        let Ok(graph) = json_of(read, &graph(class)).map(crate::skill_identity::drawn_states) else { continue };
        let Ok(timelines) = json_of(read, &format!("data/hd/character/player/{class}/animation/combined.timelines")) else { continue };
        for state in graph["states"].as_array().into_iter().flatten() {
            let Some(skill) = state["skillIndex"].as_u64().filter(|id| *id > 0) else { continue };
            let bound = state["animationBindings"].as_object().into_iter().flat_map(|b| b.values());
            for clip in bound.filter_map(Value::as_array).flatten().filter_map(Value::as_str) {
                let Ok((mut effects, length)) = clip_fx(&timelines, clip) else { continue };
                effects.retain(|fx| fx.played() && fx.kind == "SpawnVFX" && !fx.program.is_empty());
                if !effects.is_empty() {
                    all.entry(skill as u32).or_default().entry(clip.to_owned()).or_insert((effects, length));
                }
            }
        }
    }
    let book = Arc::new(all.into_iter().map(|(skill, clips)| (skill, Arc::new(clips))).collect());
    *known = Some((id, Arc::clone(&book)));
    book
}

pub(crate) fn clips_of(read: Read, skill: u32) -> Arc<Clips> {
    book(read).get(&skill).cloned().unwrap_or_default()
}

/// One program plan per effect of the clips, to pack and bind at start.
pub(crate) fn plans(clips: &Clips, skill: u32, name: &str) -> Vec<MissilePlan> {
    let mut out: Vec<MissilePlan> = Vec::new();
    for (fx, length) in clips.values().flat_map(|(fx, length)| fx.iter().map(move |fx| (fx, length))) {
        if !out.iter().any(|p| p.program.eq_ignore_ascii_case(&fx.program)) {
            out.push(clip_plan(skill, name, &fx.program, *length));
        }
    }
    out
}

/// The arc (degrees) a cltstfunc 59 skill strikes: calc5 of calc6 parts of the circle.
pub(crate) fn arc(skill: &Row, formula: impl Fn(&str) -> Option<i32>) -> Option<i32> {
    if int(skill, "cltstfunc") != Some(START_CLEAVE) {
        return None;
    }
    let cell = |column: &str| formula(skill.get(column)?);
    let (part, whole) = (cell("calc5")?, cell("calc6").filter(|w| *w != 0)?);
    Some((part as f32 / whole as f32 * 360.0) as i32).map(|degrees| degrees.clamp(0, 360))
}

pub(crate) fn arc_at(kit: &Kit, skill: u32, lvl: u32, caster: Option<Arc<Caster>>) -> Option<i32> {
    let row = kit.skill(skill)?;
    arc(row, |text| row_formula(row, lvl, caster.clone(), text).ok())
}

/// The drawn clip of a cast: its name, its playing rate, and where a bone of the caster is at a clip time.
pub struct Drawn<'a> {
    pub clip: &'a str,
    pub rate: f32,
    pub bone: &'a dyn Fn(f32, &str) -> Option<[f32; 16]>,
}

/// The effects of the drawn clip, each placed where its bone is when the clip reaches it.
pub(crate) fn units(clips: &Clips, arc: Option<i32>, cast: &CastInput, drawn: &Drawn) -> Vec<EffectUnit> {
    let Some((effects, length)) = clips.get(drawn.clip) else { return Vec::new() };
    let rate = if drawn.rate > 0.0 { drawn.rate } else { 1.0 };
    let [x, _, z] = cast.facing;
    effects.iter().map(|fx| {
        let at = (drawn.bone)(fx.time, &fx.bone).map_or(cast.origin, |m| [m[12], m[13], m[14]]);
        let [right, up, ahead] = fx.translation_offset;
        EffectUnit {
            program: fx.program.clone(),
            anchor: [at[0] + right * z + ahead * x, at[1] + up, at[2] - right * x + ahead * z],
            delay_s: fx.time / rate,
            life_s: if fx.duration > 0.0 { fx.duration } else { (length - fx.time).max(0.4) } / rate,
            offset: [0.0; 3],
            track: None,
            missile_frames: None,
            motion: Arc::new(Fixed { dir: cast.facing }),
            running_for_life: true,
            hide_at_end: fx.hard_kill,
            light: true,
            label: format!("{} clip effect", fx.clip),
            host_ints: arc.map(|degrees| ("__a_SkillParam1".to_owned(), 0.0, degrees)).into_iter().collect(),
            seed: None,
            policies: Vec::new(),
            missile: None,
            model_missile: false,
        }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleave_clip_sweeps_the_arc_of_its_slices() {
        let row = |start: &str| Row::from([("cltstfunc", start), ("calc5", "11"), ("calc6", "30")].map(|(k, v)| (k.to_owned(), v.to_owned())));
        let number = |text: &str| text.parse().ok();
        assert_eq!(arc(&row("59"), number), Some(132));
        assert_eq!(arc(&row("1"), number), None);
        let timelines = serde_json::json!({"timelines": {"swing": {"duration": 1.0, "animationEvents": [
            {"type": "SpawnVFX", "eventTimestamp": 0.3, "duration": -1.0, "eventParams": [
                {"parameterName": "filename", "value": "sweep.particles"}, {"parameterName": "boneName", "value": "root"}]}]}}});
        let clips = Clips::from([("swing".to_owned(), clip_fx(&timelines, "swing").unwrap())]);
        assert_eq!(plans(&clips, 669, "Cleave").len(), 1);
        let cast = super::super::generic_host_tests::cast();
        let bone = |t: f32, bone: &str| (bone == "root").then(|| { let mut m = [0.0; 16]; m[12] = t; m });
        let drawn = |clip, rate| Drawn { clip, rate, bone: &bone };
        let units = units(&clips, Some(132), &cast, &drawn("swing", 2.0));
        assert_eq!((units[0].delay_s, units[0].anchor), (0.15, [0.3, 0.0, 0.0]));
        assert_eq!(units[0].host_ints, [("__a_SkillParam1".to_owned(), 0.0, 132)]);
        assert!(super::units(&clips, None, &cast, &drawn("other", 1.0)).is_empty());
    }
}

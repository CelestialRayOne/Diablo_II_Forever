//! What a server skill event (`0xA3`) draws: `cltprgfunc1`, or for charge n `cltprgfunc`n, at the event's unit or point.
//! The program functions share the table of the cast functions, so an event is planned as a cast without its server half.

use super::*;

/// The functions an event can run here. 14 takes the missile of its charge.
const CHARGE_RELEASE: u32 = 14;
const DRAWN: [u32; 4] = [CHARGE_RELEASE, 84, 91, 92];

/// The row whose cast draws charge `n` of an event of `row` (0: the event has no charges).
fn event_row(row: &Row, n: u8) -> Option<Row> {
    let cell = |column: &str| row.get(column).map(|v| v.trim()).filter(|v| !v.is_empty());
    let func = cell(&format!("cltprgfunc{}", n.max(1)))?.parse().ok().filter(|f| DRAWN.contains(f))?;
    let mut row = row.clone();
    if func == CHARGE_RELEASE {
        let missile = ["cltmissilea", "cltmissileb", "cltmissilec"].get(usize::from(n.max(1)) - 1).and_then(|column| cell(column))?;
        row.insert("cltmissilea".into(), missile.to_owned());
    }
    row.insert("cltdofunc".into(), func.to_string());
    for column in ["srvdofunc", "srvmissile", "srvmissilea", "srvmissileb", "srvmissilec", "castoverlay"] {
        row.remove(column);
    }
    Some(row)
}

/// The plan of charge `n`; None when the event draws nothing here.
pub(super) fn plan(read: Read, tables: &Tables, skill: u32, lvl: u32, n: u8) -> Option<Result<GenericPlan, String>> {
    let row = event_row(tables.skill(skill).ok()?, n)?;
    Some(plan_row(read, tables, &row, skill, lvl).and_then(|mut plan| {
        // The program places every missile of an event itself.
        plan.create = &CLIENT_ONLY;
        if plan.layers.iter().any(|layer| matches!(layer, Bound::CltDo(..))) { Ok(plan) } else { Err(format!("the event of skill {skill} cannot be planned")) }
    }))
}

/// A bolt that the server sent: missile number `missile` of `skill`, from the cast's origin toward its target.
pub(crate) fn bolt(read: Read, tables: &Tables, missile: i32, skill: u32, lvl: u32) -> Result<GenericPlan, String> {
    const TOWARD: &str = "18";
    let name = tables.missile_of_id(missile).and_then(|row| row.get("Missile")).ok_or_else(|| format!("no missile {missile}"))?;
    let mut row = tables.skill(skill)?.clone();
    row.retain(|column, _| !column.starts_with("cltmissile") && !column.starts_with("srvmissile") && column != "srvdofunc" && column != "castoverlay");
    row.insert("cltmissilea".into(), name.clone());
    row.insert("cltdofunc".into(), TOWARD.into());
    let mut plan = plan_row(read, tables, &row, skill, lvl)?;
    plan.create = &CLIENT_ONLY;
    Ok(plan)
}

/// The charges an event with `param` releases: `prgstack`, or a calc3 above 0, adds the ones below it.
pub(crate) fn charges(row: &Row, lvl: u32, caster: Option<Arc<Caster>>, param: u8) -> std::ops::RangeInclusive<u8> {
    let stacks = || int(row, "prgstack").unwrap_or(0) != 0 || row_formula(row, lvl, caster, "clc3").is_ok_and(|n| n > 0);
    let first = if param > 1 && stacks() { 1 } else { param };
    first..=param
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[(&str, &str)]) -> Row {
        cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_charge_release_takes_the_missile_of_its_charge() {
        let fists = row(&[("cltprgfunc1", "14"), ("cltprgfunc2", "14"), ("cltmissilea", "one"), ("cltmissileb", "two"), ("srvmissilea", "server"), ("srvdofunc", "34")]);
        let second = event_row(&fists, 2).unwrap();
        assert_eq!((second["cltdofunc"].as_str(), second["cltmissilea"].as_str()), ("14", "two"));
        assert!(!second.contains_key("srvmissilea") && !second.contains_key("srvdofunc"));
        assert!(event_row(&fists, 3).is_none(), "no third function");
        assert!(event_row(&row(&[("cltprgfunc1", "12")]), 1).is_none(), "12 draws no missile");
    }

    #[test]
    fn a_stacking_skill_releases_every_charge_below() {
        let of = |cells: &[(&str, &str)], lvl, param| charges(&row(cells), lvl, None, param);
        assert_eq!(of(&[("prgstack", "1")], 1, 3), 1..=3);
        assert_eq!(of(&[], 1, 3), 3..=3);
        assert_eq!(of(&[("prgstack", "1")], 1, 0), 0..=0);
        assert_eq!((of(&[("calc3", "lvl-4")], 5, 3), of(&[("calc3", "lvl-4")], 4, 3)), (1..=3, 3..=3));
    }

    #[test]
    fn a_synced_bolt_flies_from_the_hit_to_the_servers_target() {
        let skills = "skill\t*Id\tsrvmissilea\tsrvdofunc\tcltmissilea\tcltdofunc\nfury\t910\tjavelin\t8\tjavelin\t17\n";
        let missiles = "Missile\t*ID\tRange\tVel\njavelin\t1\t30\t20\nbolt\t2\t30\t16\n";
        let vfx = br#"{"entities":[{"name":"entity_root","components":[{"type":"VfxDefinitionComponent","filename":"fx/bolt.particles"}]}]}"#;
        let read = |rel: &str| match rel {
            SKILLS_TXT => Ok(skills.as_bytes().to_vec()),
            MISSILES_TXT => Ok(missiles.as_bytes().to_vec()),
            MISSILES_JSON => Ok(br#"{"bolt":"ent"}"#.to_vec()),
            "data/hd/missiles/ent.json" => Ok(vfx.to_vec()),
            _ => Err(format!("{rel}: missing")),
        };
        let tables = Tables::read(&read).unwrap();
        let cast = CastInput::at_once([10., 0., 10.], [10., 0., 30.]);
        let units = bolt(&read, &tables, 2, 910, 3).unwrap().spawn(&cast).unwrap();
        assert_eq!((units.len(), units[0].anchor), (1, cast.origin));
        let flown = units[0].motion.path(0.4).0;
        assert!(flown[2] > 1. && flown[0].abs() < 1e-3, "{flown:?}");
        assert!(bolt(&read, &tables, 9, 910, 3).is_err());
    }

    #[test]
    fn an_aura_event_drops_its_missile_on_the_point() {
        let skills = "skill\t*Id\tcltprgfunc1\tcltmissilea\tcltcalc1\tcltcalc2\tcltcalc3\taurarangecalc\nstorm\t901\t92\tbolt\t10\t25\t15\t1\ncalm\t902\t92\tbolt\t10\t25\t15\t\nstrike\t903\t84\tbolt\t\t\t\t\n";
        let missiles = "Missile\tRange\tVel\nbolt\t30\t\n";
        let vfx = br#"{"entities":[{"name":"entity_root","components":[{"type":"VfxDefinitionComponent","filename":"fx/bolt.particles"}]}]}"#;
        let read = |rel: &str| match rel {
            SKILLS_TXT => Ok(skills.as_bytes().to_vec()),
            MISSILES_TXT => Ok(missiles.as_bytes().to_vec()),
            MISSILES_JSON => Ok(br#"{"bolt":"ent"}"#.to_vec()),
            "data/hd/missiles/ent.json" => Ok(vfx.to_vec()),
            _ => Err(format!("{rel}: missing")),
        };
        let tables = Tables::read(&read).unwrap();
        let at = [40., 0., 60.];
        let cast = CastInput {
            origin: at,
            target: at,
            facing: [0., 0., 1.],
            release: crate::map_particles::cast::Release { time: 0., bone: String::new(), offset: [0.; 3] },
            release_rel: None,
            clip: String::new(),
            clip_s: 0.,
            caster: None,
            grid: None,
        };
        let fall = |skill| plan(&read, &tables, skill, 1, 0).unwrap().and_then(|p| p.spawn(&cast));
        let storm = fall(901).unwrap();
        assert_eq!((storm.len(), storm[0].anchor), (1, at));
        let path = |t| storm[0].motion.path(t).0;
        assert!(path(0.)[1] > path(0.2)[1] && path(0.2)[1] > 0. && path(0.)[0] > path(0.2)[0], "falls from the side: {:?} {:?}", path(0.), path(0.2));
        assert_eq!(path(0.4), [0.; 3], "on the point after calc1 frames");
        let strike = fall(903).unwrap();
        assert_eq!((strike[0].motion.path(0.).0[0], strike[0].motion.path(0.28).0), (0., [0.; 3]));
        assert!(fall(902).is_err(), "no range, no missile");
    }
}

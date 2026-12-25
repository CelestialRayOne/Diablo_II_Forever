//! ESR's items with a life-saving state (alchemy), whose icons show the cooldown of that state.

use toml::{Table, Value};

use crate::settings::GameSettings;

#[derive(Clone, Debug, PartialEq)]
pub struct SweepItems {
    /// The character's stat with the seconds left.
    pub stat: u16,
    /// The whole cooldown.
    pub seconds: u32,
    /// Item codes.
    pub codes: Vec<String>,
    /// Names of uniqueitems.txt.
    pub uniques: Vec<String>,
}

pub fn read(settings: &GameSettings) -> Vec<SweepItems> {
    settings.plugin("alchemy", "").map(parse).unwrap_or_default()
}

fn parse(alchemy: &Table) -> Vec<SweepItems> {
    if alchemy.get("cooldown_sweep").and_then(|sweep| sweep.get("enabled")?.as_bool()) == Some(false) {
        return Vec::new();
    }
    let entries = alchemy.get("reincarnation").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_table);
    entries.filter_map(|entry| {
        let number = |key: &str| entry.get(key).and_then(Value::as_integer);
        let texts = |key: &str| entry.get(key).and_then(Value::as_array).into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_owned())).collect();
        Some(SweepItems {
            stat: u16::try_from(number("cooldown_stat")?).ok()?,
            seconds: u32::try_from(number("cooldown_seconds")?).ok().filter(|&seconds| seconds > 0)?,
            codes: texts("sweep_items"),
            uniques: texts("sweep_uniques"),
        })
    }).collect()
}

#[test]
fn entries_name_their_items() {
    let file: Table = "[[reincarnation]]\ncooldown_stat = 945\ncooldown_seconds = 300\nsweep_items = [\"35p\"]\n\
        [[reincarnation]]\ncooldown_stat = 1021\ncooldown_seconds = 300\nsweep_uniques = [\"Guardian Angel\"]\n\
        [[reincarnation]]\nstate = 1".parse().unwrap();
    assert_eq!(parse(&file), [
        SweepItems { stat: 945, seconds: 300, codes: vec!["35p".into()], uniques: vec![] },
        SweepItems { stat: 1021, seconds: 300, codes: vec![], uniques: vec!["Guardian Angel".into()] },
    ]);
}

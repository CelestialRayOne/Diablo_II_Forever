//! What the bar over a monster says in a mod with its own bar (`monster-display.toml`): level, life, modifiers, aura,
//! resistances and immunities.

use std::sync::OnceLock;

use d2_gs::d2r::MonsterDetails;
use d2_tables::settings::Table;
use d2r_ui::monster_bar::{BarSizes, BarText};

use super::{BarFacts, TargetRank, TargetView};

const PLUGIN: &str = "monster-display";
const AURA_ENCHANTED: u8 = 30;
/// `MonsterDetails::resistances` in its order: the name in the template and the immunity text.
const ELEMENTS: [(&str, &str); 6] = [
    ("fire", "strScaryMonDesc1"), ("lightning", "strScaryMonDesc3"), ("cold", "strScaryMonDesc2"),
    ("poison", "strScaryMonDesc4"), ("magic", "strScaryMonDesc6"), ("physical", "strScaryMonDesc5"),
];
/// The game's order of the immunity line.
const IMMUNITY_ORDER: [usize; 6] = [5, 4, 0, 1, 2, 3];

pub struct BarSettings {
    pub sizes: BarSizes,
    level: Option<String>,
    life: bool,
    percent: bool,
    affixes: bool,
    hidden_on_minions: Vec<i64>,
    affix_color: i64,
    separate_aura: bool,
    aura_level: String,
    immunities: bool,
    /// The template, and the colours of its values and of the text between them.
    resistances: Option<(String, [i64; 6], i64)>,
}

impl BarSettings {
    fn read(section: impl Fn(&str) -> Option<Table>) -> Option<Self> {
        section("")?;
        let [bar, text, res] = ["bar", "text", "resistances"].map(|name| section(name).unwrap_or_default());
        let number = |t: &Table, key: &str, default: f64| {
            t.get(key).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64))).unwrap_or(default) as f32
        };
        let on = |t: &Table, key: &str| t.get(key).and_then(|v| v.as_bool()).unwrap_or(true);
        let word = |t: &Table, key: &str, default: &str| t.get(key).and_then(|v| v.as_str()).unwrap_or(default).to_owned();
        let color = |t: &Table, key: &str, default: i64| t.get(key).and_then(|v| v.as_integer()).unwrap_or(default);
        let element = |i: usize| color(&res, &format!("{}_color", ELEMENTS[i].0), ELEMENT_COLORS[i]);
        Some(Self {
            sizes: BarSizes {
                width: number(&bar, "width", 800.),
                boss_width: number(&bar, "boss_width_multiplier", 2.),
                boss_height: number(&bar, "boss_height_multiplier", 1.25),
                frame_height: number(&bar, "frame_height", 101.),
                row_gap: number(&text, "row_gap", 10.),
            },
            level: on(&text, "show_level").then(|| word(&text, "level_label", "Level")),
            life: on(&text, "show_hp"),
            percent: on(&text, "show_hp_percent"),
            affixes: on(&text, "show_affixes"),
            hidden_on_minions: text.get("minion_hidden_affixes").and_then(|v| v.as_array())
                .map(|list| list.iter().filter_map(|v| v.as_integer()).collect()).unwrap_or_default(),
            affix_color: color(&text, "affix_color", 4),
            separate_aura: on(&text, "separate_aura"),
            aura_level: word(&text, "aura_level_label", "Lv."),
            immunities: on(&text, "show_immunities"),
            resistances: on(&res, "show").then(|| (
                word(&res, "template", "{fire} {lightning} {cold} {poison} {magic} {physical}"),
                std::array::from_fn(element),
                color(&res, "separator_color", 0),
            )),
        })
    }

    /// The settings of this game, `None` when it has no such bar.
    pub fn active() -> Option<&'static Self> {
        static SETTINGS: OnceLock<Option<BarSettings>> = OnceLock::new();
        let profile = crate::native_profile::data_profile();
        if !profile.is_d2rloader() {
            return None;
        }
        SETTINGS.get_or_init(|| Self::read(|section| profile.settings().plugin(PLUGIN, section).cloned())).as_ref()
    }
}

const ELEMENT_COLORS: [i64; 6] = [1, 9, 3, 2, 8, 4];

/// The game's letter of a colour number.
fn colored(text: &str, color: i64) -> String {
    let code = u8::try_from(color).ok().and_then(|n| b'0'.checked_add(n)).map_or('0', char::from);
    if text.is_empty() { String::new() } else { format!("ÿc{code}{text}ÿc0") }
}

/// `details` are the server's numbers for this monster; without them only what the client knows is shown.
pub fn bar_text(
    settings: &BarSettings,
    target: &TargetView,
    details: Option<(&MonsterDetails, u8)>,
    strings: &dyn Fn(&str) -> Option<String>,
    skill: &dyn Fn(u16) -> String,
) -> BarText {
    let string = |key: &str| strings(key).unwrap_or_default();
    let separator = || colored(&strings("TargetHealthBarTextSeparator").unwrap_or_else(|| ", ".into()), 5);
    let BarFacts { boss, kind, description, modifiers } = &target.bar;
    let mut out = BarText { boss: *boss, ..Default::default() };

    let mut percent = if target.life > 0. { ((target.life * 100.).ceil() as u64).clamp(1, 100) } else { 0 };
    if let Some((MonsterDetails { life: [life, max], .. }, _)) = details.filter(|(d, _)| d.life[1] > 0) {
        let (life, max) = (u64::from(*life.min(max)), u64::from(*max));
        percent = (life * 100).div_ceil(max);
        if settings.life {
            out.life = format!("{life} / {max}");
        }
    }
    if settings.percent {
        out.percent = format!("{}({percent}%)", if out.life.is_empty() { "" } else { " " });
    }

    let minion = target.rank == TargetRank::Minion;
    let shown: Vec<_> = modifiers.iter().filter(|(id, _)| !minion || !settings.hidden_on_minions.contains(&i64::from(*id))).collect();
    // Below a monster with modifiers the first row is the type alone.
    let mut kind = kind.clone().unwrap_or_default();
    if (shown.is_empty() || target.rank == TargetRank::Champion) && let Some(text) = description {
        if !kind.is_empty() {
            kind += &separator();
        }
        kind += text;
    }
    let level = details.filter(|(_, level)| *level > 0).zip(settings.level.as_ref()).map(|((_, level), label)| format!("{label} {level}"));
    out.rows[0] = [level.unwrap_or_default(), kind].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");

    let apart = |id: u8| settings.separate_aura && id == AURA_ENCHANTED;
    if settings.affixes {
        let words: Vec<_> = shown.iter().filter(|(id, _)| !apart(*id)).map(|(_, word)| colored(word, settings.affix_color)).collect();
        out.rows[1] = words.join(&separator());
    }
    if let Some((_, word)) = shown.iter().find(|(id, _)| apart(*id)) {
        let auras: Vec<_> = details.iter().flat_map(|(d, _)| &d.auras)
            .map(|&(id, level)| format!("{} {} {level}", skill(id), settings.aura_level)).collect();
        let list = if auras.is_empty() { String::new() } else { format!(" ({})", auras.join(" / ")) };
        out.rows[2] = colored(&format!("{word}{list}"), settings.affix_color);
    }

    let Some((details, _)) = details.filter(|_| !target.corpse) else { return out };
    if let Some((template, colors, between)) = &settings.resistances {
        out.rows[3] = resistance_row(template, colors, *between, &details.resistances);
    }
    if settings.immunities {
        let immune = IMMUNITY_ORDER.iter().filter(|&&i| details.resistances[i] >= 100);
        out.rows[4] = immune.map(|&i| colored(&string(ELEMENTS[i].1), ELEMENT_COLORS[i])).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(&separator());
    }
    out
}

fn resistance_row(template: &str, colors: &[i64; 6], between: i64, values: &[i16; 6]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, tail)) = after.split_once('}') else { break };
        out += &colored(before, between);
        if let Some(i) = ELEMENTS.iter().position(|(element, _)| *element == name) {
            out += &colored(&values[i].to_string(), colors[i]);
        }
        rest = tail;
    }
    out + &colored(rest, between)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> BarSettings {
        let file: Table = "[bar]\nwidth = 600\n[text]\nminion_hidden_affixes = [9]\n[resistances]\ntemplate = \"{fire}|{physical}\"\n"
            .parse().unwrap();
        BarSettings::read(|name| if name.is_empty() { Some(file.clone()) } else { file.get(name)?.as_table().cloned() }).unwrap()
    }

    fn text(target: &TargetView, details: Option<(&MonsterDetails, u8)>) -> BarText {
        bar_text(&settings(), target, details, &|key| Some(if key == "TargetHealthBarTextSeparator" { "*" } else { key }.into()), &|id| format!("skill{id}"))
    }

    #[test]
    fn a_unique_shows_its_numbers_modifiers_and_aura() {
        let mut target = TargetView {
            name: "Bishibosh".into(), life: 0.5, rank: TargetRank::Unique, corpse: false, descriptor: None, immunity_masks: [0; 3],
            bar: BarFacts {
                kind: Some("Demon".into()), description: Some("Bleeds".into()),
                modifiers: vec![(9, "Fire".into()), (30, "Aura".into())], ..Default::default()
            },
        };
        let details = MonsterDetails { unit_id: 1, life: [1, 300], resistances: [110, 0, 0, 0, 0, -5], auras: vec![(98, 4)], ..Default::default() };
        let full = text(&target, Some((&details, 85)));
        assert_eq!((full.life.as_str(), full.percent.as_str()), ("1 / 300", " (1%)"));
        assert_eq!(full.rows, [
            "Level 85 Demon", "ÿc4Fireÿc0", "ÿc4Aura (skill98 Lv. 4)ÿc0", "ÿc1110ÿc0ÿc0|ÿc0ÿc4-5ÿc0", "ÿc1strScaryMonDesc1ÿc0",
        ]);
        let unknown = text(&target, None);
        assert_eq!((unknown.life.as_str(), unknown.percent.as_str()), ("", "(50%)"));
        assert_eq!(unknown.rows, ["Demon", "ÿc4Fireÿc0", "ÿc4Auraÿc0", "", ""]);
        // A minion does not list what only its leader has.
        (target.rank, target.bar.modifiers) = (TargetRank::Minion, vec![(9, "Fire".into())]);
        assert_eq!(text(&target, None).rows[..2], ["Demonÿc5*ÿc0Bleeds", ""]);
    }
}

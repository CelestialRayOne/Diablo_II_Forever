//! Clicks on a stack of the materials tabs that turn it into its next tier or back (`d2_tables::conversions`) or move
//! some of it, and their tooltip lines.

use super::item_hints::{CTRL_LEFT_CLICK, CTRL_SHIFT_LEFT_CLICK, EQUIP, MOVE_CUBE, MOVE_INVENTORY, RIGHT_CLICK_MOVES, fill_s};
use d2_gs::stash::Action as Request;
use d2_tables::conversions::{Conversions, Output, Step, code};

/// The keys held during a click on a stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Keys {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub right: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Click {
    /// The click has its usual meaning.
    Usual,
    /// The recipe needs more of the item.
    Refused,
    Send(Request),
}

pub(super) fn rules() -> Option<&'static Conversions> {
    crate::native_profile::data_profile().settings().conversions.as_ref()
}

/// The most units one right click moves.
const RIGHT_CLICK_UNITS: u32 = 3;

/// Where a unit of a stack finds room now.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Room {
    pub belt: bool,
    pub backpack: bool,
    pub cube: bool,
}

/// What a click on a stack of `have` units does. `cube`: the player has one.
pub(super) fn click(rules: &Conversions, item: &str, class: u16, have: u32, keys: Keys, cube: bool) -> Click {
    let Some(item) = code(item.trim()) else { return Click::Usual };
    if have == 0 {
        return Click::Usual;
    }
    if !keys.ctrl && keys.shift != keys.alt && rules.direction(keys.alt).lists(item) {
        let enough = rules.direction(keys.alt).step(item).is_some_and(|step| have >= step.consume);
        return if enough { Click::Send(Request::Convert { class, down: keys.alt, all: keys.right }) } else { Click::Refused };
    }
    let count = if keys.right { have.min(RIGHT_CLICK_UNITS) as u8 } else { 1 };
    match keys {
        Keys { ctrl: true, shift: false, .. } => Click::Send(Request::ToBelt { class, count }),
        Keys { ctrl: true, shift: true, .. } if cube => Click::Send(Request::ToCube { class, count }),
        Keys { ctrl: false, shift: true, right: false, .. } => Click::Send(Request::ToBelt { class, count: 1 }),
        _ => Click::Usual,
    }
}

/// The tooltip lines of a stack of `have` units. `text` gives the string of a key.
pub(super) fn lines(rules: &Conversions, item: &str, have: u32, room: Room, text: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let Some(item) = code(item.trim()) else { return Vec::new() };
    let mut out = Vec::new();
    // The right click moves up to three.
    let more = || match have {
        0 | 1 => String::new(),
        _ => text(RIGHT_CLICK_MOVES).map_or_else(String::new, |line| line.replace("%u", &have.min(RIGHT_CLICK_UNITS).to_string())),
    };
    let combo = text(CTRL_LEFT_CLICK).unwrap_or_default();
    if room.belt {
        out.extend(text("MaterialUpgradeMoveToBelt").map(|line| line.replace("{combo}", &combo) + &more()));
        // Shift upgrades an item of a recipe.
        if !rules.direction(false).lists(item) {
            out.extend(text(EQUIP));
        }
    } else if room.backpack {
        out.extend(text(MOVE_INVENTORY).map(|line| fill_s(&line, &combo) + &more()));
    }
    if room.cube {
        out.extend(text(MOVE_CUBE).zip(text(CTRL_SHIFT_LEFT_CLICK)).map(|(line, combo)| fill_s(&line, &combo) + &more()));
    }
    let keys = [
        (false, ["MaterialUpgradeMakeOne", "MaterialUpgradeMakeAll", "MaterialUpgradeNotEnough"]),
        (true, ["MaterialUpgradeDowngradeOne", "MaterialUpgradeDowngradeAll", "MaterialUpgradeDowngradeNotEnough"]),
    ];
    for (down, [one, all, short]) in keys {
        let Some(step) = rules.direction(down).step(item) else { continue };
        let result = text(&step.text).unwrap_or_else(|| fallback(rules, step));
        let mut add = |key: &str, times: u32| {
            out.extend(text(key).map(|line| {
                [("made", times * step.produce), ("used", times * step.consume), ("need", step.consume), ("have", have)]
                    .iter()
                    .fold(line.replace("{result}", &result), |line, (name, value)| line.replace(&format!("{{{name}}}"), &value.to_string()))
            }));
        };
        match have / step.consume {
            0 => add(short, 1),
            times => {
                add(one, 1);
                if times > 1 {
                    add(all, times);
                }
            }
        }
    }
    out
}

fn fallback(rules: &Conversions, step: &Step) -> String {
    match step.output {
        Output::Stack(code) | Output::Inventory(code) => String::from_utf8_lossy(&code).trim_end().to_owned(),
        Output::Pool(pool) => rules.pools[pool].name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_and_lines_follow_the_recipes() {
        let file = r#"
            [[chain]]
            consume = 3
            items = ["a", "b"]
            strings = [{ item = "a", key = "B" }]
            [[downgrade]]
            consume = 1
            produce = 3
            items = ["b", "a"]
        "#;
        let rules = Conversions::read(&file.parse().unwrap()).unwrap();
        let shift = Keys { shift: true, ..Keys::default() };
        let all = Keys { right: true, ..shift };
        let alt = Keys { alt: true, ..Keys::default() };
        let ctrl = Keys { ctrl: true, ..Keys::default() };
        let click = |item, have, keys| click(&rules, item, 7, have, keys, true);
        assert_eq!(click("a", 7, shift), Click::Send(Request::Convert { class: 7, down: false, all: false }));
        assert_eq!(click("a", 7, all), Click::Send(Request::Convert { class: 7, down: false, all: true }));
        assert_eq!(click("b", 1, alt), Click::Send(Request::Convert { class: 7, down: true, all: false }));
        assert_eq!((click("a", 2, shift), click("b", 9, shift)), (Click::Refused, Click::Refused), "too few, last tier");
        assert_eq!(click("r", 9, shift), Click::Send(Request::ToBelt { class: 7, count: 1 }), "in no recipe");
        assert_eq!(click("a", 2, Keys { right: true, ..ctrl }), Click::Send(Request::ToBelt { class: 7, count: 2 }));
        assert_eq!(click("a", 9, Keys::default()), Click::Usual);
        let both = Keys { shift: true, ..ctrl };
        assert_eq!(click("a", 9, both), Click::Send(Request::ToCube { class: 7, count: 1 }));
        assert_eq!(click("a", 9, Keys { right: true, ..both }), Click::Send(Request::ToCube { class: 7, count: 3 }));
        assert_eq!(super::click(&rules, "a", 7, 9, both, false), Click::Usual, "no cube");

        let text = |key: &str| Some(match key {
            "MaterialUpgradeMakeOne" => "one {made} {result} for {used}".to_owned(),
            "MaterialUpgradeMakeAll" => "all {made} {result} for {used}".to_owned(),
            "MaterialUpgradeNotEnough" => "{need} for {result}, have {have}".to_owned(),
            "MaterialUpgradeDowngradeOne" => "down {made} {result}".to_owned(),
            "B" => "Bee".to_owned(),
            "MaterialUpgradeMoveToBelt" => "{combo} to belt".to_owned(),
            MOVE_INVENTORY => "%s to bag".to_owned(),
            MOVE_CUBE => "%s to cube".to_owned(),
            CTRL_LEFT_CLICK => "C".to_owned(),
            CTRL_SHIFT_LEFT_CLICK => "CS".to_owned(),
            RIGHT_CLICK_MOVES => " (%u)".to_owned(),
            EQUIP => "S to equip".to_owned(),
            _ => return None,
        });
        let none = Room::default();
        let all = Room { belt: true, backpack: true, cube: true };
        assert_eq!(lines(&rules, "r", 9, all, text), ["C to belt (3)", "S to equip", "CS to cube (3)"]);
        assert_eq!(lines(&rules, "r", 1, Room { backpack: true, ..none }, text), ["C to bag"]);
        assert_eq!(lines(&rules, "b", 1, Room { belt: true, ..none }, text), ["C to belt", "down 3 a"], "Shift upgrades it");
        assert_eq!(lines(&rules, "a", 7, none, text), ["one 1 Bee for 3", "all 2 Bee for 6"]);
        assert_eq!(lines(&rules, "a", 2, none, text), ["3 for Bee, have 2"]);
        assert_eq!(lines(&rules, "b", 1, none, text), ["down 3 a"]);
    }
}

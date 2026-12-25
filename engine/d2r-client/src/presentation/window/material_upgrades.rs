//! Clicks on a stack of the materials tabs that turn it into its next tier or back, and their tooltip lines
//! (`d2_tables::conversions`).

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

/// What a click on a stack of `have` units does.
pub(super) fn click(rules: &Conversions, item: &str, class: u16, have: u32, keys: Keys) -> Click {
    let Some(item) = code(item.trim()) else { return Click::Usual };
    if have == 0 {
        return Click::Usual;
    }
    if !keys.ctrl && keys.shift != keys.alt && rules.direction(keys.alt).lists(item) {
        let enough = rules.direction(keys.alt).step(item).is_some_and(|step| have >= step.consume);
        return if enough { Click::Send(Request::Convert { class, down: keys.alt, all: keys.right }) } else { Click::Refused };
    }
    match keys {
        Keys { ctrl: true, shift: false, right, .. } => {
            Click::Send(Request::ToBelt { class, count: if right { have.min(RIGHT_CLICK_UNITS) as u8 } else { 1 } })
        }
        Keys { ctrl: false, shift: true, right: false, .. } => Click::Send(Request::ToBelt { class, count: 1 }),
        _ => Click::Usual,
    }
}

/// The tooltip lines of a stack of `have` units. `text` gives the string of a key.
pub(super) fn lines(rules: &Conversions, item: &str, have: u32, text: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let Some(item) = code(item.trim()) else { return Vec::new() };
    let mut out = Vec::new();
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
        let click = |item, have, keys| click(&rules, item, 7, have, keys);
        assert_eq!(click("a", 7, shift), Click::Send(Request::Convert { class: 7, down: false, all: false }));
        assert_eq!(click("a", 7, all), Click::Send(Request::Convert { class: 7, down: false, all: true }));
        assert_eq!(click("b", 1, alt), Click::Send(Request::Convert { class: 7, down: true, all: false }));
        assert_eq!((click("a", 2, shift), click("b", 9, shift)), (Click::Refused, Click::Refused), "too few, last tier");
        assert_eq!(click("r", 9, shift), Click::Send(Request::ToBelt { class: 7, count: 1 }), "in no recipe");
        assert_eq!(click("a", 2, Keys { right: true, ..ctrl }), Click::Send(Request::ToBelt { class: 7, count: 2 }));
        assert_eq!((click("a", 9, Keys::default()), click("a", 9, Keys { shift: true, ..ctrl })), (Click::Usual, Click::Usual));

        let text = |key: &str| Some(match key {
            "MaterialUpgradeMakeOne" => "one {made} {result} for {used}".to_owned(),
            "MaterialUpgradeMakeAll" => "all {made} {result} for {used}".to_owned(),
            "MaterialUpgradeNotEnough" => "{need} for {result}, have {have}".to_owned(),
            "MaterialUpgradeDowngradeOne" => "down {made} {result}".to_owned(),
            "B" => "Bee".to_owned(),
            _ => return None,
        });
        assert_eq!(lines(&rules, "a", 7, text), ["one 1 Bee for 3", "all 2 Bee for 6"]);
        assert_eq!(lines(&rules, "a", 2, text), ["3 for Bee, have 2"]);
        assert_eq!(lines(&rules, "b", 1, text), ["down 3 a"]);
    }
}

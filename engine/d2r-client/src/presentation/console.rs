//! The console: a command line over the top of the game, opened with Ctrl and the key left of 1. It changes this
//! player's options, shows what the client knows, and sends the commands of the game to the server, whose answers
//! arrive as chat lines and are repeated here. The server decides who may cheat (`/cheats`).
use std::collections::VecDeque;

use d2r_ui::draw::Rect;
use d2r_ui::options::store::{Def, Kind, Store};
use d2r_ui::text::{HAlign, Style, VAlign};
use d2r_ui::ui::Ui;
use serde_json::Value;

use super::chat_box::{ChatBox, ChatKey};
use super::debug_view::{Order, TIMES};
use crate::notices;
use crate::wire::chat_input::{ClientCommand, mod_commands, parse_client_command, server_command};
use crate::wire::chat_view::MessageLine;
use crate::wire::commands::WireCommand;

/// Kept lines of output and of typed commands.
const OUTPUT: usize = 2000;
const TYPED: usize = 200;
/// Lines of one long answer.
const LIST: usize = 60;

const BACKGROUND: [f32; 4] = [0.03, 0.04, 0.06, 0.88];
const EDGE: [f32; 4] = [0.36, 0.52, 0.60, 1.];
const TYPED_COLOR: [f32; 4] = [0.95, 0.95, 0.92, 1.];
const ANSWER_COLOR: [f32; 4] = [0.66, 0.78, 0.82, 1.];
const WRONG_COLOR: [f32; 4] = [0.93, 0.55, 0.45, 1.];

/// The commands: name, arguments, what it does. The ones the server runs are sent as `/name`.
const HERE: &[(&str, &str, &str)] = &[
    ("help", "[command]", "lists the commands"),
    ("clear", "", "empties this window"),
    ("options", "[text]", "lists the options with this text in the name"),
    ("get", "<option>", "shows an option and the values it takes"),
    ("set", "<option> <value>", "changes an option and keeps it"),
    ("areas", "[text]", "lists the areas with their numbers"),
    ("id", "", "shows the code others type to join this game"),
    ("notices", "", "shows what happened around the games"),
    ("rules", "[text]", "lists the rules the mod changes"),
    ("fps", "", "shows or hides the frame rate"),
    ("details", "", "shows or hides frame times, the place and the units around"),
    ("nopickup", "", "turns picking up on or off"),
    ("model", "<name>|off", "gives your hero another model, or lists them"),
    ("wiki", "", "opens or closes the guide to the mod"),
    ("recipes", "", "opens or closes the list of cube recipes"),
    ("players", "<1-8 or auto>", "monsters as strong as for this many players"),
    ("say", "<text>", "says the text in the game"),
    ("debugkeys", "<on or off>", "lets the number pad move the camera, zoom, and stop the time"),
    ("zoom", "<0.25 to 6, or off>", "holds the camera near or far"),
    ("time", "<sunrise, morning, day, evening, sunset, night or off>", "holds the time of day"),
    ("camera", "[<right> <down>]", "moves the camera away from the hero, or back with the game's zoom and time"),
];
const SERVER: &[(&str, &str, &str)] = &[
    ("cheats", "<on or off>", "allows the commands below in an own game"),
    ("item", "<code> [quality 1-9] [level]", "makes an item"),
    ("monster", "<number> [count]", "makes monsters"),
    ("warp", "<area number>", "goes to an area"),
    ("stat", "<number> [value]", "shows or sets a stat"),
    ("waypoints", "", "opens all waypoints"),
    ("quests", "", "completes the quests of this difficulty"),
    ("god", "", "takes no damage"),
    ("gold", "[amount]", "gives gold"),
    ("heal", "", "fills life and mana"),
    ("level", "<number>", "raises the level"),
    ("respec", "", "gives all points back"),
    ("killall", "", "kills the monsters around"),
    ("dummy", "[monster number]", "makes a monster that stands still and lives on, then tells what your hits did"),
    ("hits", "", "tells what hit your hero since you last asked"),
    ("op", "<player>", "the host lets another player use these commands until the game ends"),
    ("deop", "<player>", "takes that right back"),
    ("recipe", "<number> [made]", "gives what a recipe of the cube takes, or puts what it makes into the cube"),
    ("herald", "[tier]", "tells when the next Herald comes, or puts one beside you"),
    ("chronicle", "<find or forget> <all, or unique, set or runeword and a number>", "edits your Chronicle"),
    ("drops", "<monster number> [kills]", "counts what so many kills of a monster would drop for you"),
    ("seed", "[number]", "shows the number of this map, or the host starts again on the map of that number"),
    ("remove", "<items or corpses>", "takes them off the ground of this area"),
    ("shrine", "<number>", "puts a shrine beside you"),
    ("hireling", "<level>", "gives your hireling another level"),
    ("draw", "<rooms, tiles, blocked, paths, units, missiles or off>", "draws on the ground what the server knows of the places around"),
    ("frames", "<stop, go or a number>", "stops the time of a game you play alone, or lets so many frames pass"),
    ("newgame", "", "the host starts again on a new map and asks the others to follow"),
];

/// What a command asks of the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    None,
    Send(WireCommand),
    Client(ClientCommand),
    Set { id: &'static str, value: Value },
    Debug(Order),
}

/// What the console can look up while it runs a command.
pub struct Facts<'a> {
    pub options: &'a Store,
    pub areas: &'a dyn Fn(u16) -> Option<&'a str>,
    pub game_id: Option<String>,
    /// Keeps the map for the next own game. False: no map has this number.
    pub ask_map: &'a dyn Fn(u32) -> bool,
    /// The server lets this player cheat.
    pub may_cheat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voice {
    Typed,
    Answer,
    Wrong,
}

pub struct Console {
    open: bool,
    line: ChatBox,
    output: VecDeque<(String, Voice)>,
    /// Lines scrolled up from the newest.
    scroll: usize,
    /// The last server line shown here.
    heard: u64,
    /// The place on the screen of the last frame.
    area: Rect,
}

impl Default for Console {
    fn default() -> Self {
        Self { open: false, line: ChatBox::line(TYPED), output: VecDeque::new(), scroll: 0, heard: 0, area: Rect::new(0., 0., 0., 0.) }
    }
}

impl Console {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self, lines: &[MessageLine]) {
        self.open = !self.open;
        self.scroll = 0;
        if self.open {
            // Only what is said from now on belongs here.
            self.heard = lines.last().map_or(self.heard, |line| line.seq);
            self.line.open_with("");
            if self.output.is_empty() {
                self.print("Type help and press Enter. Tab completes a word.", Voice::Answer);
            }
        }
    }

    pub fn contains(&self, at: [f32; 2]) -> bool {
        self.open && self.area.contains(at)
    }

    pub fn wheel(&mut self, notches: i32) {
        self.scroll = self.scroll.saturating_add_signed(3 * notches as isize).min(self.output.len().saturating_sub(1));
    }

    /// Repeats what the server said since the console opened.
    pub fn hear(&mut self, lines: &[MessageLine]) {
        if !self.open {
            return;
        }
        for line in lines.iter().filter(|line| line.seq > self.heard).cloned().collect::<Vec<_>>() {
            self.heard = line.seq;
            self.print(&line.text, Voice::Answer);
        }
    }

    pub fn print(&mut self, text: &str, voice: Voice) {
        for line in text.lines() {
            self.output.push_back((line.to_owned(), voice));
        }
        while self.output.len() > OUTPUT {
            self.output.pop_front();
        }
        self.scroll = 0;
    }

    pub fn key(&mut self, key: ChatKey, facts: &Facts<'_>) -> Effect {
        match key {
            ChatKey::Escape => self.open = false,
            ChatKey::Enter => {
                let typed = self.line.take_line();
                self.line.open_with("");
                if !typed.trim().is_empty() {
                    self.print(&format!("> {}", typed.trim()), Voice::Typed);
                    return self.run(typed.trim(), facts);
                }
            }
            key => {
                self.line.key(key, &[]);
            }
        }
        Effect::None
    }

    /// Tab: completes the word before the end of the line, or shows what it can become.
    pub fn complete(&mut self, facts: &Facts<'_>) {
        let typed = self.line.open_text().unwrap_or("").to_owned();
        let start = typed.rfind(' ').map_or(0, |i| i + 1);
        let word = typed[start..].to_ascii_lowercase();
        let all: Vec<String> = match typed[..start].split_whitespace().collect::<Vec<_>>()[..] {
            [] | ["help"] => {
                HERE.iter().chain(SERVER).map(|c| c.0.to_owned()).chain(mod_commands().into_iter().map(|c| c.0)).collect()
            }
            ["get" | "set" | "options"] => facts.options.defs().iter().map(|d| d.id.to_owned()).collect(),
            ["set", id] => facts.options.defs().iter().find(|d| d.id == id).map(values).unwrap_or_default(),
            ["cheats"] => vec!["on".into(), "off".into()],
            ["remove"] => vec!["items".into(), "corpses".into()],
            ["draw"] => d2_gs::d2r::DebugLines::KINDS.iter().chain(&["off"]).map(|kind| (*kind).to_owned()).collect(),
            ["time"] => TIMES.iter().chain(&["off"]).map(|time| (*time).to_owned()).collect(),
            ["frames"] => vec!["stop".into(), "go".into()],
            ["debugkeys"] => vec!["on".into(), "off".into()],
            ["recipe", _] => vec!["made".into()],
            ["chronicle"] => vec!["find".into(), "forget".into()],
            ["chronicle", _] => ["all", "unique", "set", "runeword"].map(String::from).to_vec(),
            _ => Vec::new(),
        };
        let fits: Vec<&String> = all.iter().filter(|w| w.starts_with(word.trim_start_matches('/'))).collect();
        let Some(first) = fits.first() else { return };
        let common = first
            .char_indices()
            .map(|(i, c)| i + c.len_utf8())
            .take_while(|&end| fits.iter().all(|w| w.as_bytes().get(..end) == first.as_bytes().get(..end)))
            .last()
            .unwrap_or(0);
        let whole = if fits.len() == 1 { " " } else { "" };
        self.line.open_with(&format!("{}{}{whole}", &typed[..start], &first[..common]));
        if fits.len() > 1 && common <= word.len() {
            let names = fits.iter().take(LIST).map(|w| w.as_str()).collect::<Vec<_>>().join("  ");
            self.print(&names, Voice::Answer);
        }
    }

    fn run(&mut self, typed: &str, facts: &Facts<'_>) -> Effect {
        let typed = typed.trim_start_matches('/');
        let (command, rest) = typed.split_once(' ').unwrap_or((typed, ""));
        let (command, rest) = (command.to_ascii_lowercase(), rest.trim());
        let known = HERE.iter().chain(SERVER).find(|c| c.0 == command);
        let answer = match command.as_str() {
            "help" => Ok(help(rest)),
            "clear" => {
                self.output.clear();
                return Effect::None;
            }
            "options" => Ok(listed(facts.options.defs().iter().filter(|d| d.id.contains(rest)).map(|d| format!("{} = {}", d.id, shown(&facts.options.get(d.id)))), NOTHING)),
            "get" => find(facts.options, rest).map(|d| format!("{} = {} ({})", d.id, shown(&facts.options.get(d.id)), values(d).join(", "))),
            "set" => {
                let (id, value) = rest.split_once(' ').unwrap_or((rest, ""));
                match find(facts.options, id).and_then(|d| read(d, value.trim()).map(|value| (d.id, value))) {
                    Ok((id, value)) => {
                        self.print(&format!("{id} = {}", shown(&value)), Voice::Answer);
                        return Effect::Set { id, value };
                    }
                    Err(why) => Err(why),
                }
            }
            "areas" => {
                let rest = rest.to_lowercase();
                let named = (1..=u16::MAX).filter_map(|id| (facts.areas)(id).map(|name| (id, name)));
                Ok(listed(named.filter(|(_, name)| name.to_lowercase().contains(&rest)).map(|(id, name)| format!("{id}  {name}")), NOTHING))
            }
            "id" => Ok(facts.game_id.clone().unwrap_or_else(|| "Nobody can join this game by a code.".into())),
            "notices" => {
                let all = notices::all();
                notices::mark_read();
                Ok(listed(all.iter().rev().map(|n| format!("{}: {}", n.level.name(), n.text)), "Nothing happened yet."))
            }
            "rules" => {
                let rest = rest.to_lowercase();
                let rules = notices::rules().into_iter().filter(|(rule, ..)| rule.to_lowercase().contains(&rest));
                Ok(listed(rules.map(|(rule, plain, here, by)| format!("{rule}: {here} (plain game: {plain}) {by}").trim_end().to_owned()), "The mod changes no such rule."))
            }
            "debugkeys" | "zoom" | "time" | "camera" if !facts.may_cheat => Err("Only in your own game, or when the host lets you cheat.".into()),
            "debugkeys" | "zoom" | "time" | "camera" => match Order::parse(&command, rest) {
                Some(order) => return Effect::Debug(order),
                None => Err(usage(&command)),
            },
            "say" if !rest.is_empty() => return self.send(rest),
            "fps" | "details" | "nopickup" | "players" | "model" | "wiki" | "recipes" => match parse_client_command(&format!("/{command} {rest}").trim_end().to_owned()) {
                Some(done @ (ClientCommand::ToggleFps | ClientCommand::ToggleDetails | ClientCommand::ToggleNoPickup | ClientCommand::SetPlayers(_) | ClientCommand::HeroModel(_) | ClientCommand::Guide(_))) => return Effect::Client(done),
                _ => Err(usage(&command)),
            },
            "seed" if !rest.is_empty() => match rest.parse() {
                Ok(map) if (facts.ask_map)(map) => return self.send("/newgame"),
                _ => Err("A map has a number from 1 to 4294967294.".into()),
            },
            _ if SERVER.iter().any(|c| c.0 == command) => return self.send(&format!("/{command} {rest}").trim_end().to_owned()),
            _ if mod_commands().iter().any(|(name, _)| name.eq_ignore_ascii_case(&command)) => return self.send(format!("/{command} {rest}").trim_end()),
            _ if known.is_some() => Err(usage(&command)),
            _ => Err(format!("There is no command {command}. Type help.")),
        };
        match answer {
            Ok(text) => self.print(&text, Voice::Answer),
            Err(why) => self.print(&why, Voice::Wrong),
        }
        Effect::None
    }

    fn send(&mut self, line: &str) -> Effect {
        server_command(line).map_or_else(
            || {
                self.print("The line is too long.", Voice::Wrong);
                Effect::None
            },
            Effect::Send,
        )
    }

    pub fn draw(&mut self, u: &mut Ui<'_>, font: &Style, size: [f32; 2]) {
        if !self.open {
            return;
        }
        let style = font.align(HAlign::Left, VAlign::Center);
        let (row, pad) = (u.px(style.size * 1.35).max(1.), u.px(24.));
        let area = Rect::new(0., 0., size[0], (size[1] * 0.45).max(row * 3.));
        self.area = area;
        u.fill(area, BACKGROUND);
        u.fill(Rect::new(0., area.h - u.px(3.).max(1.), area.w, u.px(3.).max(1.)), EDGE);
        let input = Rect::new(pad, area.h - row - pad / 2., area.w - 2. * pad, row);
        self.line.draw_line(u, &style.color(TYPED_COLOR), input);
        let mut y = input.y - pad / 4.;
        u.push_clip(Rect::new(pad, 0., input.w, y));
        'lines: for (text, voice) in self.output.iter().rev().skip(self.scroll) {
            let style = style.color(match voice {
                Voice::Typed => TYPED_COLOR,
                Voice::Answer => ANSWER_COLOR,
                Voice::Wrong => WRONG_COLOR,
            });
            for part in d2r_ui::mods_panel::wrap_text_with_measure(text, input.w, |t| u.text_width(t, &style)).iter().rev() {
                y -= row;
                if y < 0. {
                    break 'lines;
                }
                u.text(part, &style, Rect::new(pad, y, input.w, row));
            }
        }
        u.pop_clip();
    }
}

const NOTHING: &str = "Nothing has this text in its name.";

fn usage(command: &str) -> String {
    HERE.iter().chain(SERVER).find(|c| c.0 == command).map_or(String::new(), |c| format!("Write: {} {}", c.0, c.1))
}

fn help(command: &str) -> String {
    let line = |c: &(&str, &str, &str)| format!("{} {}: {}", c.0, c.1, c.2).replace(" :", ":");
    if let Some(one) = HERE.iter().chain(SERVER).find(|c| c.0 == command.trim_start_matches('/')) {
        return line(one);
    }
    let of_mods = mod_commands().into_iter().map(|(name, help)| format!("{name}: {help}"));
    HERE.iter().chain(SERVER).map(line).chain(of_mods).collect::<Vec<_>>().join("\n")
}

fn listed(lines: impl Iterator<Item = String>, nothing: &str) -> String {
    let mut lines: Vec<String> = lines.collect();
    if lines.is_empty() {
        return nothing.into();
    }
    if lines.len() > LIST {
        let more = lines.len() - LIST;
        lines.truncate(LIST);
        lines.push(format!("and {more} more"));
    }
    lines.join("\n")
}

fn find<'a>(options: &'a Store, id: &str) -> Result<&'a Def, String> {
    options.defs().iter().find(|d| d.id.eq_ignore_ascii_case(id)).ok_or_else(|| format!("There is no option {id}. Type options."))
}

fn shown(value: &Value) -> String {
    match value {
        Value::Bool(on) => if *on { "on" } else { "off" }.into(),
        Value::String(text) => text.clone(),
        Value::Null => "not set".into(),
        other => other.to_string(),
    }
}

fn values(def: &Def) -> Vec<String> {
    match def.kind {
        Kind::Int { min, max } => vec![format!("{min} to {max}")],
        Kind::Bool | Kind::OptionalBool => vec!["on".into(), "off".into()],
        Kind::Word(words) => words.iter().map(|w| (*w).to_owned()).collect(),
        Kind::Text { max } => vec![format!("up to {max} letters")],
    }
}

fn read(def: &Def, text: &str) -> Result<Value, String> {
    let value = match def.kind {
        Kind::Int { min, max } => text.parse::<i64>().ok().filter(|v| (min..=max).contains(v)).map(Value::from),
        Kind::Bool | Kind::OptionalBool => match text {
            "on" | "true" | "1" => Some(true.into()),
            "off" | "false" | "0" => Some(false.into()),
            _ => None,
        },
        Kind::Word(words) => words.iter().find(|w| w.eq_ignore_ascii_case(text)).map(|w| Value::from(*w)),
        Kind::Text { max } => (text.chars().count() <= max).then(|| text.into()),
    };
    value.ok_or_else(|| format!("{} takes: {}", def.id, values(def).join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use d2r_ui::options::store::{MemBackend, extras};

    fn typed(console: &mut Console, facts: &Facts<'_>, line: &str) -> (Effect, Vec<String>) {
        console.key(ChatKey::Text(line.into()), facts);
        let before = console.output.len();
        let effect = console.key(ChatKey::Enter, facts);
        // The first new line repeats what was typed.
        (effect, console.output.iter().skip(before + 1).map(|(text, _)| text.clone()).collect())
    }

    #[test]
    fn commands_change_options_ask_the_server_and_say_what_is_wrong() {
        let options = Store::load(Box::new(MemBackend::default()), |_| None);
        let areas = |id: u16| [(1, "Rogue Encampment"), (40, "Lut Gholein")].into_iter().find(|a| a.0 == id).map(|a| a.1);
        let facts = Facts { options: &options, areas: &areas, game_id: Some("ABCD-EFGH".into()), ask_map: &|map| map != 0, may_cheat: false };
        let mut c = Console::default();
        c.toggle(&[]);
        assert!(c.is_open());
        assert_eq!(typed(&mut c, &facts, "set extras.backups 25").0, Effect::Set { id: extras::ids::BACKUPS, value: 25.into() });
        assert_eq!(typed(&mut c, &facts, "set extras.maps each").0, Effect::Set { id: extras::ids::MAPS, value: "each".into() });
        assert_eq!(typed(&mut c, &facts, "set extras.console off").0, Effect::Set { id: extras::ids::CONSOLE, value: false.into() });
        assert_eq!(typed(&mut c, &facts, "set extras.backups many"), (Effect::None, vec!["extras.backups takes: 0 to 500".into()]));
        assert_eq!(typed(&mut c, &facts, "get extras.maps").1, ["extras.maps = last (last, each, new)"]);
        assert_eq!(typed(&mut c, &facts, "get nothing").1, ["There is no option nothing. Type options."]);
        assert_eq!(typed(&mut c, &facts, "areas lut").1, ["40  Lut Gholein"]);
        assert_eq!(typed(&mut c, &facts, "id").1, ["ABCD-EFGH"]);
        assert_eq!(typed(&mut c, &facts, "rules").1, ["The mod changes no such rule."], "the plain profile changes nothing");
        assert_eq!(typed(&mut c, &facts, "Warp 40").0, Effect::Send(server_command("/warp 40").unwrap()));
        assert_eq!(typed(&mut c, &facts, "/killall").0, Effect::Send(server_command("/killall").unwrap()));
        assert_eq!(typed(&mut c, &facts, "say hello").0, Effect::Send(server_command("hello").unwrap()));
        assert_eq!(typed(&mut c, &facts, "seed").0, Effect::Send(server_command("/seed").unwrap()));
        assert_eq!(typed(&mut c, &facts, "seed 0").1, ["A map has a number from 1 to 4294967294."]);
        assert_eq!(typed(&mut c, &facts, "seed 77").0, Effect::Send(server_command("/newgame").unwrap()));
        for (command, ..) in SERVER {
            assert_eq!(typed(&mut c, &facts, command).0, Effect::Send(server_command(&format!("/{command}")).unwrap()));
        }
        assert_eq!(typed(&mut c, &facts, "fps").0, Effect::Client(ClientCommand::ToggleFps));
        assert_eq!(typed(&mut c, &facts, "wiki").0, Effect::Client(ClientCommand::Guide(crate::ui::esr_guide::Guide::World)));
        assert_eq!(typed(&mut c, &facts, "details").0, Effect::Client(ClientCommand::ToggleDetails));
        assert_eq!(typed(&mut c, &facts, "players 99").1, ["Write: players <1-8 or auto>"]);
        assert_eq!(typed(&mut c, &facts, "fly").1, ["There is no command fly. Type help."]);
        assert_eq!(typed(&mut c, &facts, "help warp").1, ["warp <area number>: goes to an area"]);
        assert_eq!(typed(&mut c, &facts, "zoom 2").1, ["Only in your own game, or when the host lets you cheat."]);
        let facts = Facts { may_cheat: true, ..facts };
        assert_eq!(typed(&mut c, &facts, "zoom 2").0, Effect::Debug(Order::Zoom(Some(2.))));
        assert_eq!(typed(&mut c, &facts, "help warp").1, ["warp <area number>: goes to an area"]);
        // The typed lines come back with the up key.
        c.key(ChatKey::Up, &facts);
        assert_eq!(c.line.open_text(), Some("help warp"));
        c.key(ChatKey::Escape, &facts);
        assert!(!c.is_open());
    }

    #[test]
    fn tab_completes_commands_options_and_values() {
        let options = Store::load(Box::new(MemBackend::default()), |_| None);
        let facts = Facts { options: &options, areas: &|_| None, game_id: None, ask_map: &|_| false, may_cheat: true };
        let mut c = Console::default();
        c.toggle(&[]);
        let mut tab = |text: &str| {
            c.line.open_with(text);
            c.complete(&facts);
            c.line.open_text().unwrap().to_owned()
        };
        assert_eq!(tab("wa"), "wa"); // warp and waypoints
        assert_eq!(tab("war"), "warp ");
        assert_eq!(tab("set extras.back"), "set extras.backups ");
        assert_eq!(tab("set extras.maps e"), "set extras.maps each ");
        assert_eq!(tab("xyz"), "xyz");
        assert_eq!(c.output.back().unwrap().0, "warp  waypoints");
    }

    #[test]
    fn answers_of_the_server_are_repeated_from_the_opening_on() {
        let line = |seq, text: &str| MessageLine { text: text.into(), color: 0, kind: crate::wire::chat_view::LineKind::Event, at_ms: 0, seq };
        let mut lines = vec![line(1, "before")];
        let mut c = Console::default();
        c.toggle(&lines);
        lines.push(line(2, "Cheats are on in this game."));
        c.hear(&lines);
        c.hear(&lines);
        let heard: Vec<_> = c.output.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(heard[1..], ["Cheats are on in this game."]);
    }
}

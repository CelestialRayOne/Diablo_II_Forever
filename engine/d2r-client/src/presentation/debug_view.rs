//! Debug tools of the view: a camera that leaves the hero, any zoom, any time of day, and the drawings of the server.
//! They show what the game hides, so they work only while the server lets this player cheat.
use std::sync::Mutex;
use std::time::Instant;

use d2_gs::d2r::DebugLines;
use d2r_ui::draw::Rect;
use d2r_ui::ui::Ui;

use crate::monster_view::GameplayView;
use crate::wire::commands::WireCommand;

/// Subtiles in a second, at zoom 1.
const SPEED: f32 = 45.;
/// The world is loaded only around the hero.
const FARTHEST: f32 = 80.;
const ZOOM: std::ops::RangeInclusive<f32> = 0.25..=6.;
/// Times of day in the order of the game.
pub const TIMES: [&str; 6] = ["sunrise", "morning", "day", "evening", "sunset", "night"];

const COLORS: [[f32; 4]; DebugLines::KINDS.len()] = [
    [0.95, 0.80, 0.25, 0.9],
    [0.55, 0.60, 0.65, 0.35],
    [0.90, 0.30, 0.45, 0.6],
    [0.35, 0.85, 0.95, 0.9],
    [0.55, 0.95, 0.45, 0.9],
    [1.00, 0.55, 0.15, 0.9],
];

/// How far the camera is from the hero, in subtiles. The world, the picks and the labels all use it.
static AWAY: Mutex<[f32; 2]> = Mutex::new([0.; 2]);

pub fn away() -> [f32; 2] {
    *AWAY.lock().unwrap_or_else(|e| e.into_inner())
}

fn put(away: [f32; 2]) {
    *AWAY.lock().unwrap_or_else(|e| e.into_inner()) = away.map(|v| v.clamp(-FARTHEST, FARTHEST));
}

/// Up the screen both coordinates of the ground fall. To the right the first grows and the second falls.
fn on_ground([right, down]: [f32; 2]) -> [f32; 2] {
    [right + down, down - right]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    /// The number pad moves the camera, zooms and stops the time.
    Keys(bool),
    /// `None`: as the game has it.
    Zoom(Option<f32>),
    Time(Option<usize>),
    /// To a place this far from the hero, in subtiles of the screen: right and down.
    Look([f32; 2]),
    /// Back to the hero, with the game's zoom and time.
    Reset,
}

impl Order {
    /// The order of a console line, or `None` when it is written in another way.
    pub fn parse(command: &str, rest: &str) -> Option<Self> {
        match (command, rest) {
            ("debugkeys", "on") => Some(Self::Keys(true)),
            ("debugkeys", "off") => Some(Self::Keys(false)),
            ("zoom", "off") => Some(Self::Zoom(None)),
            ("zoom", _) => rest.parse().ok().filter(|zoom| ZOOM.contains(zoom)).map(|zoom| Self::Zoom(Some(zoom))),
            ("camera", "") => Some(Self::Reset),
            ("camera", _) => {
                let (right, down) = rest.split_once(' ')?;
                Some(Self::Look([right.trim().parse().ok()?, down.trim().parse().ok()?])).filter(|_| rest.chars().all(|c| !c.is_alphabetic()))
            }
            ("time", "off") => Some(Self::Time(None)),
            ("time", _) => TIMES.iter().position(|time| *time == rest).map(|time| Self::Time(Some(time))),
            _ => None,
        }
    }
}

pub const KEYS: &str = "Number pad: 8 4 6 2 move the camera, 5 goes back to the hero, + and - zoom, * the next time of day, / stops the time or lets it run, . one frame.";

#[derive(Default)]
pub struct DebugView {
    keys: bool,
    /// Up, down, left, right.
    held: [bool; 4],
    time: Option<usize>,
    /// This player stopped the time of the game.
    stopped: bool,
    last: Option<Instant>,
}

impl DebugView {
    pub fn run(&mut self, order: Order) -> String {
        match order {
            Order::Keys(on) => {
                self.keys = on;
                self.held = [false; 4];
                if on { KEYS.into() } else { "The number pad has its own keys again.".into() }
            }
            Order::Zoom(zoom) => {
                hold_zoom(zoom);
                zoom.map_or("The camera zooms as the game does.".into(), |zoom| format!("Zoom {zoom:.2}."))
            }
            Order::Time(time) => {
                self.time = time;
                hold_time(time);
                time.map_or("The day goes on.".into(), |time| format!("It stays {}.", TIMES[time]))
            }
            Order::Look(to) => {
                put(on_ground(to));
                "The camera has left the hero.".into()
            }
            Order::Reset => {
                self.reset();
                "The camera is with the hero.".into()
            }
        }
    }

    pub fn reset(&mut self) {
        put([0.; 2]);
        hold_zoom(None);
        hold_time(None);
        *self = Self::default();
    }

    /// Moves the camera by the held keys. `allowed`: the server lets this player cheat.
    pub fn step(&mut self, allowed: bool, now: Instant) {
        if !allowed {
            if self.keys || self.time.is_some() || away() != [0.; 2] || zoom_held().is_some() {
                self.reset();
            }
            return;
        }
        let dt = self.last.replace(now).map_or(0., |last| (now - last).as_secs_f32().min(0.1));
        let [up, down, left, right] = self.held.map(|held| if held { 1. } else { 0. });
        let way = [right - left, down - up];
        if way != [0.; 2] {
            let far = SPEED * dt / zoom_held().unwrap_or(1.);
            let (at, step) = (away(), on_ground(way.map(|v| v * far)));
            put([at[0] + step[0], at[1] + step[1]]);
        }
    }

    /// A key of the number pad by its character. `None`: the key is not for the debug tools.
    pub fn key(&mut self, key: char, pressed: bool, repeat: bool) -> Option<Option<WireCommand>> {
        if !self.keys {
            return None;
        }
        let direction = "8246".find(key);
        if let Some(direction) = direction {
            self.held[direction] = pressed;
            return Some(None);
        }
        if !"5+-*/.".contains(key) {
            return None;
        }
        if !pressed || repeat && !"+-".contains(key) {
            return Some(None);
        }
        let mut send = None;
        match key {
            '5' => put([0.; 2]),
            '+' | '-' => {
                let factor = if key == '+' { 1.1 } else { 1. / 1.1 };
                hold_zoom(Some((zoom_held().unwrap_or(1.) * factor).clamp(*ZOOM.start(), *ZOOM.end())));
            }
            '*' => {
                let next = self.time.map_or(Some(0), |time| Some(time + 1).filter(|&time| time < TIMES.len()));
                self.run(Order::Time(next));
            }
            '/' => {
                self.stopped = !self.stopped;
                send = Some(if self.stopped { "/frames stop" } else { "/frames go" });
            }
            _ => {
                self.stopped = true;
                send = Some("/frames 1");
            }
        }
        Some(send.and_then(crate::wire::chat_input::server_command))
    }
}

#[cfg(feature = "world")]
use d2r_render::camera::zoom::viewer::{held as zoom_held, hold as hold_zoom};
#[cfg(not(feature = "world"))]
fn hold_zoom(_: Option<f32>) {}
#[cfg(not(feature = "world"))]
fn zoom_held() -> Option<f32> {
    None
}

fn hold_time(time: Option<usize>) {
    #[cfg(feature = "world")]
    d2r_map::environment::hold_time(time.map(|time| d2r_map::environment::TimeOfDay::ALL[time]));
    #[cfg(not(feature = "world"))]
    let _ = time;
}

/// The points of a line on the screen, `gap` pixels apart, that lie inside `size`.
fn dots(from: [f32; 2], to: [f32; 2], gap: f32, size: [f32; 2]) -> impl Iterator<Item = [f32; 2]> {
    let count = ((to[0] - from[0]).hypot(to[1] - from[1]) / gap).ceil().clamp(1., 2000.) as usize;
    let at = move |i: usize| [0, 1].map(|axis| from[axis] + (to[axis] - from[axis]) * i as f32 / count as f32);
    (0..=count).map(at).filter(move |p| p[0] >= 0. && p[1] >= 0. && p[0] < size[0] && p[1] < size[1])
}

/// Draws what the server sent on the ground plane of the hero.
pub fn draw<'a>(u: &mut Ui<'_>, all: impl Iterator<Item = &'a DebugLines>, view: &GameplayView) {
    /// So many dots draw in a moment.
    const MOST: usize = 40_000;
    let (width, mut drawn) = (u.px(3.).max(1.), 0);
    for kind in all {
        let Some(&color) = COLORS.get(usize::from(kind.kind)) else { continue };
        let on_screen = |x: i8, y: i8| view.project([f32::from(kind.at[0]) + f32::from(x) / 2., f32::from(kind.at[1]) + f32::from(y) / 2.], 0.);
        for &[x0, y0, x1, y1] in &kind.lines {
            let (Some(from), Some(to)) = (on_screen(x0, y0), on_screen(x1, y1)) else { continue };
            for [x, y] in dots(from, to, 2.5 * width, view.size) {
                u.fill(Rect::new(x - width / 2., y - width / 2., width, width), color);
                drawn += 1;
            }
            if drawn > MOST {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// One test, because the camera is the same for the whole program.
    #[test]
    fn the_keys_move_the_view_only_while_the_server_allows_it() {
        let mut view = DebugView::default();
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        view.step(true, start);
        assert_eq!(view.key('8', true, false), None, "the keys are off");
        assert_eq!(view.run(Order::parse("debugkeys", "on").unwrap()), KEYS);
        assert_eq!(view.key('8', true, false), Some(None));
        view.step(true, after(100));
        let up = away();
        assert!(up[0] < 0. && up[0] == up[1], "{up:?}");
        view.key('8', false, false);
        view.key('6', true, false);
        view.step(true, after(200));
        assert!(away()[0] > up[0] && away()[1] < up[1]);
        for i in 0..100 {
            view.step(true, after(300 + 100 * i));
        }
        assert!(away().iter().all(|v| v.abs() <= FARTHEST));
        // The time of the game belongs to the server.
        let sent = |command: &str| Some(crate::wire::chat_input::server_command(command));
        assert_eq!(view.key('/', true, false), sent("/frames stop"));
        assert_eq!(view.key('.', true, false), sent("/frames 1"));
        assert_eq!(view.key('/', true, false), sent("/frames go"));
        assert_eq!(view.key('/', true, true), Some(None), "a held key counts once");
        view.key('*', true, false);
        assert_eq!(view.time, Some(0));
        view.run(Order::parse("camera", "10 -5").unwrap());
        assert_eq!(away(), [5., -15.]);
        view.step(false, after(20_000));
        assert_eq!((away(), view.keys, view.time), ([0.; 2], false, None));
        assert_eq!(Order::parse("zoom", "0.5"), Some(Order::Zoom(Some(0.5))));
        for wrong in [("zoom", "9"), ("zoom", ""), ("time", "tea"), ("debugkeys", ""), ("camera", "up"), ("camera", "nan inf")] {
            assert_eq!(Order::parse(wrong.0, wrong.1), None, "{wrong:?}");
        }
    }

    #[test]
    fn a_line_is_dots_inside_the_screen() {
        let all: Vec<_> = dots([-10., 5.], [10., 5.], 5., [100., 100.]).collect();
        assert_eq!(all, [[0., 5.], [5., 5.], [10., 5.]]);
        assert_eq!(COLORS.len(), DebugLines::KINDS.len());
    }
}

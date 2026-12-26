//! Playing with a gamepad: turns a [`GamepadFrame`] into what the hand on a mouse would do. The left stick walks, the
//! right stick points, and an attack aims at the nearest monster that way. In a menu or a panel both sticks and the D-pad
//! move the cursor. The window carries the steps out through its own mouse and key paths, so every rule of theirs holds.

use std::time::Instant;

use d2r_ui::bindings::{PadAction, PadBindings, PadContext};

use super::gamepad::{GamepadFrame, GamepadLayer, PadState};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Cursor([f32; 2]),
    Left(bool),
    Right(bool),
    /// Force Move down or up.
    Walk(bool),
    Wheel(f32),
    /// What Escape does.
    Back,
    Command(PadAction),
}

/// What the gamepad's hand sees, in output pixels.
#[derive(Clone, Debug, Default)]
pub struct Sight {
    pub size: [f32; 2],
    pub cursor: [f32; 2],
    /// Where the hero stands. None: no game to walk in.
    pub hero: Option<[f32; 2]>,
    pub monsters: Vec<[f32; 2]>,
    /// Objects, townsfolk and items on the ground.
    pub things: Vec<[f32; 2]>,
}

/// Parts of the screen height.
const WALK_POINT: f32 = 0.2;
const REACH: f32 = 0.55;
const THING_REACH: f32 = 0.4;
/// Of the height in a second at full travel.
const CURSOR_SPEED: f32 = 0.9;
const CURSOR_STEP: f32 = 0.045;

#[derive(Debug, Default)]
pub struct PadPlay {
    walking: bool,
    left: bool,
    right: bool,
    /// The left button comes up on the next frame.
    click: bool,
    right_click: bool,
    /// The way the hero faces.
    way: [f32; 2],
}

/// The gamepad of one window: the device, opened with the first frame, and its hand.
#[derive(Default)]
pub struct Pad {
    pub layer: Option<GamepadLayer>,
    failed: bool,
    last: Option<Instant>,
    pub play: PadPlay,
}

impl Pad {
    /// Reads the device: the frame and the seconds since the last one.
    pub fn poll(&mut self, menu: bool, bindings: &PadBindings) -> (GamepadFrame, f32) {
        let now = Instant::now();
        let dt = self.last.replace(now).map_or(0., |last| (now - last).as_secs_f32().min(0.1));
        if self.layer.is_none() && !self.failed {
            match GamepadLayer::live() {
                Ok(layer) => self.layer = Some(layer),
                Err(err) => {
                    self.failed = true;
                    eprintln!("d2r-client: gamepad unavailable: {err}");
                }
            }
        }
        let Some(layer) = self.layer.as_mut() else { return (GamepadFrame::default(), dt) };
        layer.set_context(if menu { PadContext::Menu } else { PadContext::Game });
        (layer.poll(d2_mod::global_hooks(), bindings, dt), dt)
    }
}

fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

/// The nearest point within `reach` of `from`. A point the hero faces counts as half as far.
fn nearest(points: &[[f32; 2]], from: [f32; 2], way: [f32; 2], reach: f32) -> Option<[f32; 2]> {
    let weight = |p: &[f32; 2]| {
        let to = [p[0] - from[0], p[1] - from[1]];
        let far = length(to);
        let ahead = to[0] * way[0] + to[1] * way[1] > far * 0.5;
        (far <= reach).then_some(if ahead { far / 2. } else { far })
    };
    points.iter().filter_map(|p| Some((weight(p)?, *p))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, p)| p)
}

impl PadPlay {
    /// Nothing is held that has to come up.
    pub fn idle(&self) -> bool {
        !(self.walking || self.left || self.right || self.click || self.right_click)
    }

    pub fn steps(&mut self, frame: &GamepadFrame, menu: bool, sight: &Sight, dt: f32) -> Vec<Step> {
        let mut out = Vec::new();
        if std::mem::take(&mut self.click) {
            out.push(Step::Left(false));
        }
        if std::mem::take(&mut self.right_click) {
            out.push(Step::Right(false));
        }
        let state = if frame.consumed { PadState::default() } else { frame.state };
        match sight.hero.filter(|_| !menu) {
            Some(hero) => self.play(frame, &state, hero, sight, dt, &mut out),
            None => self.point(frame, &state, sight, dt, &mut out),
        }
        out
    }

    fn release(&mut self, out: &mut Vec<Step>) {
        for (held, step) in [(&mut self.walking, Step::Walk(false)), (&mut self.left, Step::Left(false)), (&mut self.right, Step::Right(false))] {
            if std::mem::take(held) {
                out.push(step);
            }
        }
    }

    fn play(&mut self, frame: &GamepadFrame, state: &PadState, hero: [f32; 2], sight: &Sight, dt: f32, out: &mut Vec<Step>) {
        let h = sight.size[1];
        for action in &frame.released {
            match action {
                PadAction::PrimaryAttack if std::mem::take(&mut self.left) => out.push(Step::Left(false)),
                PadAction::SecondaryAttack if std::mem::take(&mut self.right) => out.push(Step::Right(false)),
                _ => {}
            }
        }
        let left = [state.left_x, state.left_y];
        let right = [state.right_x, state.right_y];
        for stick in [left, right] {
            if length(stick) > 0. {
                self.way = [stick[0] / length(stick), stick[1] / length(stick)];
            }
        }
        let attacks = [PadAction::PrimaryAttack, PadAction::SecondaryAttack].map(|a| frame.pressed.contains(&a));
        let walks = length(left) > 0. && !(self.left || self.right || attacks.contains(&true));
        // The button goes up before the hero walks on, and the walk ends before it attacks.
        if self.walking && !walks {
            self.walking = false;
            out.push(Step::Walk(false));
        }
        let ahead = [hero[0] + self.way[0] * WALK_POINT * h, hero[1] + self.way[1] * WALK_POINT * h];
        if self.left || self.right || attacks.contains(&true) {
            // With the right stick the player aims alone.
            let aim = if length(right) > 0. { None } else { nearest(&sight.monsters, hero, self.way, REACH * h) };
            let point = match aim {
                Some(monster) => monster,
                None if length(right) > 0. => [hero[0] + right[0] * REACH * h, hero[1] + right[1] * REACH * h],
                None => ahead,
            };
            out.push(Step::Cursor(point));
            if attacks[0] && !self.left {
                self.left = true;
                out.push(Step::Left(true));
            }
            if attacks[1] && !self.right {
                self.right = true;
                out.push(Step::Right(true));
            }
        } else if walks {
            out.push(Step::Cursor(ahead));
            if !self.walking {
                self.walking = true;
                out.push(Step::Walk(true));
            }
        } else if length(right) > 0. {
            out.push(moved(sight, right, dt));
        }
        for &action in &frame.pressed {
            match action {
                PadAction::PrimaryAttack | PadAction::SecondaryAttack => {}
                PadAction::Interact => {
                    if let Some(thing) = nearest(&sight.things, hero, self.way, THING_REACH * h) {
                        self.click = true;
                        out.extend([Step::Cursor(thing), Step::Left(true)]);
                    }
                }
                PadAction::GameMenu => out.push(Step::Back),
                action => out.push(Step::Command(action)),
            }
        }
    }

    fn point(&mut self, frame: &GamepadFrame, state: &PadState, sight: &Sight, dt: f32, out: &mut Vec<Step>) {
        self.release(out);
        let stick = [state.left_x + state.right_x, state.left_y + state.right_y];
        if length(stick) > 0. {
            out.push(moved(sight, stick, dt));
        }
        for &action in &frame.menu {
            let step = CURSOR_STEP / CURSOR_SPEED;
            match action {
                PadAction::MenuUp => out.push(moved(sight, [0., -1.], step)),
                PadAction::MenuDown => out.push(moved(sight, [0., 1.], step)),
                PadAction::MenuLeft => out.push(moved(sight, [-1., 0.], step)),
                PadAction::MenuRight => out.push(moved(sight, [1., 0.], step)),
                PadAction::Confirm => {
                    self.click = true;
                    out.push(Step::Left(true));
                }
                PadAction::Use => {
                    self.right_click = true;
                    out.push(Step::Right(true));
                }
                PadAction::Cancel => out.push(Step::Back),
                PadAction::TabPrev => out.push(Step::Wheel(1.)),
                PadAction::TabNext => out.push(Step::Wheel(-1.)),
                _ => {}
            }
        }
    }
}

/// The cursor after `dt` seconds of this travel. A cursor outside the window starts in the middle.
fn moved(sight: &Sight, way: [f32; 2], dt: f32) -> Step {
    let [w, h] = sight.size;
    let from = if sight.cursor[0] < 0. || sight.cursor[1] < 0. { [w / 2., h / 2.] } else { sight.cursor };
    let far = CURSOR_SPEED * h * dt;
    Step::Cursor([(from[0] + way[0] * far).clamp(0., w - 1.), (from[1] + way[1] * far).clamp(0., h - 1.)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sight() -> Sight {
        Sight { size: [1600., 1000.], cursor: [800., 400.], hero: Some([800., 500.]), monsters: vec![[700., 500.], [1000., 500.]], things: vec![[800., 300.]] }
    }

    fn frame(state: PadState, pressed: &[PadAction], released: &[PadAction]) -> GamepadFrame {
        GamepadFrame { state, connected: true, pressed: pressed.to_vec(), released: released.to_vec(), ..Default::default() }
    }

    #[test]
    fn the_left_stick_walks_and_an_attack_aims_at_the_monster_ahead() {
        let mut pad = PadPlay::default();
        let right = PadState { left_x: 1., ..Default::default() };
        assert_eq!(pad.steps(&frame(right, &[], &[]), false, &sight(), 0.02), [Step::Cursor([1000., 500.]), Step::Walk(true)]);
        assert_eq!(pad.steps(&frame(right, &[], &[]), false, &sight(), 0.02), [Step::Cursor([1000., 500.])], "the key stays down");
        let attack = pad.steps(&frame(right, &[PadAction::PrimaryAttack], &[]), false, &sight(), 0.02);
        assert_eq!(attack, [Step::Walk(false), Step::Cursor([1000., 500.]), Step::Left(true)], "the farther monster is the one ahead");
        let rest = PadState::default();
        assert_eq!(pad.steps(&frame(rest, &[], &[PadAction::PrimaryAttack]), false, &sight(), 0.02), [Step::Left(false)]);
        // Nobody near: the attack goes the way the hero faces.
        let empty = Sight { monsters: Vec::new(), ..sight() };
        assert_eq!(pad.steps(&frame(rest, &[PadAction::SecondaryAttack], &[]), false, &empty, 0.02), [Step::Cursor([1000., 500.]), Step::Right(true)]);
        // A panel opens meanwhile: no button stays down.
        assert_eq!(pad.steps(&frame(rest, &[], &[]), true, &sight(), 0.02), [Step::Right(false)]);
    }

    #[test]
    fn interact_clicks_the_nearest_thing_once() {
        let mut pad = PadPlay::default();
        let rest = PadState::default();
        assert_eq!(pad.steps(&frame(rest, &[PadAction::Interact], &[]), false, &sight(), 0.02), [Step::Cursor([800., 300.]), Step::Left(true)]);
        assert_eq!(pad.steps(&frame(rest, &[], &[]), false, &sight(), 0.02), [Step::Left(false)]);
        assert_eq!(pad.steps(&frame(rest, &[PadAction::Belt2, PadAction::GameMenu], &[]), false, &sight(), 0.02), [Step::Command(PadAction::Belt2), Step::Back]);
    }

    #[test]
    fn in_a_menu_the_cursor_moves_and_clicks() {
        let mut pad = PadPlay::default();
        let mut menu = frame(PadState { left_y: 1., ..Default::default() }, &[], &[]);
        assert_eq!(pad.steps(&menu, true, &sight(), 0.1), [Step::Cursor([800., 490.])]);
        menu.state = PadState::default();
        menu.menu = vec![PadAction::MenuRight, PadAction::Confirm];
        assert_eq!(pad.steps(&menu, true, &sight(), 0.1), [Step::Cursor([845., 400.]), Step::Left(true)]);
        menu.menu = vec![PadAction::Cancel];
        assert_eq!(pad.steps(&menu, true, &sight(), 0.1), [Step::Left(false), Step::Back]);
    }
}

//! The keys of ESR's plugins: their rows in Controls, Mods, and what a press asks for.

use std::time::{Duration, Instant};

use d2_mod::data_patch::KeybindDecl;
use d2_tables::settings::GameSettings;

/// The package whose Controls rows they join.
pub const PACKAGE: &str = "esr";
const TRANSFER: &str = "transfer-to-stash";
const TRANSMUTE: &str = "transmute-cube";

/// The rows of the plugins that are on. ESR gives them no default key.
pub fn rows(settings: &GameSettings) -> Vec<KeybindDecl> {
    [
        (settings.plugin("transfer-to-stash", "transfer_to_stash").is_some(), TRANSFER, "Transfer to Stash"),
        (settings.plugin("transmute-hotkey", "").is_some(), TRANSMUTE, "Transmute Horadric Cube"),
    ]
    .into_iter()
    .filter(|&(on, ..)| on)
    .map(|(_, id, label)| KeybindDecl { id: id.into(), label: label.into(), default: None, secondary_default: None })
    .collect()
}

/// The first transmute comes with the press, the next after `delay`, then one every `interval`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pace {
    delay: Duration,
    interval: Duration,
}

impl Pace {
    fn read(settings: &GameSettings) -> Option<Self> {
        let ms = |key, usual: i64| {
            let value = settings.plugin_int("transmute-hotkey", "", key).unwrap_or(usual);
            Duration::from_millis(value.clamp(50, 60_000) as u64)
        };
        settings.plugin("transmute-hotkey", "")?;
        Some(Self { delay: ms("repeat_delay_ms", 350), interval: ms("repeat_interval_ms", 200) })
    }
}

#[derive(Default)]
pub struct EsrKeys {
    transfer: bool,
    transmute: bool,
    /// When the held transmute key fires again.
    again: Option<Instant>,
}

impl EsrKeys {
    /// A key event happened. `was` and `is` tell whether a row's key is down before and after it.
    pub fn event(&mut self, was: [bool; 2], is: [bool; 2]) {
        self.transfer |= is[0] && !was[0];
        self.transmute |= is[1] && !was[1];
    }

    pub fn held(keys: &crate::ui::mod_keys::ModKeys) -> [bool; 2] {
        [TRANSFER, TRANSMUTE].map(|id| keys.is_held(PACKAGE, id))
    }

    /// A press of Transfer to Stash since the last frame.
    pub fn take_transfer(&mut self) -> bool {
        std::mem::take(&mut self.transfer)
    }

    /// Whether the cube transmutes in this frame.
    pub fn transmute(&mut self, settings: &GameSettings, held: bool, now: Instant) -> bool {
        let pressed = std::mem::take(&mut self.transmute);
        let Some(pace) = Pace::read(settings) else { return false };
        if pressed {
            self.again = held.then_some(now + pace.delay);
            return true;
        }
        if !held {
            self.again = None;
        }
        let due = self.again.is_some_and(|at| now >= at);
        if due {
            self.again = Some(now + pace.interval);
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_transmute_key_repeats_after_its_delay_until_it_is_released() {
        let file = "enabled = true\nrepeat_delay_ms = 500\nrepeat_interval_ms = 50\n";
        let settings = |text: &str| GameSettings::parse([("transmute-hotkey".to_owned(), text.to_owned())].into()).unwrap().0;
        let off = settings("enabled = false\n");
        let settings = settings(file);
        assert_eq!(rows(&settings).iter().map(|row| row.id.as_str()).collect::<Vec<_>>(), [TRANSMUTE]);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut keys = EsrKeys::default();
        assert!(!keys.transmute(&settings, false, at(0)));
        keys.event([false; 2], [false, true]);
        let fired = |keys: &mut EsrKeys, held, ms: &[u64]| ms.iter().map(|&ms| keys.transmute(&settings, held, at(ms))).collect::<Vec<_>>();
        assert_eq!(fired(&mut keys, true, &[0, 1, 499, 500, 540, 550]), [true, false, false, true, false, true]);
        assert_eq!(fired(&mut keys, false, &[700, 800]), [false, false]);
        // A tap between two frames still counts once.
        keys.event([false; 2], [false, true]);
        assert_eq!(fired(&mut keys, false, &[900, 2_000]), [true, false]);

        keys.event([false; 2], [false, true]);
        assert!(rows(&off).is_empty() && !keys.transmute(&off, true, at(3_000)));
    }
}

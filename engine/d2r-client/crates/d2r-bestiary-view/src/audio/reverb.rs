//! The Audio page option "Disable Reverb" (sound side; the panel row and its store belong to ui).
//!
//! Installed reverb settings
//! - `data/global/ui/layouts/soundoptionspanelhd.json`: `Row Verb Disable`, a ToggleButtonWidget `VerbDisable` with
//!   `onClickMessage` `OptionsPanelMessage:VerbDisable`, label `@OptionsMenuDisableReverb` "Disable Reverb", tooltip
//!   `@SoundOptionsMenuDisableReverbTooltip` "Enable this to mute environmental reflections." The widget has a disabled
//!   frame (`untoggledDisabledFrame` 2).
//! - The game's `Settings.json` key "Verb Disable": 0 = not toggled = reverb plays (the test host has 0), 1 = toggled =
//!   environmental reflections muted. Polarity from the label and the tooltip: on means no reverb.
//! - Reverb itself: `soundchannels.json` has a `reverb` node on `sfx/eax` and on `vo/eax` (no parameters; the channel
//!   reader special-cases these two). Every gameplay sfx channel except `sfx/cursor-ui_*`, `sfx/player-intro-selection_*`
//!   and the `sfx` root sits under `sfx/eax`; every voice channel under `vo/eax`. Music, cinematics, UI cursor and
//!   intro-selection sounds have no reverb node in their chain. The parameters come from soundenviron.txt `SFX EAX *` /
//!   `VOX EAX *` of the current sound environment ([`d2r_audio::tables::eax_reverb`]), rebuilt on every
//!   environment change and queued to the audio thread.
//!
//! - Parameter meaning (public EAX 2.0 SDK `eax.h`, HYPOTHESIS for D2R parity): the descriptor fields are the EAX 2.0
//!   listener properties Environment (preset 0..25), Room / RoomHF (mB), DecayTime (s), DecayHFRatio, Reflections (mB),
//!   ReflectionsDelay (s), Reverb (mB), ReverbDelay (s); see [`d2r_audio::tables::EAX2_RANGES`]. soundenviron.txt
//!   row 72 `ESOUNDENVIRON_DISABLE_REVERB` sets Room, Reflect and Reverb to -10000 (the EAX floor) for SFX and VOX.
//!
//! With the option on the game takes that row's values in place of the area's (game exe 0x1401ffd0a), and so do we
//! ([`rooms`]); the echoes are [`d2r_audio::reverb`].
use d2r_audio::reverb::Room;
use d2r_audio::tables::{eax_reverb, Tsv};
use std::sync::atomic::{AtomicU8, Ordering};

/// 255: not set (the start switch decides); 0: reverb on; 1: Disable Reverb on.
static LIVE: AtomicU8 = AtomicU8::new(255);

/// Set "Disable Reverb" (true = toggled = Settings.json "Verb Disable" 1). Any thread; the next sound tick applies it.
pub fn set_reverb_disabled(disabled: bool) {
    LIVE.store(disabled as u8, Ordering::Relaxed);
}

/// The rooms of the `sfx/eax` and the `vo/eax` channel in the sound environment `env`.
pub fn rooms(envs: &Tsv, env: i64, disabled: bool) -> Result<[(&'static str, Room); 2], String> {
    let off = || envs.rows.iter().find(|r| envs.get(r, "Handle") == "ESOUNDENVIRON_DISABLE_REVERB").map(|r| envs.int(r, "Index"));
    let (sfx, vox) = eax_reverb(envs, if disabled { off().ok_or("no environment without reverb")? } else { env })?;
    Ok([("sfx/eax", Room::new(&sfx)), ("vo/eax", Room::new(&vox))])
}

/// "Disable Reverb" now: the set value, else `D2R_AUDIO_VERB_DISABLE` (1 / 0, on / off, true / false), else off (HOST
/// POLICY: the test host's 0; the fresh-install default is UNRESOLVED).
pub fn reverb_disabled() -> bool {
    match LIVE.load(Ordering::Relaxed) {
        255 => std::env::var("D2R_AUDIO_VERB_DISABLE").ok().and_then(|v| parse_switch(&v)).unwrap_or(false),
        v => v == 1,
    }
}

/// `1` / `0`, `on` / `off`, `true` / `false` (any case).
pub fn parse_switch(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Format a descriptor as ` [EAX2 <preset>, wet silent, outside EAX2 range: ...]` using public EAX 2.0 meanings.
fn flags(d: &d2r_audio::tables::EaxReverb) -> String {
    let mut f = vec![format!("EAX2 {}", d2r_audio::tables::eax2_environment_name(d.environ).unwrap_or("?"))];
    if d.wet_silent() {
        f.push("wet silent (room -10000 mB)".into());
    }
    let o = d.out_of_range();
    if !o.is_empty() {
        f.push(format!("outside EAX2 range: {}", o.join(", ")));
    }
    format!(" [{}]", f.join("; "))
}

/// One console line for a sound environment: the game's (SFX, VOX) reverb descriptors.
pub fn describe(envs: &d2r_audio::tables::Tsv, env: i64) -> String {
    match d2r_audio::tables::eax_reverb(envs, env) {
        Ok((sfx, vox)) => format!(
            "906 sound verb SoundEnv {env}: reverb SFX {sfx:?}{} VOX {vox:?}{}; Disable Reverb {}",
            flags(&sfx),
            flags(&vox),
            if reverb_disabled() { "on" } else { "off" },
        ),
        Err(e) => format!("906 sound verb SoundEnv {env}: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verb_switch_words_and_state() {
        assert_eq!(parse_switch("1"), Some(true));
        assert_eq!(parse_switch(" Off "), Some(false));
        assert_eq!(parse_switch("maybe"), None);
        set_reverb_disabled(true);
        assert!(reverb_disabled());
        set_reverb_disabled(false);
        assert!(!reverb_disabled());
    }

    #[test]
    fn the_option_takes_the_environment_without_reverb() {
        let head: Vec<String> = ["SFX", "VOX"].iter().flat_map(|p| d2r_audio::tables::EAX_COLUMNS.map(|c| format!("{p} EAX {c}"))).collect();
        let row = |name: &str, index: i64, room: i64| format!("{name}\t{index}{}\n", format!("\t0\t{room}\t0\t1000\t500\t0\t10\t0\t10").repeat(2));
        let table = format!("Handle\tIndex\t{}\n{}{}", head.join("\t"), row("CAVE", 5, -500), row("ESOUNDENVIRON_DISABLE_REVERB", 72, -10000));
        let envs = Tsv::parse(table.as_bytes());
        let level = |off| rooms(&envs, 5, off).unwrap().map(|(channel, r)| (channel, r.late_gain > 0.5));
        assert_eq!(level(false), [("sfx/eax", true), ("vo/eax", true)]);
        assert_eq!(level(true), [("sfx/eax", false), ("vo/eax", false)]);
    }
}

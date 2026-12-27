//! Connected one-shot overlay seam. The client owns packet custody and assignment identity.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPose {
    pub at: [f32; 3],
    pub forward: [f32; 3],
    /// The owner's classic overlay height column (set by the host's `overlay_pose`; overlay.txt height rule,
    /// `classfx::barbarian_warcries`).
    #[cfg(feature = "map-particles")]
    pub unit: crate::classfx::barbarian_warcries::OverlayHeight,
}

impl OverlayPose {
    pub fn new(at: [f32; 3], yaw: f32, external: bool) -> Option<Self> {
        (at.into_iter().all(f32::is_finite) && yaw.is_finite()).then(|| {
            let (sin, cos) = yaw.sin_cos();
            Self {
                at,
                forward: if external { [cos, 0., sin] } else { [sin, 0., cos] },
                #[cfg(feature = "map-particles")]
                unit: Default::default(),
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StagedOverlayOwner {
    /// The caller checks its exact session assignment before requesting this pose.
    Local(u32),
    Other { id: u32, generation: u32 },
    Monster { id: u32, spawn: u32 },
}

pub trait StagedOverlays {
    fn overlay_pose(&self, owner: StagedOverlayOwner) -> Option<OverlayPose>;
    fn overlay_ready(&self, row: u16) -> bool;
    fn overlay_playing(&self, serial: u64) -> bool;
    fn start_overlay(&mut self, row: u16, pose: OverlayPose) -> Option<u64>;
    /// aura-turn 1212: start a held overlay of a states.txt `aura` state (`aura`: its owner and state), which then
    /// takes the owner's classic aura turn (`map_particles::aura_turn`). Default: an ordinary start.
    fn start_aura_overlay(&mut self, row: u16, pose: OverlayPose, aura: Option<(StagedOverlayOwner, u16)>) -> Option<u64> {
        let _ = aura;
        self.start_overlay(row, pose)
    }
    fn follow_overlay(&mut self, serial: u64, pose: OverlayPose);
    fn cut_overlay(&mut self, serial: u64);
}

pub type OverlayUpdate<'a> = dyn FnMut(&mut dyn StagedOverlays) + 'a;

/// The original installed HD definition of a verified one-shot row. The host resolves the program and clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverlayAsset {
    pub id: u16,
    pub name: &'static str,
    pub definition: &'static str,
}

/// Synthetic `OtherPlayer::id` high bit for live `dopplezon` monsters drawn
/// through `Others` so they wear their owner's exact equipped armor/helm/weapons while never colliding with
/// real player GUIDs.
pub const DECOY_OTHER_ID_BIT: u32 = 0x8000_0000;

/// Synthetic overlay ID for the installed `redemption` missile
/// (`data/hd/missiles/redemption_ghost.json` -> `T_FX_RedemptionGhost_Missile.particles`, `Range` 18 frames)
/// triggered on corpses when `S2C 0xA7/0xA8` sets `states.txt` 99 (`redeemed`).
pub const REDEEMED_GHOST_ID: u16 = 0xFE01;

/// ord25 (P6 Open Wounds `states.txt` 62, `cltactivefunc 85`): synthetic held overlay ID for the installed `blood1`
/// missile (`data/hd/missiles/blood_small_01.json` -> `vfx_BloodSmall.particles`) bleeding on units with state 62.
pub const OPEN_WOUNDS_BLOOD_ID: u16 = 0xFE02;

/// `overlay.txt` `*ID` 182 (`horadric_light`,
/// `data/hd/overlays/object/horadric_light.json` -> `FX_Horadric_Light.particles`). Classic 1.14d sends `0x2C` event 2
/// (`cursor_level_up`) + `0x1D` stat 12 (`LEVEL`) with no `0x11` overlay packet; off switch `D2R_LEVELUP_FX=0`.
pub const HORADRIC_LIGHT_ID: u16 = 182;

/// `overlay.txt` `*ID` 45 (`teleport`,
/// `data/hd/overlays/sorceress/teleport.json` -> `TeleportOverlay.particles`).
pub const TELEPORT_OVERLAY_ID: u16 = 45;

/// Retained live IDs with the installed HD definition and single authored particle program verified.
pub const OVERLAY_ASSETS: [OverlayAsset; 68] = [
    OverlayAsset { id: 42, name: "frozenarmor_hit", definition: "data/hd/overlays/sorceress/frozenarmor_hit.json" },
    // Overlay.txt *ID 1 `lightning` (Static Field, Thunder Storm, Nova, Chain Lightning, Charged Bolt, Lightning).
    OverlayAsset { id: 1, name: "lightning", definition: "data/hd/overlays/common/lightning.json" },
    // Overlay.txt *ID 43 `shiverarmor_hit` (Shiver Armor `cltoverlaya`).
    OverlayAsset { id: 43, name: "shiverarmor_hit", definition: "data/hd/overlays/sorceress/shiverarmor_hit.json" },
    // Overlay.txt *ID 44 `chillarmor_hit` (Chilling Armor `cltoverlaya`).
    OverlayAsset { id: 44, name: "chillarmor_hit", definition: "data/hd/overlays/sorceress/chillarmor_hit.json" },
    // Overlay.txt *ID 26 `healing` (S2C 0x11).
    OverlayAsset { id: 26, name: "healing", definition: "data/hd/overlays/common/healing.json" },
    // Overlay.txt *ID 45 `teleport`.
    OverlayAsset { id: TELEPORT_OVERLAY_ID, name: "teleport", definition: "data/hd/overlays/sorceress/teleport.json" },
    // States.txt `holywindcold` (44) castoverlay (*ID 36).
    OverlayAsset { id: 36, name: "ice_explode", definition: "data/hd/overlays/common/ice_explode.json" },
    // States.txt `innersight` castoverlay (*ID 47) and Slow Missiles `cast_slowmissiles` (*ID 49).
    OverlayAsset { id: 47, name: "cast_innersight", definition: "data/hd/overlays/amazon/cast_innersight.json" },
    OverlayAsset { id: 49, name: "cast_slowmissiles", definition: "data/hd/overlays/amazon/cast_slowmissiles.json" },
    // move (Combat proc hit bursts: Critical Strike / Deadly Strike / Crushing Blow, S2C 0x11 *ID 54..56).
    OverlayAsset { id: 54, name: "doubledamage1", definition: "data/hd/overlays/common/doubledamage_1.json" },
    OverlayAsset { id: 55, name: "doubledamage2", definition: "data/hd/overlays/common/doubledamage_2.json" },
    OverlayAsset { id: 56, name: "doubledamage3", definition: "data/hd/overlays/common/doubledamage_3.json" },
    // States.txt castoverlay (overlay.txt *ID 69).
    OverlayAsset { id: 69, name: "curse_hit", definition: "data/hd/overlays/common/curse_hit.json" },
    OverlayAsset { id: 81, name: "fire_hit", definition: "data/hd/overlays/common/fire_hit.json" },
    OverlayAsset { id: 87, name: "energyshieldhit0", definition: "data/hd/overlays/sorceress/energyshieldhit_0.json" },
    OverlayAsset { id: 88, name: "energyshieldhit1", definition: "data/hd/overlays/sorceress/energyshieldhit_1.json" },
    OverlayAsset { id: 89, name: "energyshieldhit2", definition: "data/hd/overlays/sorceress/energyshieldhit_2.json" },
    OverlayAsset { id: 90, name: "energyshieldhit3", definition: "data/hd/overlays/sorceress/energyshieldhit_3.json" },
    OverlayAsset { id: 91, name: "energyshieldhit4", definition: "data/hd/overlays/sorceress/energyshieldhit_4.json" },
    OverlayAsset { id: 92, name: "energyshieldhit5", definition: "data/hd/overlays/sorceress/energyshieldhit_5.json" },
    OverlayAsset { id: 93, name: "energyshieldhit6", definition: "data/hd/overlays/sorceress/energyshieldhit_6.json" },
    OverlayAsset { id: 94, name: "energyshieldhit7", definition: "data/hd/overlays/sorceress/energyshieldhit_7.json" },
    // States.txt `thunderstorm` (38) castoverlay (*ID 98).
    OverlayAsset { id: 98, name: "thunderstormcast", definition: "data/hd/overlays/sorceress/thunderstormcast.json" },
    // States.txt `bonearmor` castoverlay (overlay.txt *ID 140).
    OverlayAsset { id: 140, name: "bonearmor_cast", definition: "data/hd/overlays/necro/bonearmor_cast.json" },
    // Skills.txt Leap Attack (143) `srvoverlay = bash` & Bash (126) hit overlay (overlay.txt *ID 147).
    OverlayAsset { id: 147, name: "bash", definition: "data/hd/overlays/common/bash.json" },
    OverlayAsset { id: 151, name: "steallife", definition: "data/hd/overlays/common/steallife.json" },
    OverlayAsset { id: 152, name: "stealmana", definition: "data/hd/overlays/common/stealmana.json" },
    // States.txt `enchant` (16) castoverlay (*ID 153).
    OverlayAsset { id: 153, name: "enchant", definition: "data/hd/overlays/sorceress/enchant.json" },
    // Skills.txt srvoverlay `handofgod` (*ID 158).
    OverlayAsset { id: 158, name: "handofgod", definition: "data/hd/overlays/common/handofgod.json" },
    // States.txt `valkyrie` castoverlay (overlay.txt *ID 165).
    OverlayAsset { id: 165, name: "valkyriestart", definition: "data/hd/overlays/common/valkyriestart.json" },
    // move (Life Tap / vampiric life leech proc, S2C 0x11 *ID 168).
    OverlayAsset { id: 168, name: "vampiresteal", definition: "data/hd/overlays/common/vampiresteal.json" },
    // Skills.txt `Dopplezon` sumoverlay (overlay.txt *ID 171).
    OverlayAsset { id: 171, name: "dopllezon_appear", definition: "data/hd/overlays/monster/dopllezon_appear.json" },
    // Overlay.txt *ID 182 `horadric_light`.
    OverlayAsset { id: HORADRIC_LIGHT_ID, name: "horadric_light", definition: "data/hd/overlays/object/horadric_light.json" },
    // Assassin Psychic Hammer 253 / Mind Blast 273 / Martial Arts impacts / Venom 278 / Dragon Flight 275 / Shadow Warrior & Master 268/279.
    OverlayAsset { id: 190, name: "psychic_hammer_hit", definition: "data/hd/overlays/common/psychic_hammer_hit.json" },
    OverlayAsset { id: 192, name: "fist_will_cast", definition: "data/hd/overlays/common/fist_will_cast.json" },
    // ord25 (Druid Werewolf 223 / Werebear 228 morph overlays: overlay.txt *ID 198..201 -> vfx_druidmorph.particles).
    OverlayAsset { id: 198, name: "wolf_into", definition: "data/hd/overlays/common/wolf_into.json" },
    OverlayAsset { id: 199, name: "wolf_undo", definition: "data/hd/overlays/common/wolf_undo.json" },
    OverlayAsset { id: 200, name: "bear_into", definition: "data/hd/overlays/common/bear_into.json" },
    OverlayAsset { id: 201, name: "bear_undo", definition: "data/hd/overlays/common/bear_undo.json" },
    OverlayAsset { id: 214, name: "assassinfistimpact", definition: "data/hd/overlays/common/assassinfistimpact.json" },
    OverlayAsset { id: 215, name: "assassinfootimpact", definition: "data/hd/overlays/common/assassinfootimpact.json" },
    OverlayAsset { id: 258, name: "venomclaws", definition: "data/hd/overlays/assassin/venomclaws.json" },
    OverlayAsset { id: 259, name: "dragonflight", definition: "data/hd/overlays/assassin/dragonflight.json" },
    OverlayAsset { id: 270, name: "shadowwarriorappear", definition: "data/hd/overlays/assassin/shadowwarriorappear.json" },
    OverlayAsset { id: 271, name: "shadowwarriordeath", definition: "data/hd/overlays/assassin/shadowwarriordeath.json" },
    // States.txt `poison` castoverlay (*ID 274).
    OverlayAsset { id: 274, name: "poisonhit", definition: "data/hd/overlays/common/poisonhit.json" },
    // move (Assassin Tiger Strike 254 / Cobra Strike 265 release bursts).
    OverlayAsset { id: 287, name: "tigerstrike1", definition: "data/hd/overlays/common/tigerstrike_1.json" },
    OverlayAsset { id: 288, name: "tigerstrike2", definition: "data/hd/overlays/common/tigerstrike_2.json" },
    OverlayAsset { id: 289, name: "tigerstrike3", definition: "data/hd/overlays/common/tigerstrike_3.json" },
    OverlayAsset { id: 290, name: "cobrastrike1", definition: "data/hd/overlays/assassin/cobrastrike_1.json" },
    OverlayAsset { id: 291, name: "cobrastrike2", definition: "data/hd/overlays/assassin/cobrastrike_2.json" },
    OverlayAsset { id: 292, name: "cobrastrike3", definition: "data/hd/overlays/assassin/cobrastrike_3.json" },
    // Warlock Apocalypse target crack eruption (`skills.txt` 401 `srvoverlay = apocalypse`, S2C 0x11 *ID 296).
    OverlayAsset { id: 296, name: "apocalypse", definition: "data/hd/overlays/common/apocalypse.json" },
    // Warlock Eldritch Blast detonation (`skills.txt` 384 `srvoverlay = surge_hex_explode`, S2C 0x11 *ID 301).
    OverlayAsset { id: 301, name: "surge_hex_explode", definition: "data/hd/overlays/common/surge_hex_explode.json" },
    // Warlock Engorge demon buff burst (`skills.txt` 379 `srvoverlay = engorgecast`, S2C 0x11 *ID 302).
    OverlayAsset { id: 302, name: "engorgecast", definition: "data/hd/overlays/warlock/engorgecast.json" },
    // Warlock Death Mark demon teleport burst (`skills.txt` 375 `sumoverlay = warlock_death_mark_pet`, S2C 0x11 *ID 308).
    OverlayAsset { id: 308, name: "warlock_death_mark_pet", definition: "data/hd/overlays/warlock/warlock_death_mark_pet.json" },
    // Warlock psychic and shadow hit bursts (`overlay.txt` *ID 310 / 312).
    OverlayAsset { id: 310, name: "psychic_hit", definition: "data/hd/overlays/common/psychic_hit.json" },
    OverlayAsset { id: 312, name: "shadow_hit", definition: "data/hd/overlays/common/shadow_hit.json" },
    // Warlock Hex: Purge explosion (`skills.txt` 389 `srvoverlay = hex_purge_explosion`, S2C 0x11 *ID 314).
    OverlayAsset { id: 314, name: "hex_purge_explosion", definition: "data/hd/overlays/common/hex_purge_explosion.json" },
    // Warlock Psychic Ward hit absorption bursts (`skills.txt` 387 `prgoverlay = psychicward_hit0`, S2C 0x11 *ID 316..=323).
    OverlayAsset { id: 316, name: "psychicward_hit0", definition: "data/hd/overlays/warlock/psychicward_hit_0.json" },
    OverlayAsset { id: 317, name: "psychicward_hit1", definition: "data/hd/overlays/warlock/psychicward_hit_1.json" },
    OverlayAsset { id: 318, name: "psychicward_hit2", definition: "data/hd/overlays/warlock/psychicward_hit_2.json" },
    OverlayAsset { id: 319, name: "psychicward_hit3", definition: "data/hd/overlays/warlock/psychicward_hit_3.json" },
    OverlayAsset { id: 320, name: "psychicward_hit4", definition: "data/hd/overlays/warlock/psychicward_hit_4.json" },
    OverlayAsset { id: 321, name: "psychicward_hit5", definition: "data/hd/overlays/warlock/psychicward_hit_5.json" },
    OverlayAsset { id: 322, name: "psychicward_hit6", definition: "data/hd/overlays/warlock/psychicward_hit_6.json" },
    OverlayAsset { id: 323, name: "psychicward_hit7", definition: "data/hd/overlays/warlock/psychicward_hit_7.json" },
    // Corpse soul-rise `redemption` missile (`states.txt` 99 `redeemed`).
    OverlayAsset { id: REDEEMED_GHOST_ID, name: "redemption", definition: "data/hd/missiles/redemption_ghost.json" },
];

/// The shrine overlays a server state holds on a unit (states.txt 128..137 `overlay1`,
/// overlay.txt `*ID` 59..68, folder `common`), plus move Amazon & Necromancer server state holds: `innersight`
/// (*ID 48, states.txt `innersight` 17 and `slowmissiles` 87 `overlay1`), all 10 Necromancer curses (*ID 128..137,
/// states.txt 9/19/23/55..61 `overlay1`), `bonearmor_front` (*ID 141, states.txt `bonearmor` 14 `overlay1`), and
/// `valkyrie` (*ID 166, states.txt `valkyrie` 93 `overlay1`). Unlike [`OVERLAY_ASSETS`] they loop until the state ends
/// (classic type 3: 0xA8 starts them, 0xA9 removes them; d2r-client `state_overlays`). Their `overlay2` companions
/// `shrine_shimmer00` / `shrine_shimmer01` (57 / 58) and `bonearmor_back` (142) are empty HD entities (no program):
/// nothing to draw.
/// Off: `D2R_SHRINE_STATE_OVERLAYS=0`.
pub const HOLDS: [OverlayAsset; 107] = [
    // move (All 20 Paladin / Runeword / Unique / party auras: Infinity, Insight, Faith, Pride, Beast, Dream,
    // Dragon, Doom, Lawbringer, Phoenix, Exile, Harmony, Plague, etc.): states.txt aura underfoot rings.
    OverlayAsset { id: 3, name: "aura_resistfire", definition: "data/hd/overlays/paladin/aura_resistfire.json" },
    OverlayAsset { id: 5, name: "aura_resistcold", definition: "data/hd/overlays/paladin/aura_resistcold.json" },
    OverlayAsset { id: 7, name: "aura_resistlight", definition: "data/hd/overlays/paladin/aura_resistlight.json" },
    OverlayAsset { id: 9, name: "aura_resistall_front", definition: "data/hd/overlays/paladin/aura_resistall_front.json" },
    OverlayAsset { id: 12, name: "aura_might_back", definition: "data/hd/overlays/paladin/aura_might_back.json" },
    OverlayAsset { id: 14, name: "aura_prayer_back", definition: "data/hd/overlays/paladin/aura_prayer_back.json" },
    OverlayAsset { id: 15, name: "aura_holyfire_front", definition: "data/hd/overlays/paladin/aura_holyfire_front.json" },
    OverlayAsset { id: 19, name: "aura_thorns_front", definition: "data/hd/overlays/paladin/aura_thorns_front.json" },
    OverlayAsset { id: 23, name: "aura_defiance_front", definition: "data/hd/overlays/paladin/aura_defiance_front.json" },
    // States.txt 10/88/20.
    OverlayAsset { id: 38, name: "frozenarmor", definition: "data/hd/overlays/sorceress/frozenarmor.json" },
    OverlayAsset { id: 39, name: "shiverarmor", definition: "data/hd/overlays/sorceress/shiverarmor.json" },
    OverlayAsset { id: 40, name: "chillarmor", definition: "data/hd/overlays/sorceress/chillarmor.json" },
    OverlayAsset { id: 48, name: "innersight", definition: "data/hd/overlays/amazon/innersight.json" },
    OverlayAsset { id: 59, name: "shrine_armor", definition: "data/hd/overlays/common/shrine_armor.json" },
    OverlayAsset { id: 60, name: "shrine_combat", definition: "data/hd/overlays/common/shrine_combat.json" },
    OverlayAsset { id: 61, name: "shrine_resist_lightning", definition: "data/hd/overlays/common/shrine_resist_lightning.json" },
    OverlayAsset { id: 62, name: "shrine_resist_fire", definition: "data/hd/overlays/common/shrine_resist_fire.json" },
    OverlayAsset { id: 63, name: "shrine_resist_cold", definition: "data/hd/overlays/common/shrine_resist_cold.json" },
    OverlayAsset { id: 64, name: "shrine_resist_poison", definition: "data/hd/overlays/common/shrine_resist_poison.json" },
    OverlayAsset { id: 65, name: "shrine_skill", definition: "data/hd/overlays/common/shrine_skill.json" },
    OverlayAsset { id: 66, name: "shrine_mana_regen", definition: "data/hd/overlays/common/shrine_mana_regen.json" },
    OverlayAsset { id: 67, name: "shrine_stamina", definition: "data/hd/overlays/common/shrine_stamina.json" },
    OverlayAsset { id: 68, name: "shrine_experience", definition: "data/hd/overlays/common/shrine_experience.json" },
    // States.txt `taunt` (27) overlay1 (*ID 77).
    OverlayAsset { id: 77, name: "taunt", definition: "data/hd/overlays/common/taunt.json" },
    // States.txt `fetishaura` (69) overlay1 (*ID 83).
    OverlayAsset { id: 83, name: "fetish_aura", definition: "data/hd/overlays/common/fetish_aura.json" },
    // States.txt 30 & 38.
    OverlayAsset { id: 86, name: "energyshield", definition: "data/hd/overlays/sorceress/energyshield.json" },
    OverlayAsset { id: 97, name: "thunderstormback", definition: "data/hd/overlays/sorceress/thunderstormback.json" },
    // Blessed Aim, Vigor, Concentration, Holy Freeze,
    // Cleansing, Holy Shock, Sanctuary, Meditation, Fanaticism, Redemption, Conviction.
    OverlayAsset { id: 100, name: "blessedaimback", definition: "data/hd/overlays/paladin/blessedaimback.json" },
    OverlayAsset { id: 101, name: "staminafront", definition: "data/hd/overlays/paladin/staminafront.json" },
    OverlayAsset { id: 104, name: "concentrationback", definition: "data/hd/overlays/paladin/concentrationback.json" },
    OverlayAsset { id: 105, name: "holyfreeze", definition: "data/hd/overlays/paladin/holyfreeze.json" },
    OverlayAsset { id: 107, name: "cleansingback", definition: "data/hd/overlays/paladin/cleansingback.json" },
    OverlayAsset { id: 108, name: "holyshockfront", definition: "data/hd/overlays/paladin/holyshockfront.json" },
    OverlayAsset { id: 112, name: "sanctuaryback", definition: "data/hd/overlays/paladin/sanctuaryback.json" },
    OverlayAsset { id: 114, name: "meditationfront", definition: "data/hd/overlays/paladin/meditationfront.json" },
    OverlayAsset { id: 116, name: "fanaticismfront", definition: "data/hd/overlays/paladin/fanaticismfront.json" },
    OverlayAsset { id: 119, name: "redemptionback", definition: "data/hd/overlays/paladin/redemptionback.json" },
    OverlayAsset { id: 120, name: "convictionfront", definition: "data/hd/overlays/paladin/convictionfront.json" },
    // States.txt `conversion` (53) overlay1 (*ID 124).
    OverlayAsset { id: 124, name: "conversionaura", definition: "data/hd/overlays/monster/conversionaura.json" },
    // States.txt `fingermagecurse` (84) overlay1 (*ID 127).
    OverlayAsset { id: 127, name: "fingermagecurse", definition: "data/hd/overlays/monster/fingermagecurse.json" },
    OverlayAsset { id: 128, name: "curseamplifydamage", definition: "data/hd/overlays/common/curseamplifydamage.json" },
    OverlayAsset { id: 129, name: "cursedimvision", definition: "data/hd/overlays/common/cursedimvision.json" },
    OverlayAsset { id: 130, name: "curseweaken", definition: "data/hd/overlays/common/curseweaken.json" },
    OverlayAsset { id: 131, name: "curseironmaiden", definition: "data/hd/overlays/common/curseironmaiden.json" },
    OverlayAsset { id: 132, name: "curseterror", definition: "data/hd/overlays/common/curseterror.json" },
    OverlayAsset { id: 133, name: "curseattract", definition: "data/hd/overlays/common/curseattract.json" },
    OverlayAsset { id: 134, name: "cursereversevampire", definition: "data/hd/overlays/common/cursereversevampire.json" },
    OverlayAsset { id: 135, name: "curseconfuse", definition: "data/hd/overlays/common/curseconfuse.json" },
    OverlayAsset { id: 136, name: "cursedecrepify", definition: "data/hd/overlays/common/cursedecrepify.json" },
    OverlayAsset { id: 137, name: "curselowerresist", definition: "data/hd/overlays/common/curselowerresist.json" },
    OverlayAsset { id: 141, name: "bonearmor_front", definition: "data/hd/overlays/necro/bonearmor_front.json" },
    // States.txt `stunned` (21) overlay1.
    OverlayAsset { id: 148, name: "stun", definition: "data/hd/overlays/common/stun.json" },
    // States.txt `battlecry` (89) overlay1 (*ID 149).
    OverlayAsset { id: 149, name: "battlecry", definition: "data/hd/overlays/common/battlecry.json" },
    OverlayAsset { id: 166, name: "valkyrie", definition: "data/hd/overlays/common/valkyrie.json" },
    // States.txt `monfrenzy` (103) overlay2 (*ID 183).
    OverlayAsset { id: 183, name: "monfrenzy", definition: "data/hd/overlays/monster/monfrenzy.json" },
    // *ID 191 & 203.
    OverlayAsset { id: 191, name: "psychic_hammer_curse", definition: "data/hd/overlays/common/psychic_hammer_curse.json" },
    OverlayAsset { id: 203, name: "bloodlust_state", definition: "data/hd/overlays/common/bloodlust_state.json" },
    // Spirit auras, Cyclone Armor, Rabies plague, Maul & Feral Rage orbs.
    OverlayAsset { id: 205, name: "oak_sage", definition: "data/hd/overlays/common/oak_sage.json" },
    OverlayAsset { id: 208, name: "cyclonearmor1back", definition: "data/hd/overlays/druid/cyclonearmor_1back.json" },
    // States.txt `cloaked` (156) overlay1.
    OverlayAsset { id: 213, name: "cloaked", definition: "data/hd/overlays/common/cloaked.json" },
    OverlayAsset { id: 219, name: "rabiesplague", definition: "data/hd/overlays/common/rabiesplague.json" },
    // Succubus / Baal states.txt `defense_curse` (113), `blood_mana` (114), `burning` (115).
    OverlayAsset { id: 222, name: "defense_curse", definition: "data/hd/overlays/common/defense_curse.json" },
    OverlayAsset { id: 223, name: "blood_mana", definition: "data/hd/overlays/common/blood_mana.json" },
    OverlayAsset { id: 224, name: "burning", definition: "data/hd/overlays/common/burning.json" },
    // move (Assassin Martial Arts charge-up orbiting orbs: states 122..127, 1/2/3 charges).
    OverlayAsset { id: 230, name: "progressive_damage_1", definition: "data/hd/overlays/common/progressive_damage_1.json" },
    OverlayAsset { id: 231, name: "progressive_damage_2", definition: "data/hd/overlays/common/progressive_damage_2.json" },
    OverlayAsset { id: 232, name: "progressive_damage_3", definition: "data/hd/overlays/common/progressive_damage_3.json" },
    OverlayAsset { id: 233, name: "progressive_steal_1", definition: "data/hd/overlays/common/progressive_steal_1.json" },
    OverlayAsset { id: 234, name: "progressive_steal_2", definition: "data/hd/overlays/common/progressive_steal_2.json" },
    OverlayAsset { id: 235, name: "progressive_steal_3", definition: "data/hd/overlays/common/progressive_steal_3.json" },
    OverlayAsset { id: 236, name: "progressive_other_1", definition: "data/hd/overlays/common/progressive_other_1.json" },
    OverlayAsset { id: 237, name: "progressive_other_2", definition: "data/hd/overlays/common/progressive_other_2.json" },
    OverlayAsset { id: 238, name: "progressive_other_3", definition: "data/hd/overlays/common/progressive_other_3.json" },
    OverlayAsset { id: 239, name: "progressive_fire_1", definition: "data/hd/overlays/common/progressive_fire_1.json" },
    OverlayAsset { id: 240, name: "progressive_fire_2", definition: "data/hd/overlays/common/progressive_fire_2.json" },
    OverlayAsset { id: 241, name: "progressive_fire_3", definition: "data/hd/overlays/common/progressive_fire_3.json" },
    OverlayAsset { id: 244, name: "progressive_cold_1", definition: "data/hd/overlays/common/progressive_cold_1.json" },
    OverlayAsset { id: 245, name: "progressive_cold_2", definition: "data/hd/overlays/common/progressive_cold_2.json" },
    OverlayAsset { id: 246, name: "progressive_cold_3", definition: "data/hd/overlays/common/progressive_cold_3.json" },
    OverlayAsset { id: 249, name: "progressive_lightning_1", definition: "data/hd/overlays/common/progressive_lightning_1.json" },
    OverlayAsset { id: 250, name: "progressive_lightning_2", definition: "data/hd/overlays/common/progressive_lightning_2.json" },
    OverlayAsset { id: 251, name: "progressive_lightning_3", definition: "data/hd/overlays/common/progressive_lightning_3.json" },
    OverlayAsset { id: 254, name: "spirit_of_barbs", definition: "data/hd/overlays/common/spirit_of_barbs.json" },
    OverlayAsset { id: 255, name: "heart_of_wolverine", definition: "data/hd/overlays/common/heart_of_wolverine.json" },
    // States.txt `pregnant` (110) overlay1 (*ID 256).
    OverlayAsset { id: 256, name: "impregnated", definition: "data/hd/overlays/common/impregnated.json" },
    // States.txt 157 & 159.
    OverlayAsset { id: 257, name: "quickness", definition: "data/hd/overlays/assassin/quickness.json" },
    OverlayAsset { id: 260, name: "maul1", definition: "data/hd/overlays/druid/maul_1.json" },
    OverlayAsset { id: 261, name: "maul2", definition: "data/hd/overlays/druid/maul_2.json" },
    OverlayAsset { id: 262, name: "maul3", definition: "data/hd/overlays/druid/maul_3.json" },
    OverlayAsset { id: 263, name: "maul4", definition: "data/hd/overlays/druid/maul_4.json" },
    OverlayAsset { id: 264, name: "maul5", definition: "data/hd/overlays/druid/maul_5.json" },
    OverlayAsset { id: 265, name: "feralrage1", definition: "data/hd/overlays/druid/feralrage_1.json" },
    OverlayAsset { id: 266, name: "feralrage2", definition: "data/hd/overlays/druid/feralrage_2.json" },
    OverlayAsset { id: 267, name: "feralrage3", definition: "data/hd/overlays/druid/feralrage_3.json" },
    OverlayAsset { id: 268, name: "feralrage4", definition: "data/hd/overlays/druid/feralrage_4.json" },
    OverlayAsset { id: 269, name: "feralrage5", definition: "data/hd/overlays/druid/feralrage_5.json" },
    OverlayAsset { id: 272, name: "fade", definition: "data/hd/overlays/assassin/fade.json" },
    // States.txt `fenris_rage` (138) overlay1 (*ID 273).
    OverlayAsset { id: 273, name: "direwolfcharged", definition: "data/hd/overlays/common/direwolfcharged.json" },
    // ord25 (P6 Open Wounds `states.txt` 62, `cltactivefunc 85`): periodic bleeding `blood1` (`vfx_BloodSmall.particles`).
    OverlayAsset { id: OPEN_WOUNDS_BLOOD_ID, name: "blood1", definition: "data/hd/missiles/blood_small_01.json" },
    // Hold the NPC quest alert (0x8A) until interaction ([`NPC_ALERT`]).
    NPC_ALERT,
    OverlayAsset { id: 315, name: "chronicle_backlight", definition: "data/hd/overlays/common/chronicle_backlight.json" },
    // Warlock confirmed state overlays: Hex debuffs (states 199/201/217), Bind Demon torso (states 207/215),
    // Death Mark (state 212), and Blood Oath health link (state 210).
    OverlayAsset { id: 299, name: "hexbanedebuff", definition: "data/hd/overlays/common/hexbanedebuff.json" },
    OverlayAsset { id: 300, name: "hexsyphondebuff", definition: "data/hd/overlays/common/hexsyphondebuff.json" },
    OverlayAsset { id: 305, name: "warlockdemontorso", definition: "data/hd/overlays/warlock/warlockdemontorso.json" },
    OverlayAsset { id: 307, name: "death_mark", definition: "data/hd/overlays/warlock/death_mark.json" },
    OverlayAsset { id: 311, name: "healthlink", definition: "data/hd/overlays/warlock/healthlink.json" },
    OverlayAsset { id: 313, name: "hexpurgedebuff", definition: "data/hd/overlays/common/hexpurgedebuff.json" },
];

/// Whether shrine state overlays are drawn ([`HOLDS`]; `D2R_SHRINE_STATE_OVERLAYS=0` off).
pub fn holds_on() -> bool {
    std::env::var("D2R_SHRINE_STATE_OVERLAYS").map_or(true, |v| v.trim() != "0")
}

/// Ground item glitter uses overlay.txt row 70 `itemgleam` (Character `item`, 8 frames, AnimRate 16,
/// LoopWaitTime 4000) and its HD definition (one `VfxDefinitionComponent`, `FX_itemGleam.particles`,
/// hardKillOnDestroy false). Prepared like a one-shot row; `world_host::item_gleam` replays it per ground item.
/// Off: `D2R_ITEM_GLEAM=0`.
pub const ITEM_GLEAM: OverlayAsset = OverlayAsset { id: 70, name: "itemgleam", definition: "data/hd/overlays/item/itemgleam.json" };

/// Whether ground items gleam ([`ITEM_GLEAM`]; `D2R_ITEM_GLEAM=0` off).
pub fn item_gleam_on() -> bool {
    std::env::var("D2R_ITEM_GLEAM").map_or(true, |v| v.trim() != "0")
}

/// The gleam program (`FX_itemGleam.particles`, the definition's only VFX component).
pub const ITEM_GLEAM_PROGRAM: &str = "data/hd/vfx/particles/overlays/item/itemgleam/FX_itemGleam.particles";

/// Whether a cast of `program` reads the optical camera (`view.direction` = the camera forward, the original
/// particle shaders' RH conversion) instead of the map
/// view, whose unreflected depth column turns `view.direction` toward the eye. The gleam program places its flare
/// at `-1.5 * view.direction` (+0.2 up): under the map view that pushed it 1.5 units behind and below the item,
/// under the ground (GPU probe t97: sample (-0.919, -0.55, -0.919) = 0.2 up + 1.5 * (-0.612, -0.5, -0.612)).
/// Off: `D2R_ITEM_GLEAM_OPTICAL=0` (gleam) / `D2R_SHRINE_OPTICAL=0` (shrines).
pub const MANA_SHRINE_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/shrine_mana_regen/vfx_shrine_mana_regen.particles";

/// Whether `program` is one of the held shrine overlays (`HOLDS`, `data/hd/vfx/particles/overlays/common/shrine_*`).
pub fn is_shrine_hold_program(program: &str) -> bool {
    let norm = program.replace('\\', "/").to_ascii_lowercase();
    norm.starts_with("data/hd/vfx/particles/overlays/common/shrine_") && norm.ends_with(".particles")
}

/// Whether held shrine overlays use the optical camera (`view.direction` = camera forward, wiki Technical/Isolated
/// mana shrine orb Revision). Off: `D2R_SHRINE_OPTICAL=0`.
pub fn shrine_optical_on() -> bool {
    std::env::var("D2R_SHRINE_OPTICAL").map_or(true, |v| v.trim() != "0")
}

/// Whether `vfx_shrine_mana_regen` uses `UpdateContext::Update` so secondary sparkles orbit the orb instead of
/// doubling to Y=29 (wiki Technical/Isolated mana shrine orb Revision). Off: `D2R_MANA_SHRINE_CONTEXT=0`.
pub fn mana_shrine_context_on() -> bool {
    std::env::var("D2R_MANA_SHRINE_CONTEXT").map_or(true, |v| v.trim() != "0")
}

/// The overlay.txt *ID 165 `valkyriestart` program (the Amazon Valkyrie start and the valuable-loot landing burst).
pub const VALKYRIE_START_PROGRAM: &str = "data/hd/vfx/particles/overlays/common/valkyriestart/ValkrieStart_overlay.particles";

/// `ValkrieStart_overlay` binds `view.direction`, `view.axisForward`, `view.axisUp` and `view.position`
/// (installed program symbols). Under the map view its forward points toward the eye, so layer L6 sits 6 HD behind
/// the anchor instead of 6 HD toward the camera (12 HD deeper in view Z) and the ground's depth test cuts the column
/// on a horizontal row ~70 px above the settled item anchor. The optical view is the original particle camera (as
/// the gleam, shrines and druid morph); no source value changes. Off: `D2R_VALKYRIE_START_OPTICAL=0`.
pub fn valkyrie_start_optical_on() -> bool {
    std::env::var("D2R_VALKYRIE_START_OPTICAL").map_or(true, |v| v.trim() != "0")
}

pub fn gleam_optical(program: &str) -> bool {
    (program.eq_ignore_ascii_case(ITEM_GLEAM_PROGRAM)
        && std::env::var("D2R_ITEM_GLEAM_OPTICAL").map_or(true, |v| v.trim() != "0"))
        || (is_shrine_hold_program(program) && shrine_optical_on())
        || (program.replace('\\', "/").eq_ignore_ascii_case(VALKYRIE_START_PROGRAM) && valkyrie_start_optical_on())
}

static GLEAM_CLOCK: std::sync::Mutex<Option<(f32, f32)>> = std::sync::Mutex::new(None);

/// The prepared gleam row's classic play length (s, `overlay_clock`) and overlay.txt LoopWaitTime (ms), recorded
/// when the overlay plans load.
pub fn set_gleam_clock(play_s: f32, wait_ms: f32) {
    if let Ok(mut c) = GLEAM_CLOCK.lock() {
        *c = Some((play_s, wait_ms));
    }
}

/// (play seconds, LoopWaitTime ms) of the prepared gleam row; `None` before the plans load or when the row failed.
pub fn gleam_clock() -> Option<(f32, f32)> {
    GLEAM_CLOCK.lock().ok().and_then(|c| *c)
}

/// overlay.txt *ID 72 `npcalert` (Character `npcs`, Filename `NPCSpeechBalloon`, LoopWaitTime
/// 7000) and its installed HD definition (`data/hd/overlays/npcs/npcalert.json`: one `VfxDefinitionComponent`
/// `FX_npcalert.particles` with a transform y 8.5, texture `T_FX_Quest_Icon_Glowmask`). The server's 0x8A starts it
/// on the NPC and the interaction's 0x28 ends it (legacy code reconstruction, `wire::npc_services` notes); the
/// client prepares and draws it like a classic type 3 overlay ([`HOLDS`]) until cut. A retail capture shows a glowing "!" above Warriv.
/// Off: `D2R_NPC_ALERT=0`.
pub const NPC_ALERT: OverlayAsset = OverlayAsset { id: 72, name: "npcalert", definition: "data/hd/overlays/npcs/npcalert.json" };

/// Whether the NPC quest alert is drawn ([`NPC_ALERT`]; `D2R_NPC_ALERT=0` off).
pub fn npc_alert_on() -> bool {
    std::env::var("D2R_NPC_ALERT").map_or(true, |v| v.trim() != "0")
}

/// The overlay.txt rows of a mounted mod beside the known ones. The numbers of [`OVERLAY_ASSETS`] and [`HOLDS`] are the
/// installed game's and only keys here: a mod may move its rows, so a row is found by its name.
#[derive(Default)]
pub struct ModOverlays {
    once: Vec<OverlayAsset>,
    holds: Vec<OverlayAsset>,
    /// The once played rows whose definition has a program for each skill, by the state that skill sets: (state, skill, row).
    by_skill: Vec<(u16, String, OverlayAsset)>,
    /// overlay.txt row of every name, in lower case.
    rows: std::collections::HashMap<String, u16>,
}

const MOD_ONCE: u16 = 0x4000;
const MOD_BY_SKILL: u16 = 0x5000;
const MOD_HOLD: u16 = 0x6000;
/// Behind the keys of the held rows; the keys of effects without a row ([`REDEEMED_GHOST_ID`]) are higher.
const MOD_END: u16 = 0x8000;

impl ModOverlays {
    /// `read`: a file of the mod or the game.
    fn parse(overlays: &str, states: &str, skills: &str, read: impl Fn(&str) -> Option<Vec<u8>>) -> Self {
        let table = |text: &'_ str, columns: &[&str]| -> Vec<Vec<String>> {
            let mut lines = text.lines();
            let head: Vec<&str> = lines.next().unwrap_or_default().split('\t').map(str::trim).collect();
            let at: Vec<_> = columns.iter().map(|c| head.iter().position(|h| h == c)).collect();
            lines.map(|l| {
                let cells: Vec<&str> = l.split('\t').collect();
                at.iter().map(|c| c.and_then(|c| cells.get(c)).map_or("", |v| v.trim()).to_owned()).collect()
            }).collect()
        };
        let rows = table(overlays, &["overlay", "Character", "1ofN"]);
        let mut out = Self::default();
        for (i, row) in rows.iter().enumerate().filter(|(_, r)| !r[0].is_empty()) {
            out.rows.entry(row[0].to_ascii_lowercase()).or_insert(i as u16);
        }
        // The held rows: what states.txt names, with the variants after it.
        let mut held = std::collections::BTreeSet::new();
        for state in table(states, &["overlay1", "overlay2", "pgsvoverlay"]) {
            for (column, name) in state.iter().enumerate() {
                let Some(&first) = out.rows.get(&name.to_ascii_lowercase()) else { continue };
                let more = if column == 2 { 3 } else { rows[usize::from(first)][2].parse().unwrap_or(1).max(1) };
                held.extend(first..first + more);
            }
        }
        for (i, row) in rows.iter().enumerate() {
            let (id, name) = (i as u16, &row[0]);
            if out.rows.get(&name.to_ascii_lowercase()) != Some(&id) || row[1].is_empty() {
                continue;
            }
            let known = |list: &[OverlayAsset]| list.iter().any(|a| a.name.eq_ignore_ascii_case(name));
            let (once, hold) = (!known(&OVERLAY_ASSETS), held.contains(&id) && !known(&HOLDS));
            if !once && !hold {
                continue;
            }
            let Some(definition) = definition_of(&row[1], name, |path| read(path).is_some()) else { continue };
            let asset = |id| OverlayAsset { id, name: Box::leak(name.clone().into_boxed_str()), definition: Box::leak(definition.clone().into_boxed_str()) };
            out.once.extend(once.then(|| asset(MOD_ONCE + id)));
            out.holds.extend(hold.then(|| asset(MOD_HOLD + id)));
        }
        // An entity with a source skill filter shows only for the effects of that skill, here the one that set the state.
        let skills = table(skills, &["skill", "aurastate"]);
        for (state, row) in table(states, &["state", "castoverlay"]).iter().enumerate() {
            let Some(asset) = out.once.iter().find(|a| a.name.eq_ignore_ascii_case(&row[1])).copied() else { continue };
            let definition: serde_json::Value = read(asset.definition).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let filters: Vec<&str> = definition["entities"].as_array().into_iter().flatten()
                .flat_map(|e| e["components"].as_array().into_iter().flatten())
                .filter_map(|c| c["sourceSkill"].as_str().filter(|s| !s.is_empty())).collect();
            let setter = skills.iter().find(|s| s[1].eq_ignore_ascii_case(&row[0]) && filters.contains(&s[0].as_str()));
            if let Some(skill) = setter {
                let id = MOD_BY_SKILL + out.by_skill.len() as u16;
                out.by_skill.push((state as u16, skill[0].clone(), OverlayAsset { id, ..asset }));
            }
        }
        out
    }
}

/// The definition of an overlay row: `<name>.json`, or the key the game makes of the name (`spark1`: `spark_1.json`).
fn definition_of(folder: &str, name: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let path = |file: &str| format!("data/hd/overlays/{folder}/{file}.json").to_ascii_lowercase();
    [path(name), path(&crate::map_particles::cast::entity_key(name))].into_iter().find(|p| exists(p))
}

/// The rows of the mounted mods; none without one.
pub fn mod_overlays() -> &'static ModOverlays {
    static ROWS: std::sync::OnceLock<ModOverlays> = std::sync::OnceLock::new();
    static NONE: std::sync::LazyLock<ModOverlays> = std::sync::LazyLock::new(ModOverlays::default);
    let Some(files) = d2r_assets::gamefiles::active().filter(|f| f.has_overlays()) else { return &NONE };
    ROWS.get_or_init(|| {
        let text = |rel: &str| files.read(rel).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let rows = ModOverlays::parse(&text("data/global/excel/overlay.txt"), &text("data/global/excel/states.txt"),
            &text("data/global/excel/skills.txt"), |p| files.read(p).ok());
        eprintln!("overlays of the mounted mods: {} played once, {} held", rows.once.len(), rows.holds.len());
        rows
    })
}

/// The mod's own row `name`, played once or held by a state.
pub fn mod_overlay(name: &str, held: bool) -> Option<OverlayAsset> {
    let rows = mod_overlays();
    if held { &rows.holds } else { &rows.once }.iter().copied().find(|a| a.name.eq_ignore_ascii_case(name))
}

/// The mod's row played when `state` starts, if its definition shows a program only for the skill that sets the state.
pub fn mod_overlay_of_skill(name: &str, state: u16) -> Option<OverlayAsset> {
    mod_overlays().by_skill.iter().find(|(s, _, a)| *s == state && a.name.eq_ignore_ascii_case(name)).map(|(.., a)| *a)
}

/// The skill whose program of its definition the overlay with this key plays.
pub fn source_skill(id: u16) -> Option<&'static str> {
    mod_overlays().by_skill.iter().find(|(.., a)| a.id == id).map(|(_, skill, _)| skill.as_str())
}

/// Whether the overlay with this key loops until its state ends.
pub fn is_hold(id: u16) -> bool {
    (MOD_HOLD..MOD_END).contains(&id) || HOLDS.iter().any(|a| a.id == id)
}

/// The overlay.txt row of the overlay with this key.
pub fn table_row(id: u16) -> u16 {
    if (MOD_ONCE..MOD_BY_SKILL).contains(&id) || (MOD_HOLD..MOD_END).contains(&id) {
        return id & !MOD_HOLD;
    }
    let name = OVERLAY_ASSETS.iter().chain(&HOLDS).chain(mod_overlays().by_skill.iter().map(|(.., a)| a)).find(|a| a.id == id).map(|a| a.name.to_ascii_lowercase());
    name.and_then(|n| mod_overlays().rows.get(&n).copied()).unwrap_or(id)
}

/// Every row the overlay host prepares: the one-shot rows, the held rows (with the NPC alert), those of the mounted mods
/// and the ground-item gleam.
pub fn all_assets() -> impl Iterator<Item = &'static OverlayAsset> {
    let mods = mod_overlays();
    OVERLAY_ASSETS.iter().chain(&mods.once).chain(mods.by_skill.iter().map(|(.., a)| a))
        .chain(HOLDS.iter().chain(&mods.holds).filter(|_| holds_on()))
        .chain(std::iter::once(&ITEM_GLEAM).filter(|_| item_gleam_on()))
}

#[cfg(test)]
mod mod_overlay_tests {
    use super::*;

    #[test]
    fn a_mod_brings_its_own_rows_and_may_move_the_known_ones() {
        let overlays = "overlay\tCharacter\t1ofN\nnull\t\t\nwarmup\tcommon\t1\nglow\tcommon\t2\nglow_b\tcommon\t2\nspark1\tcommon\t1\nquickness\tassassin\t1\nnofile\tcommon\t1\n";
        let states = "state\toverlay1\toverlay2\tpgsvoverlay\na\tglow\t\t\nb\tquickness\tspark1\t\nc\tnofile\t\t\n";
        let rows = ModOverlays::parse(overlays, states, "", |p| (!p.contains("nofile") && !p.ends_with("/spark1.json")).then(Vec::new));
        let list = |l: &[OverlayAsset]| l.iter().map(|a| (a.id & !MOD_HOLD, a.name, a.definition)).collect::<Vec<_>>();
        let (glow, glow_b, spark) = ((2, "glow", "data/hd/overlays/common/glow.json"), (3, "glow_b", "data/hd/overlays/common/glow_b.json"),
            (4, "spark1", "data/hd/overlays/common/spark_1.json"));
        // `quickness` is a known held row, so only its place in the table is taken from the mod.
        assert_eq!(list(&rows.holds), [glow, glow_b, spark]);
        assert_eq!(list(&rows.once), [(1, "warmup", "data/hd/overlays/common/warmup.json"), glow, glow_b, spark, (5, "quickness", "data/hd/overlays/assassin/quickness.json")]);
        assert_eq!(rows.rows["quickness"], 5);
        assert!(rows.holds.iter().all(|a| is_hold(a.id)) && !rows.once.iter().any(|a| is_hold(a.id)));
        assert_eq!(table_row(rows.holds[2].id), 4);
        // Keys above those of the mod: only the blood is a held row.
        assert_eq!([REDEEMED_GHOST_ID, OPEN_WOUNDS_BLOOD_ID].map(|id| (is_hold(id), table_row(id) == id)), [(false, true), (true, true)]);
    }

    #[test]
    fn an_overlay_with_a_program_for_each_skill_follows_the_skill_that_sets_the_state() {
        let overlays = "overlay\tCharacter\t1ofN\nenchant_hex\twarlock\t1\n";
        let states = "state\tcastoverlay\nnone\t\nbane\tenchant_hex\npurge\tenchant_hex\nother\tenchant_hex\n";
        let skills = "skill\taurastate\nHex Bane\tbane\nPurge Mon\tpurge\nHex Purge\tpurge\nOther\tother\n";
        let definition = br#"{"entities":[{"components":[{"sourceSkill":"Hex Bane"}]},{"components":[{"sourceSkill":"Hex Purge"}]}]}"#;
        let rows = ModOverlays::parse(overlays, states, skills, |_| Some(definition.to_vec()));
        let found: Vec<_> = rows.by_skill.iter().map(|(state, skill, a)| (*state, skill.as_str(), a.id)).collect();
        assert_eq!(found, [(1, "Hex Bane", MOD_BY_SKILL), (2, "Hex Purge", MOD_BY_SKILL + 1)]);
        assert!(!is_hold(MOD_BY_SKILL));
    }
}

#[cfg(test)]
mod gleam_view_tests {
    use super::*;

    /// For ground item glitter on the game camera the optical view gives `view.direction` = the camera forward, so
    /// the gleam's `-1.5 * view.direction` (+0.2 up) lies toward the eye and above the ground; the unreflected map view
    /// gives the opposite direction (the t97 probe sample (-0.919, -0.55, -0.919), under the ground).
    #[test]
    fn gleam_reads_the_optical_forward() {
        let forward = [-0.612_372_4_f32, -0.5, -0.612_372_4];
        let view = crate::map_viewer::look_to_original([950. + 30., 25., 1902. + 30.], forward);
        let local = crate::map_particles::mat(&crate::map_particles::translate([950., 0., 1902.]), &view);
        let mut optical = local;
        for row in optical.chunks_exact_mut(4) {
            row[2] = -row[2];
        }
        let d = |v: [f32; 16]| d2r_particles::pvm::runtime::ViewInput { view: v }.camera().1[1];
        let (map, opt) = (d(local), d(optical));
        let place = |d: [f32; 3]| [-1.5 * d[0], 0.2 - 1.5 * d[1], -1.5 * d[2]];
        let p_map = place(map);
        assert!((p_map[0] + 0.9186).abs() < 1e-3 && (p_map[1] + 0.55).abs() < 1e-3, "map view {map:?} -> {p_map:?}");
        let p_opt = place(opt);
        assert!(opt.iter().zip(forward).all(|(a, b)| (a - b).abs() < 1e-4), "optical {opt:?}");
        assert!(p_opt[1] > 0.9 && p_opt[0] > 0.9, "toward the eye and above the ground: {p_opt:?}");
        assert!(gleam_optical("data/hd/vfx/particles/overlays/item/itemgleam/fx_itemgleam.particles"));
        assert!(!gleam_optical("data/hd/vfx/particles/overlays/paladin/aura_might_back/FX_Might_Overlay.particles"));
    }
}

#[cfg(test)]
mod valkyrie_start_view_tests {
    use super::*;
    use crate::map_particles::{mat, translate};
    use crate::map_viewer::M4;
    use d2r_particles::pvm::runtime::ViewInput;

    /// The gameplay camera of the loot movie: fixed 30/45 pose at the anchor, orthographic 1920x1080.
    struct Rig {
        anchor: [f32; 3],
        view: M4,
        proj: M4,
    }

    fn row(p: [f32; 3], m: &M4) -> [f32; 4] {
        std::array::from_fn(|j| p[0] * m[j] + p[1] * m[4 + j] + p[2] * m[8 + j] + m[12 + j])
    }

    impl Rig {
        fn new() -> Self {
            let anchor = [950., 0., 1902.];
            let cam = crate::map_viewer::FlyCamera::original_pose(anchor);
            let proj = crate::camera::foot_projection(1920., 1080., crate::map_viewer::ORIGINAL_MODE1_DISTANCE);
            Self { anchor, view: cam.view(), proj }
        }
        fn local_view(&self) -> M4 {
            mat(&translate(self.anchor), &self.view)
        }
        /// The cast path's particle view (`CastFx::step`): stock map view, or the optical one (z column reflected).
        fn particle_view(&self, optical: bool) -> M4 {
            let mut v = self.local_view();
            if optical {
                for r in v.chunks_exact_mut(4) {
                    r[2] = -r[2];
                }
            }
            v
        }
        fn forward(&self, optical: bool) -> [f32; 3] {
            ViewInput { view: self.particle_view(optical) }.camera().1[1]
        }
        /// Effect-space point (anchor at the origin, on the floor) -> pixel column, pixel row, view depth.
        fn screen(&self, p: [f32; 3]) -> [f32; 3] {
            let v = self.local_view();
            let c = row(p, &mat(&v, &self.proj));
            [(c[0] + 1.) * 960., (1. - c[1]) * 540., row(p, &v)[2]]
        }
        /// Pixel row where the floor (y = 0) has the view depth of `p`: a camera-facing record at `p` is hidden
        /// below this row by the ground's depth test. Rows are horizontal (screen right is horizontal).
        fn floor_cut_row(&self, p: [f32; 3]) -> f32 {
            let f = self.forward(true);
            let h = {
                let l = (f[0] * f[0] + f[2] * f[2]).sqrt();
                [f[0] / l, 0., f[2] / l]
            };
            let (z0, z1) = (self.screen([0.; 3])[2], self.screen(h)[2]);
            let a = (self.screen(p)[2] - z0) / (z1 - z0);
            self.screen(h.map(|c| c * a))[1]
        }
    }

    /// Under the stock map view `view.direction` points toward the eye, under the optical view it is the
    /// camera forward. A record placed along it keeps its pixel (orthographic) and only changes depth, so the floor
    /// cut moves on a horizontal row: above the anchor for the map placement, below it for the optical placement.
    #[test]
    fn valkyrie_start_reads_the_optical_view() {
        let rig = Rig::new();
        let (map, opt) = (rig.forward(false), rig.forward(true));
        let truth = crate::map_viewer::FlyCamera::original_pose(rig.anchor).forward();
        let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        assert!(dot(opt, truth) > 0.9999, "optical forward {opt:?} vs camera {truth:?}");
        assert!(dot(map, truth) < -0.9999, "map view forward {map:?} points toward the eye");
        let anchor_row = rig.screen([0.; 3])[1];
        // A column record 2 HD above the item, pulled 2 HD toward the eye by `-k * view.direction` (illustrative k).
        let column = [0., 2., 0.];
        let place = |d: [f32; 3]| std::array::from_fn::<f32, 3, _>(|i| column[i] - 2. * d[i]);
        let (pm, po) = (rig.screen(place(map)), rig.screen(place(opt)));
        assert!((pm[0] - po[0]).abs() < 1e-2 && (pm[1] - po[1]).abs() < 1e-2, "same pixel: {pm:?} {po:?}");
        assert!((pm[2] - po[2] - 4.).abs() < 1e-3, "map placement 2k deeper: {pm:?} {po:?}");
        let (cut_map, cut_opt) = (rig.floor_cut_row(place(map)), rig.floor_cut_row(place(opt)));
        assert!(cut_map < anchor_row - 1., "map cut above the anchor row: {cut_map} vs {anchor_row}");
        assert!(cut_opt > anchor_row, "optical cut below the anchor row: {cut_opt} vs {anchor_row}");
        // Routing: the cast key is the plan program (overlay_program); case and separators may differ.
        assert!(gleam_optical(VALKYRIE_START_PROGRAM));
        assert!(gleam_optical("data/hd/vfx/particles/overlays/common/valkyriestart/valkriestart_overlay.particles"));
        assert!(gleam_optical("data\\hd\\vfx\\particles\\overlays\\common\\valkyriestart\\ValkrieStart_overlay.particles"));
        assert!(!gleam_optical("data/hd/vfx/particles/overlays/common/valkyrie/valkyrie_aura.particles"));
    }

    /// Live positions (semantic 0) and Axis0 (semantic 4) per layer.
    fn live(inst: &d2r_particles::pvm::EffectInstance, plans: &[d2r_particles::pvm::capture::LayerPlan], semantic: u32) -> Vec<Vec<[f32; 3]>> {
        plans
            .iter()
            .enumerate()
            .map(|(li, lp)| {
                let Some(slot) = lp.inputs.iter().find(|i| i.semantic == semantic).and_then(|i| i.slot) else { return Vec::new() };
                let pool = &inst.pools[li];
                let ec = pool.ext_count;
                pool.particles
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| !p.is_dead())
                    .map(|(pi, _)| pool.ext[pi * ec + slot as usize].l)
                    .map(|l| [f32::from_bits(l[0]), f32::from_bits(l[1]), f32::from_bits(l[2])])
                    .collect()
            })
            .collect()
    }

    /// Discriminating control on the installed overlay 165 program: the same seeded instance under the stock map view
    /// and under the optical view. Verifies that at least one layer keeps its live population and vertical screen row
    /// (allowing horizontal mirror across the anchor column when `cross(view.axisForward, view.axisUp)` flips sign),
    /// lies deeper under the map view so the floor depth test cuts it above the anchor, and moves in front of the
    /// floor under the optical view so its floor-cut row falls below the anchor.
    #[test]
    #[ignore = "requires installed game files (D2R_GAME_FILES)"]
    fn valkyrie_start_column_depth_under_both_views() {
        use d2r_particles::pvm::{EffectInstance, EffectProgram, InstanceConfig, SeedPolicy, SlotRule, capture};
        let files = d2r_assets::gamefiles::require();
        let read = |rel: &str| files.read(rel).map_err(|e| e.to_string());
        let asset = OVERLAY_ASSETS.iter().find(|a| a.id == 165).expect("overlay.txt *ID 165");
        let def = crate::map_particles::cast::json_of(&read, asset.definition).unwrap();
        let (program, offset, _) = crate::map_particles::castapi::castoverlay::overlay_program(&def, asset.definition).unwrap();
        assert!(program.replace('\\', "/").eq_ignore_ascii_case(VALKYRIE_START_PROGRAM), "{program}");
        let prog = std::sync::Arc::new(EffectProgram::bind(&read(&program).unwrap()).unwrap());
        let plans = capture::plan(&prog).unwrap();
        let rig = Rig::new();
        let anchor_screen = rig.screen([0.; 3]);
        let (anchor_col, anchor_row) = (anchor_screen[0], anchor_screen[1]);
        // frames sampled every 6 ticks of the 63-tick one-shot; per view: [sample][layer][particle]
        let mut pos = Vec::new();
        let mut axis = Vec::new();
        for optical in [false, true] {
            let cfg = InstanceConfig { seed: SeedPolicy::Native { root_word: 1 }, slot_rule: SlotRule::Native, allow_reference_stubs: true, native_axes: true, ..Default::default() };
            let mut inst = EffectInstance::new(prog.clone(), cfg).unwrap();
            let (mut p, mut a) = (Vec::new(), Vec::new());
            for f in 0..63u32 {
                inst.set_view(ViewInput { view: rig.particle_view(optical) });
                inst.set_owner_pose(offset, [0., 0., 0., 1.]);
                inst.set_effect_running(true);
                inst.tick_frame(1.0 / 60.0).unwrap_or_else(|e| panic!("tick {f} ({}): {e:?}", if optical { "optical" } else { "map" }));
                if f % 6 == 5 {
                    p.push(live(&inst, &plans, 0));
                    a.push(live(&inst, &plans, 4));
                }
            }
            pos.push(p);
            axis.push(a);
        }
        let mean = |v: &[[f32; 3]]| -> [f32; 3] { std::array::from_fn(|i| v.iter().map(|x| x[i]).sum::<f32>() / v.len().max(1) as f32) };
        let mut pushed = Vec::new();
        for (s, (m, o)) in pos[0].iter().zip(&pos[1]).enumerate() {
            for (l, (lm, lo)) in m.iter().zip(o).enumerate() {
                if lm.is_empty() && lo.is_empty() {
                    continue;
                }
                let (cm, co) = (mean(lm), mean(lo));
                let (sm, so) = (rig.screen(cm), rig.screen(co));
                let cut = |v: &[[f32; 3]]| v.iter().map(|p| rig.floor_cut_row(*p)).fold(f32::INFINITY, f32::min);
                let (am, ao) = (mean(&axis[0][s][l]), mean(&axis[1][s][l]));
                println!(
                    "VALK\tsample {s}\tL{l}\tlive {} / {}\tmap px ({:.1}, {:.1}) depth {:.3}\toptical px ({:.1}, {:.1}) depth {:.3}\thighest cut above anchor map {:+.1} px optical {:+.1} px\tAxis0 map {am:?} optical {ao:?}",
                    lm.len(), lo.len(), sm[0], sm[1], sm[2], so[0], so[1], so[2], anchor_row - cut(lm), anchor_row - cut(lo)
                );
                // Same population and vertical row, with equal or anchor-mirrored horizontal offset
                // (reversing view.axisForward flips cross(axisForward, axisUp)), deeper under the map view.
                let same_band = lm.len() == lo.len() && !lm.is_empty() && lm.iter().zip(lo).all(|(a, b)| {
                    let (x, y) = (rig.screen(*a), rig.screen(*b));
                    let x_same = (x[0] - y[0]).abs() < 0.5;
                    let x_mirrored = ((x[0] - anchor_col) + (y[0] - anchor_col)).abs() < 0.5;
                    (x_same || x_mirrored) && (x[1] - y[1]).abs() < 0.5
                });
                let map_cut_above = anchor_row - cut(lm);
                let optical_cut_above = anchor_row - cut(lo);
                if same_band && sm[2] - so[2] > 0.25 && map_cut_above > 0. && optical_cut_above < 0. {
                    pushed.push((s, l, sm[2] - so[2], map_cut_above, optical_cut_above));
                }
            }
        }
        println!("VALK pushed (sample, layer, extra map depth HD, map cut px, optical cut px): {pushed:?}");
        assert!(!pushed.is_empty(), "expected an overlay 165 layer pushed behind the floor under the map view and cleared under the optical view");
    }

    #[test]
    fn installed_warlock_state_holds_bind_original_programs() {
        use d2r_particles::pvm::EffectProgram;
        let files = d2r_assets::gamefiles::require();
        let read = |rel: &str| files.read(rel).map_err(|e| e.to_string());
        for (id, name) in [
            (299, "hexbanedebuff"),
            (300, "hexsyphondebuff"),
            (305, "warlockdemontorso"),
            (307, "death_mark"),
            (311, "healthlink"),
            (313, "hexpurgedebuff"),
        ] {
            let asset = HOLDS.iter().find(|a| a.id == id).expect("warlock hold registered");
            assert_eq!(asset.name, name);
            let def = crate::map_particles::cast::json_of(&read, asset.definition).unwrap();
            let (program, offset, hard_kill) =
                crate::map_particles::castapi::castoverlay::overlay_program(&def, asset.definition).unwrap();
            assert!(!hard_kill, "{name}: expected soft stop on state end");
            assert!(offset.into_iter().all(f32::is_finite), "{name}: non-finite offset");
            EffectProgram::bind(&read(&program).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    #[test]
    fn warlock_oneshot_overlays_registered_with_unique_ids() {
        let mut ids: Vec<u16> = OVERLAY_ASSETS.iter().map(|a| a.id).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate overlay ID in OVERLAY_ASSETS");

        for (id, name, def) in [
            (296, "apocalypse", "data/hd/overlays/common/apocalypse.json"),
            (301, "surge_hex_explode", "data/hd/overlays/common/surge_hex_explode.json"),
            (302, "engorgecast", "data/hd/overlays/warlock/engorgecast.json"),
            (308, "warlock_death_mark_pet", "data/hd/overlays/warlock/warlock_death_mark_pet.json"),
            (310, "psychic_hit", "data/hd/overlays/common/psychic_hit.json"),
            (312, "shadow_hit", "data/hd/overlays/common/shadow_hit.json"),
            (314, "hex_purge_explosion", "data/hd/overlays/common/hex_purge_explosion.json"),
            (316, "psychicward_hit0", "data/hd/overlays/warlock/psychicward_hit_0.json"),
            (317, "psychicward_hit1", "data/hd/overlays/warlock/psychicward_hit_1.json"),
            (318, "psychicward_hit2", "data/hd/overlays/warlock/psychicward_hit_2.json"),
            (319, "psychicward_hit3", "data/hd/overlays/warlock/psychicward_hit_3.json"),
            (320, "psychicward_hit4", "data/hd/overlays/warlock/psychicward_hit_4.json"),
            (321, "psychicward_hit5", "data/hd/overlays/warlock/psychicward_hit_5.json"),
            (322, "psychicward_hit6", "data/hd/overlays/warlock/psychicward_hit_6.json"),
            (323, "psychicward_hit7", "data/hd/overlays/warlock/psychicward_hit_7.json"),
        ] {
            let asset = OVERLAY_ASSETS
                .iter()
                .find(|a| a.id == id)
                .unwrap_or_else(|| panic!("missing Warlock overlay *ID {id}"));
            assert_eq!(asset.name, name);
            assert_eq!(asset.definition, def);
        }
    }

    #[test]
    #[ignore = "requires installed D2R 3.4 game files (D2R_GAME_FILES)"]
    fn installed_warlock_oneshot_overlays_bind_original_programs() {
        use d2r_particles::pvm::EffectProgram;
        let files = d2r_assets::gamefiles::require();
        let read = |rel: &str| files.read(rel).map_err(|e| e.to_string());
        for id in [301u16, 308, 310, 312, 314, 316, 317, 318, 319, 320, 321, 322, 323] {
            let asset = OVERLAY_ASSETS
                .iter()
                .find(|a| a.id == id)
                .unwrap_or_else(|| panic!("Warlock one-shot overlay {id} not registered"));
            let def = crate::map_particles::cast::json_of(&read, asset.definition).unwrap();
            let (program, offset, hard_kill) =
                crate::map_particles::castapi::castoverlay::overlay_program(&def, asset.definition).unwrap();
            assert!(!hard_kill, "{}: one-shot overlay must not set hardKillOnDestroy", asset.name);
            assert!(offset.into_iter().all(f32::is_finite), "{}: non-finite offset", asset.name);
            EffectProgram::bind(&read(&program).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", asset.name));
        }
    }
}

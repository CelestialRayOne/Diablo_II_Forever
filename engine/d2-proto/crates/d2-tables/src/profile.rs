//! Table schema and content selection shared by loaders and mods.

use std::{fmt, str::FromStr};

/// Wire and save stat-ID bit width for legacy 1.14d and vanilla D2R 3.4 profiles.
pub const VANILLA_STAT_ID_BITS: u8 = 9;
/// Stat-list terminator sentinel for 9-bit stat IDs (`0x1FF` = 511).
pub const VANILLA_STAT_ID_TERMINATOR: u16 = 0x1FF;
/// Wire and save stat-ID bit width for the extended D2R 3.4 profile.
pub const EXTENDED_STAT_ID_BITS: u8 = 10;
/// Stat-list terminator sentinel for 10-bit stat IDs (`0x3FF` = 1023).
pub const EXTENDED_STAT_ID_TERMINATOR: u16 = 0x3FF;
/// Stat-ID bit width of the D2RLoader extended save and packet formats.
pub const D2RLOADER_STAT_ID_BITS: u8 = 16;
/// Stat-list terminator of the D2RLoader formats.
pub const D2RLOADER_STAT_ID_TERMINATOR: u16 = 0xFFFF;
/// Highest stat id D2RLoader accepts. Ids from here to the terminator are invalid, not reserved.
pub const D2RLOADER_MAX_STAT_ID: u16 = 0x7FFF;
/// Highest state id D2RLoader accepts.
pub const D2RLOADER_MAX_STATE_ID: u16 = 0x7FFF;
/// Width of a stat parameter in the D2RLoader formats, for every stat whose table row has a parameter.
pub const D2RLOADER_PARAM_BITS: u32 = 32;
/// Maximum character level for legacy 1.14d and vanilla D2R 3.4 profiles.
pub const VANILLA_MAX_CHARACTER_LEVEL: u8 = 99;
/// Maximum character level for the extended D2R 3.4 profile (7-bit unsigned stat 12 save ceiling).
pub const EXTENDED_MAX_CHARACTER_LEVEL: u8 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DataProfile {
    Legacy114d,
    #[default]
    D2r34Vanilla,
    D2r34Extended,
    /// D2R 3.4 tables with the D2RLoader extended limits and formats.
    D2rLoader,
}

/// How much gold fits where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GoldLimits {
    pub per_level: i32,
    pub stash: i32,
    pub shared_tab: i32,
}

impl GoldLimits {
    pub const VANILLA: Self = Self { per_level: 10_000, stash: 2_500_000, shared_tab: 2_500_000 };
    /// Eastern Sun Resurrected: its gold-capacities plugin, and `shared_stash_gold_per_tab` in its d2rloader.toml.
    pub const D2RLOADER: Self = Self { per_level: 1_000_000, stash: 2_000_000_000, shared_tab: 2_000_000_000 };

    /// The most gold a character of `level` carries.
    pub const fn carried(self, level: i32) -> i32 {
        level.saturating_mul(self.per_level)
    }
}

impl Default for GoldLimits {
    fn default() -> Self {
        Self::VANILLA
    }
}

impl DataProfile {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Legacy114d => "legacy-114d",
            Self::D2r34Vanilla => "d2r34-vanilla",
            Self::D2r34Extended => "d2r34-extended",
            Self::D2rLoader => "d2rloader",
        }
    }

    pub const fn is_legacy_114d(&self) -> bool {
        matches!(self, Self::Legacy114d)
    }

    pub const fn is_d2r_schema(&self) -> bool {
        matches!(self, Self::D2r34Vanilla | Self::D2r34Extended | Self::D2rLoader)
    }

    /// Whether stat ids travel in two bytes and item rows are 16 bits wide: the 10-bit extended profile and D2RLoader.
    pub const fn is_extended(&self) -> bool {
        matches!(self, Self::D2r34Extended | Self::D2rLoader)
    }

    /// Whether the D2RLoader extended formats apply.
    pub const fn is_d2rloader(&self) -> bool {
        matches!(self, Self::D2rLoader)
    }

    /// Whether item and character stats are written as numbers that store their own size ([`crate::SelfSized`]): no
    /// save width of the tables applies, and a table without those columns loads. Older D2RLoader records still
    /// read with the widths.
    pub const fn self_sized_stats(self) -> bool {
        self.is_d2rloader()
    }

    /// Width of a stat parameter whose table row declares `declared` bits (0: the stat has no parameter).
    pub const fn param_bits(self, declared: u32) -> u32 {
        if self.is_d2rloader() && declared != 0 { D2RLOADER_PARAM_BITS } else { declared }
    }

    /// The highest state id unit state messages can carry (0xFF ends a list in the one-byte form).
    pub const fn max_state_id(self) -> u16 {
        if self.is_d2rloader() { D2RLOADER_MAX_STATE_ID } else { 0xFE }
    }

    /// Bit width of a stat id on the wire and in saves.
    pub const fn stat_id_bits(self) -> u8 {
        match self {
            Self::Legacy114d | Self::D2r34Vanilla => VANILLA_STAT_ID_BITS,
            Self::D2r34Extended => EXTENDED_STAT_ID_BITS,
            Self::D2rLoader => D2RLOADER_STAT_ID_BITS,
        }
    }

    /// The stat id that ends a stat list.
    pub const fn stat_id_terminator(self) -> u16 {
        match self {
            Self::Legacy114d | Self::D2r34Vanilla => VANILLA_STAT_ID_TERMINATOR,
            Self::D2r34Extended => EXTENDED_STAT_ID_TERMINATOR,
            Self::D2rLoader => D2RLOADER_STAT_ID_TERMINATOR,
        }
    }

    /// The highest stat id a stat list can carry: one below the terminator, or the D2RLoader maximum.
    pub const fn max_stat_id(self) -> u16 {
        if self.is_d2rloader() { D2RLOADER_MAX_STAT_ID } else { self.stat_id_terminator() - 1 }
    }

    /// The most stat rows the profile can address (ids `0..=max_stat_id`).
    pub const fn max_stat_count(self) -> usize {
        self.max_stat_id() as usize + 1
    }

    /// Maximum character level supported by the profile's save format.
    pub const fn max_character_level(self) -> u8 {
        match self {
            Self::Legacy114d | Self::D2r34Vanilla => VANILLA_MAX_CHARACTER_LEVEL,
            Self::D2r34Extended | Self::D2rLoader => EXTENDED_MAX_CHARACTER_LEVEL,
        }
    }
}

impl fmt::Display for DataProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DataProfile {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "legacy-114d" | "114d" | "1.14d" => Ok(Self::Legacy114d),
            "d2r34-vanilla" | "d2r34" | "d2r-3.4" => Ok(Self::D2r34Vanilla),
            "d2r34-extended" | "d2r-3.4-extended" | "extended" => Ok(Self::D2r34Extended),
            "d2rloader" | "d2r34-d2rloader" => Ok(Self::D2rLoader),
            _ => Err(format!("unknown data profile {raw:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DataProfile;

    #[test]
    fn profiles_round_trip_and_select_schema() {
        use DataProfile::*;
        assert_eq!(DataProfile::default(), D2r34Vanilla);
        for (profile, slug, alias) in [
            (Legacy114d, "legacy-114d", "1.14D"),
            (D2r34Vanilla, "d2r34-vanilla", "D2R-3.4"),
            (D2r34Extended, "d2r34-extended", "EXTENDED"),
            (D2rLoader, "d2rloader", "D2RLoader"),
        ] {
            assert_eq!(profile.to_string(), slug);
            assert_eq!(slug.parse(), Ok(profile));
            assert_eq!(alias.parse(), Ok(profile));
            assert_eq!(profile.is_legacy_114d(), profile == Legacy114d);
            assert_eq!(profile.is_d2r_schema(), profile != Legacy114d);
            assert_eq!(profile.is_extended(), matches!(profile, D2r34Extended | D2rLoader));
            assert_eq!(profile.is_d2rloader(), profile == D2rLoader);
        }
        assert!("unknown".parse::<DataProfile>().is_err());
    }

    #[test]
    fn stat_id_width_follows_the_profile() {
        use DataProfile::*;
        for (profile, bits, terminator, max_id, max_count) in
            [
                (Legacy114d, 9, 0x1FF, 510, 511),
                (D2r34Vanilla, 9, 0x1FF, 510, 511),
                (D2r34Extended, 10, 0x3FF, 1022, 1023),
                (D2rLoader, 16, 0xFFFF, 32767, 32768),
            ]
        {
            assert_eq!(profile.stat_id_bits(), bits);
            assert_eq!(profile.stat_id_terminator(), terminator);
            assert_eq!(profile.max_stat_id(), max_id);
            assert_eq!(profile.max_stat_count(), max_count);
            assert_eq!(u32::from(profile.stat_id_terminator()), (1u32 << profile.stat_id_bits()) - 1);
        }
    }

    #[test]
    fn only_d2rloader_widens_parameters_and_state_ids() {
        use DataProfile::*;
        for profile in [Legacy114d, D2r34Vanilla, D2r34Extended] {
            assert_eq!((profile.param_bits(0), profile.param_bits(18), profile.max_state_id()), (0, 18, 0xFE));
        }
        assert_eq!((D2rLoader.param_bits(0), D2rLoader.param_bits(3), D2rLoader.param_bits(18)), (0, 32, 32));
        assert_eq!(D2rLoader.max_state_id(), 32767);
    }

    #[test]
    fn max_character_level_follows_the_profile() {
        use DataProfile::*;
        assert_eq!(Legacy114d.max_character_level(), super::VANILLA_MAX_CHARACTER_LEVEL);
        assert_eq!(D2r34Vanilla.max_character_level(), super::VANILLA_MAX_CHARACTER_LEVEL);
        assert_eq!(D2r34Extended.max_character_level(), super::EXTENDED_MAX_CHARACTER_LEVEL);
        assert_eq!(Legacy114d.max_character_level(), 99);
        assert_eq!(D2r34Vanilla.max_character_level(), 99);
        assert_eq!(D2r34Extended.max_character_level(), 127);
    }
}

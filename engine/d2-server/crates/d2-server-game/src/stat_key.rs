//! The key of one value in a stat list.

/// A stat id and its layer: the parameter that separates several values of one stat, such as a skill, a skill tab,
/// a class or a monster type. Ordered by stat, then by layer.
///
/// Both parts are kept whole. A chance-to-cast layer is `skill << 6 | level`, which passes 16 bits from skill 1024 on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct StatKey {
    stat: u32,
    layer: u32,
}

impl StatKey {
    pub(crate) const fn new(stat: u32, layer: u32) -> Self {
        debug_assert!(stat <= 0xFFFF, "a stat id with something packed above it");
        Self { stat, layer }
    }

    pub(crate) const fn stat(self) -> u32 {
        self.stat
    }

    pub(crate) const fn layer(self) -> u32 {
        self.layer
    }

    /// Every layer of `stat`.
    pub(crate) const fn layers(stat: u32) -> std::ops::RangeInclusive<Self> {
        Self::new(stat, 0)..=Self::new(stat, u32::MAX)
    }

    /// The key as one word, for unit events, which name a skill or a stat in the same field. A plain skill id reads
    /// back as a layer of stat 0.
    pub(crate) const fn packed(self) -> i64 {
        (self.stat as i64) << 32 | self.layer as i64
    }

    pub(crate) const fn from_packed(word: i64) -> Self {
        Self { stat: (word >> 32) as u32, layer: word as u32 }
    }
}

/// Layer zero of a stat.
impl From<u32> for StatKey {
    fn from(stat: u32) -> Self {
        Self::new(stat, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::StatKey;

    #[test]
    fn keys_order_by_stat_then_layer_and_keep_every_bit() {
        assert!(StatKey::new(1, u32::MAX) < StatKey::new(2, 0));
        assert!(StatKey::new(2, 0) < StatKey::new(2, 0x1_0000));
        for key in [StatKey::from(0), StatKey::new(0x7FFF, u32::MAX), StatKey::new(195, 1024 << 6 | 20)] {
            assert_eq!(StatKey::from_packed(key.packed()), key);
        }
        assert!(StatKey::layers(195).contains(&StatKey::new(195, u32::MAX)));
        assert!(!StatKey::layers(195).contains(&StatKey::from(196)));
        assert_eq!(StatKey::from_packed(36), StatKey::new(0, 36));
    }
}

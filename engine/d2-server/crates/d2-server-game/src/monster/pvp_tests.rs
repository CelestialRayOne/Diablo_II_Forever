//! Check experience multipliers and the rounding of 17% player damage scaling.

use crate::monster::defense::{MultiplierUnit, experience_multiplier_for};
use crate::monster::hit::apply_percent;

const PLAYER: MultiplierUnit = MultiplierUnit { player: true, merc: false, revive: false, boss: false, flag_bit7: false };
const MONSTER: MultiplierUnit = MultiplierUnit { player: false, merc: false, revive: false, boss: false, flag_bit7: false };
const MERC: MultiplierUnit = MultiplierUnit { merc: true, ..MONSTER };
const REVIVE: MultiplierUnit = MultiplierUnit { revive: true, ..MONSTER };
const BOSS: MultiplierUnit = MultiplierUnit { boss: true, ..MONSTER };
const BIT7: MultiplierUnit = MultiplierUnit { flag_bit7: true, ..MONSTER };

#[test]
fn the_experience_multiplier_follows_the_reference_branches() {
    let m = |a, d| experience_multiplier_for(Some(a), Some(d), false, Some(30));
    // No attacker, no defender or the same unit: 100.
    assert_eq!(experience_multiplier_for(None, Some(PLAYER), false, Some(30)), 100);
    assert_eq!(experience_multiplier_for(Some(PLAYER), None, false, Some(30)), 100);
    assert_eq!(experience_multiplier_for(Some(PLAYER), Some(PLAYER), true, Some(30)), 100);
    // A player defender: 0x11 against a player, a hireling or a revived monster, else 100.
    assert_eq!(m(PLAYER, PLAYER), 0x11);
    assert_eq!(m(MERC, PLAYER), 0x11);
    assert_eq!(m(REVIVE, PLAYER), 0x11);
    assert_eq!(m(MONSTER, PLAYER), 100);
    assert_eq!(m(BOSS, PLAYER), 100);
    // Hireling against hireling: 0x19.
    assert_eq!(m(MERC, MERC), 0x19);
    // Hireling damage against bosses defaults to 100% without a difficulty record.
    assert_eq!(m(MERC, BOSS), 30);
    assert_eq!(experience_multiplier_for(Some(MERC), Some(BOSS), false, None), 100);
    // MonStats flag byte 0 bit 7 against a revived unit: 0xC8 for a hireling, else 400.
    assert_eq!(m(BIT7, REVIVE), 400);
    assert_eq!(m(BIT7, MultiplierUnit { revive: true, merc: true, ..MONSTER }), 0xc8);
    // A player attacker against a monster, a monster against a monster: 100.
    assert_eq!(m(PLAYER, MONSTER), 100);
    assert_eq!(m(MONSTER, MONSTER), 100);
    assert_eq!(m(PLAYER, MERC), 100);
}

#[test]
fn player_damage_against_a_player_scales_to_seventeen_percent() {
    // Below 0x100000: value * 17 / 100.
    assert_eq!(apply_percent(1000 << 8, 0x11, 100), 43520);
    // Above 0x100000 divide by 100 before multiplying by 17 to avoid overflow.
    assert_eq!(apply_percent(0x20_0000, 0x11, 100), 356_507);
    assert_eq!(apply_percent(1, 0x11, 100), 0);
}

#[test]
fn resurrected_reads_every_damage_share_from_the_difficulty_table() {
    use crate::monster::defense::DamageShares;
    let shares = DamageShares {
        player_player: 1,
        player_merc: 2,
        player_prime: 3,
        merc_player: 4,
        merc_merc: 5,
        merc_boss: 6,
        merc_stun: 13,
        prime_player: 7,
        prime_merc: 8,
        prime_pet: 9,
        pet_player: 10,
        pet_prime: 11,
        react_player: 0,
        react_monster: 0,
    };
    let prime = MultiplierUnit { boss: true, ..BIT7 };
    for (attacker, defender, want) in [
        (PLAYER, PLAYER, 1),
        (PLAYER, MERC, 2),
        (PLAYER, prime, 3),
        (PLAYER, BOSS, 100),
        (PLAYER, REVIVE, 100),
        (MERC, PLAYER, 4),
        (MERC, MERC, 5),
        (MERC, prime, 6),
        (MERC, BOSS, 6),
        (MERC, MONSTER, 100),
        (prime, PLAYER, 7),
        (prime, MERC, 8),
        (prime, REVIVE, 9),
        (prime, MONSTER, 100),
        (REVIVE, PLAYER, 10),
        (REVIVE, prime, 11),
        (REVIVE, BOSS, 100),
        (REVIVE, MONSTER, 100),
        (MONSTER, PLAYER, 100),
    ] {
        assert_eq!(shares.of(attacker, defender), want, "{attacker:?} against {defender:?}");
    }
}

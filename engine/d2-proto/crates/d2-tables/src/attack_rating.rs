//! The chance to hit of ESR's attack-rating plugin (`celestialrayone.attack-rating.toml`), for the hit roll and for the
//! character panel.

/// attack-rating `[curve]`: the chance to hit in percent for a ratio of attack rating to defense.
fn attack_curve(ratio: f64) -> f64 {
    const PIVOT: f64 = 5.0;
    const STEEPNESS: i32 = 5;
    const TAIL: f64 = 3.0;
    const LATE_TAIL: f64 = 1.0;
    const BLEND: (f64, f64) = (30.0, 100.0);
    const SNAP: f64 = 99.5;
    if ratio < PIVOT {
        return 100.0 / (1.0 + (PIVOT / ratio).powi(STEEPNESS));
    }
    let above = ratio - PIVOT;
    let early = 50.0 + 50.0 * above / (above + TAIL);
    let late = 50.0 + 50.0 * above / (above + LATE_TAIL);
    let t = ((ratio - BLEND.0) / (BLEND.1 - BLEND.0)).clamp(0.0, 1.0);
    let value = early + t * t * (3.0 - 2.0 * t) * (late - early);
    if value >= SNAP { 100.0 } else { value }
}

/// attack-rating `[defense_curve]`: a hostile monster against a player, a hireling or a summon.
fn defense_curve(ratio: f64) -> f64 {
    100.0 / (1.0 + (5.0 / ratio).powf(0.75))
}

/// The chance to hit in percent. `rating` and `armor` are not negative.
pub fn hit_chance(rating: i32, armor: i32, on_player_side: bool) -> i32 {
    if armor <= 0 {
        return 100;
    }
    if rating <= 0 {
        return 0;
    }
    let ratio = f64::from(rating) / f64::from(armor);
    let value = if on_player_side { defense_curve(ratio) } else { attack_curve(ratio) };
    (value + 1e-11).floor().clamp(0.0, 100.0) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_attack_curve_matches_the_plugin() {
        // Ratio 5 is the pivot; 1:1 is 100 / (1 + 5^5); defense 0 always hits, attack rating 0 never.
        for (rating, armor, want) in [(5000, 1000, 50), (1000, 1000, 0), (4000, 1000, 24), (8000, 1000, 75), (30_000, 1000, 94), (1000, 0, 100), (0, 10, 0)] {
            assert_eq!(hit_chance(rating, armor, false), want, "{rating}:{armor}");
        }
        // Past the end of the blend only the late tail counts, and 99.5 becomes 100.
        assert_eq!((hit_chance(100_000, 1000, false), hit_chance(106_000, 1000, false)), (99, 100));
        let chances: Vec<_> = (1..2000).map(|r| hit_chance(r * 100, 1000, false)).collect();
        assert!(chances.is_sorted());
    }

    #[test]
    fn the_defense_curve_is_flatter() {
        assert_eq!([1000, 5000, 20_000].map(|r| hit_chance(r, 1000, true)), [23, 50, 73]);
    }
}

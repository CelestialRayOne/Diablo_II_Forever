//! ESR's combat rules, ported from its D2RLoader plugins. They run under the D2RLoader profile only; the numbers are
//! the mod's own settings (`d2rloader/config/celestialrayone.*.toml`).

use super::*;
use crate::item::stats::{WeaponStats, update_weapon_stats};
use crate::monster::anim;
use crate::monster::damage::{self, physical_bounds};
use crate::monster::hit::{self, HitHost, StateArgs, apply_percent};
use d2_gs::d2r::{SheetHand, SheetHands};
use d2_tables::attack_rating::hit_chance;
use summon::montype;

/// critical-strike-damage: this stat adds to the 200 percent of a critical hit.
const CRITICAL_DAMAGE: u32 = 434;
const MAX_CRITICAL_PERCENT: i64 = 100_000;
/// crushing-blow: this stat makes Crushing Blow stronger, in percent.
const CRUSHING_EFFECT: u32 = 1045;
/// dodge-avoid-evade-cap.
/// engine-improvements `resistance_floor`.
pub(crate) const RESISTANCE_FLOOR: i32 = -1000;
/// cast-rate-cap: the faster cast rate past which more changes nothing, and the lowest that counts.
const CAST_CAP: i32 = 500;
const CAST_FLOOR: i32 = -300;
/// item-quantity: the percent of picks a killer adds.
const EXTRA_ITEMS: u32 = 426;
/// max-life-one.
pub(crate) const MAX_LIFE_ONE: u32 = 512;
/// max-physical-resist: this stat raises the limit of 50 percent, up to 95.
pub(crate) const MAX_PHYSICAL_RESIST: u32 = 1091;
/// summon-resist-cap: the summon whose resistances have no limit while its owner has the stat.
const UNCAPPED_SUMMON: (i32, u32) = (423, 511);
/// extra-curses: how many more curses of one caster a target keeps.
const EXTRA_CURSES: u32 = 1016;
/// bleed.
const BLEED_MIN: u32 = 435;
const BLEED_MAX: u32 = 436;
pub(crate) const BLEED_LENGTH: u32 = 437;
const STATE_BLEED: u32 = 62;
const STATE_POISON_IMMUNITY: u32 = 25;
const STATE_INVINCIBLE: u32 = 679;
/// death-penalty-safe-levels.
const SAFE_LEVELS: [i32; 19] = [141, 146, 149, 154, 159, 162, 175, 180, 181, 184, 190, 197, 198, 199, 202, 203, 206, 211, 213];
/// trap-owner-credit: Assassin traps and the two ballistas.
const CREDITED_TRAPS: [i32; 10] = [410, 411, 412, 413, 415, 416, 1141, 1142, 1267, 1485];

/// finisher-state-protection: states a finishing move does not end.
const FINISHER_KEEPS: [u32; 4] = [208, 223, 234, 250];
/// cooldown-reset: gaining this state ends every skill cooldown of a player.
const STATE_COOLDOWN_RESET: u32 = 680;
/// frenzy-speed: ESR's Frenzy, and the stat that takes frames off each of its swings.
const FRENZY: i32 = 574;
const FRENZY_FRAMES: u32 = 920;

/// energy-shield-after-resistances: with this stat, Energy Shield also pays for poison, bleed and open wounds.
const SHIELD_DRAINS: u32 = 1084;
/// The Energy Shield skill, which a second cast turns off.
const ENERGY_SHIELD: i32 = 469;
/// ranged-attack-event: the item event of a ranged attack.
const EVENT_CAST: u8 = 4;
const EVENT_RANGED_ATTACK: u8 = 17;
/// The `lethalsacrifice` stat: Blood Boil may kill the demon it takes life from.
const LETHAL_SACRIFICE: u32 = 529;
/// The skill a connecting Charge also runs, ESR's Smite.
const CHARGE_IMPACT: i32 = 525;
const SKILL_AURA: u32 = 0x20;
/// weapon-block-rules: the item types of claws and swords.
const CLAW: i32 = 68;
const SWORD: i32 = 30;

/// The rate at which a sequence of `length` (in 1/256 steps) saves `per_swing` frames on each step with an event.
/// Every event still has to land: a frame plays only the last event it enters, and the last frame none.
pub(super) fn faster_sequence(events: &[bool], length: i32, rate: i32, per_swing: i32) -> i32 {
    let swings = events.iter().filter(|&&event| event).count() as i32;
    if swings == 0 || rate <= 0 || length <= 0 || per_swing == 0 {
        return rate;
    }
    let frames_at = |rate: i32| (length + rate - 1) / rate;
    let now = frames_at(rate);
    let wanted = now.saturating_sub(per_swing.saturating_mul(swings)).clamp(1, 0x400);
    if wanted >= now {
        // The fastest rate that needs at least that many frames.
        return if wanted == now { rate } else { ((length - 1) / (wanted - 1)).max(1) };
    }
    let slowest = |frames: i32| (length + frames - 1) / frames;
    let lands = |frames: i32| {
        let rate = slowest(frames);
        let (mut at, mut hits) = (0, i32::from(events[0]));
        while at + rate < length {
            let next = at + rate;
            let entered = (at >> 8) as usize + 1..=(next >> 8) as usize;
            hits += i32::from(events.get(entered).is_some_and(|steps| steps.contains(&true)));
            at = next;
        }
        hits == swings
    };
    (wanted..now).find(|&frames| lands(frames)).map_or(rate, slowest)
}

/// ally-ignore-list: monsters no ally picks as a target.
pub(crate) const ALLIES_IGNORE: [i32; 1] = [1110];

/// The percent the cast animation runs at.
fn cast_rate(faster: i32) -> i32 {
    let base = anim::DIMINISHED_STATS[2].1;
    let bonus = if faster >= 0 {
        anim::diminished(2, faster)
    } else {
        // The mirror image of the bonus curve. The original's has a pole at -120.
        let faster = faster.max(CAST_FLOOR);
        base * faster / (base - faster)
    };
    (100 + bonus).min(100 + base * CAST_CAP / (base + CAST_CAP))
}

/// The life a bleed takes each frame and how many frames it lasts. `sources` counts the attacker's stat lists with a
/// bleed length: their lengths average, their percents add.
fn bleed(physical: i32, percent: i32, length: i32, sources: i32) -> Option<(i32, i32)> {
    let frames = length / sources.max(1);
    let divisor = frames.wrapping_mul(100);
    if frames <= 0 || divisor <= 0 {
        return None;
    }
    let rate = (i64::from(percent) * i64::from(physical) / i64::from(divisor)).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    (rate > 0).then_some((rate, frames))
}

/// Physical damage of a critical hit.
pub(crate) fn critical_damage(damage: i32, percent: i32) -> i32 {
    (i64::from(damage) * i64::from(percent) / 100).clamp(i32::MIN.into(), i32::MAX.into()) as i32
}

impl Ctx<'_> {
    pub(crate) fn esr_combat(&self) -> bool {
        self.st.rules.data_profile().is_d2rloader()
    }

    /// The player who owns a hireling, a summon or a summon's summon.
    fn owning_player(&self, unit: UnitId) -> Option<UnitId> {
        let mut current = unit;
        for _ in 0..8 {
            let Some(owner) = crate::monster::ai::AiHost::unit_owner(self, current) else { return None };
            if owner == current {
                return None;
            }
            match self.u(owner).kind {
                UNIT_PLAYER => return Some(owner),
                UNIT_MONSTER => current = owner,
                _ => return None,
            }
        }
        None
    }

    fn is_players_minion(&self, unit: UnitId) -> bool {
        self.owning_player(unit).is_some()
    }

    /// The owner a trap's hits and kills count for.
    pub(crate) fn trap_credit(&self, unit: UnitId) -> Option<UnitId> {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER || !CREDITED_TRAPS.contains(&self.u(unit).class_id) {
            return None;
        }
        self.owning_player(unit)
    }

    /// The percent of picks a killer, or the player who owns it, adds to a monster's drop.
    pub(crate) fn esr_extra_items(&self, killer: UnitId) -> i32 {
        if !self.esr_combat() {
            return 0;
        }
        let player = if self.u(killer).kind == UNIT_PLAYER { Some(killer) } else { self.owning_player(killer) };
        player.map_or(0, |p| self.u(p).stat(EXTRA_ITEMS).max(0))
    }

    pub(super) fn survives_finisher(&self, state: u32) -> bool {
        self.esr_combat() && FINISHER_KEEPS.contains(&state)
    }

    /// Start the cooldown of a chance to cast skill, or false while the last one still runs (proc-cooldowns).
    pub(super) fn proc_ready(&mut self, unit: UnitId, skill: i32, level: i32) -> bool {
        if !self.esr_combat() {
            return true;
        }
        let row = self.skill_row(skill);
        if row.proc_cooldown == -1 {
            return true;
        }
        let now = self.now();
        if self.st.combat.proc_cooldowns.get(&(unit, skill)).is_some_and(|&end| now < end) {
            return false;
        }
        let frames = self.skill_calc_value(unit, row.proc_cooldown, skill, level);
        if frames > 0 {
            self.st.combat.proc_cooldowns.insert((unit, skill), now + frames as u32);
        }
        true
    }

    /// A proc that did not cast gives its cooldown back.
    pub(super) fn proc_failed(&mut self, unit: UnitId, skill: i32) {
        self.st.combat.proc_cooldowns.remove(&(unit, skill));
    }

    /// converted-poison: poison made from physical damage lasts as long as the skill in use says.
    pub(crate) fn skill_poison_length(&mut self, unit: UnitId) -> Option<i32> {
        if !self.esr_combat() {
            return None;
        }
        let skill = *self.st.combat.current_skill.get(&unit)?;
        let level = skill_level(self.st, self.u(unit), skill);
        Some(self.skill_calc(unit, |c| c.elemental_length(skill, level)))
    }

    /// Remember that a player gained the state that ends cooldowns. The skill that gave it may still start its own.
    pub(crate) fn reset_cooldowns_later(&mut self, unit: UnitId, state: u32) {
        if state == STATE_COOLDOWN_RESET && self.esr_combat() && self.u(unit).kind == UNIT_PLAYER && !self.u(unit).state(state) {
            self.st.combat.cooldown_resets.insert(unit);
            let frame = self.now() + 1;
            self.set_event_kind(unit, EVENT_REMOVE_STATE, frame, 0, 0);
        }
    }

    pub(crate) fn reset_cooldowns(&mut self, unit: UnitId) {
        if !self.st.combat.cooldown_resets.remove(&unit) {
            return;
        }
        while let Some(index) = self.u(unit).states.lists.iter().position(|list| matches!(list.state, STATE_COOLDOWN | STATE_SKILLDELAY)) {
            self.remove_stat_list(unit, index);
        }
    }

    /// monster-regen-start: a living monster whose life changes over time starts at once, not after the next hit.
    pub(crate) fn start_monster_regen(&mut self, unit: UnitId) {
        if !self.esr_combat() {
            return;
        }
        let u = self.u(unit);
        let regen = u.stat(stat::HPREGEN);
        if u.kind != UNIT_MONSTER || self.st.combat.last_regen.get(&unit).copied().unwrap_or(0) == regen {
            return;
        }
        let starts = regen != 0 && u.stat(stat::HITPOINTS) > 0 && u.room.is_some();
        self.st.combat.last_regen.insert(unit, regen);
        if starts {
            self.remove_kind(unit, EVENT_STAT_REGEN);
            let frame = self.now() + 1;
            self.set_event_kind(unit, EVENT_STAT_REGEN, frame, 0, 0);
        }
    }

    /// immunity-dot-clear: a monster immune to all six damage types of the unit that drains its life loses that drain.
    pub(crate) fn clear_drains_of_the_immune(&mut self, unit: UnitId) {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER {
            return;
        }
        let drains: Vec<(u32, u32, u32)> = self.u(unit).states.lists.iter()
            .filter(|list| list.flags & 2 != 0 && list.flags & 0xA000 == 0 && list.base(stat::HPREGEN) < 0)
            .map(|list| (list.state, list.owner_type, list.owner_guid)).collect();
        for (state, kind, guid) in drains {
            let Some(owner) = self.st.actor_by_guid(kind, guid).map(|u| u.id) else { continue };
            if crate::monster::defense::monster_immunities(self, owner, unit) != 0x3F {
                continue;
            }
            let at = self.u(unit).states.lists.iter().position(|list| {
                (list.state, list.owner_type, list.owner_guid) == (state, kind, guid) && list.base(stat::HPREGEN) < 0
            });
            if let Some(index) = at {
                self.remove_stat_list(unit, index);
            }
        }
    }

    /// absorb-all-damage: event function 40 takes every kind of damage out of the pool on the skill's state. The pool
    /// is `aurastat1`, and `aurastat2` has to be above 0. Poison costs all of its frames.
    pub(super) fn absorb_every_type(&mut self, unit: UnitId, damage: &mut Damage, event: skill_sor::UnitEvent) -> bool {
        let row = self.skill_row(event.skill_id());
        let state = event.owner as u32;
        let Some(index) = self.u(unit).states.by_state(state) else { return false };
        let list = &self.u(unit).states.lists[index];
        if row.aurastat[0] < 0 || row.aurastat[1] < 0 || list.base(row.aurastat[1] as u32) <= 0 {
            return false;
        }
        let pool = list.base(row.aurastat[0] as u32);
        let mut left = pool.max(0);
        for field in [&mut damage.phys, &mut damage.fire, &mut damage.ltng, &mut damage.cold, &mut damage.mag] {
            if *field > 0 && left > 0 {
                left = skill_druid::absorb_field(field, left);
            }
        }
        if damage.pois > 0 && left > 0 {
            let frames = damage.pois_len.max(0).saturating_add(1);
            let cost = i64::from(damage.pois) * i64::from(frames);
            if i64::from(left) >= cost {
                left -= cost as i32;
                damage.pois = 0;
            } else {
                // The rest of the pool pays for one more point on some of the frames.
                damage.pois -= (left - 1) / frames + 1;
                left = 0;
            }
        }
        if left == pool {
            return false;
        }
        if left == 0 {
            self.remove_stat_list(unit, index);
        } else {
            self.um(unit).states.lists[index].set_stat(row.aurastat[0] as u32, left, 0);
            self.toggle_gfx(unit, state);
        }
        true
    }

    fn energy_shields(&self, unit: UnitId) -> Vec<skill_sor::UnitEvent> {
        let events = self.st.combat.sorc.unit_events.get(&unit);
        events.into_iter().flatten().filter(|event| event.kind == 16 && event.func == 24).copied().collect()
    }

    /// Energy Shield takes its share from the damage that resistances and absorption left.
    pub(crate) fn shield_resisted_damage(&mut self, attacker: UnitId, defender: UnitId, damage: &mut Damage) {
        let shields = self.energy_shields(defender);
        if shields.is_empty() {
            return;
        }
        let plain_monster = self.u(attacker).kind == UNIT_MONSTER && !self.is_hireling(attacker);
        // The total holds life drained by a monster.
        let landed = |d: &Damage| {
            let drained = if plain_monster { d.life_leech } else { 0 };
            [d.phys, d.fire, d.ltng, d.cold, d.mag, drained].into_iter().fold(0, i32::wrapping_add)
        };
        let before = landed(damage);
        for event in &shields {
            self.sor_aura_mana_absorb(defender, skill_sor::Other::Unit(attacker), Some(&mut *damage), *event);
        }
        let mut taken = before.wrapping_sub(landed(damage));
        if damage.pois > 0 && !self.poison_immune(defender) && self.u(defender).stat(SHIELD_DRAINS) > 0 {
            // The poison itself stays. Its later frames are paid one by one.
            taken = taken.wrapping_add(self.shield_share(defender, &shields, damage.pois));
        }
        damage.dmg_total = damage.dmg_total.wrapping_sub(taken).max(0);
    }

    /// Pay for `amount` of life with mana, and return how much was paid for.
    fn shield_share(&mut self, unit: UnitId, shields: &[skill_sor::UnitEvent], amount: i32) -> i32 {
        let mut left = amount;
        for event in shields {
            let row = self.skill_row(event.skill_id());
            if row.aurastate < 0 || self.u(unit).states.by_state(row.aurastate as u32).is_none() {
                continue;
            }
            let percent = self.skill_calc_value(unit, row.calc[0], event.skill_id(), event.level);
            if percent <= 0 {
                continue;
            }
            let ratio = self.skill_calc_value(unit, row.calc[1], event.skill_id(), event.level);
            let mana = self.u(unit).stat(cstat::MANA);
            let (_, mana) = skill_sor::mana_absorb(&mut [&mut left], mana, percent, ratio);
            self.um(unit).set(cstat::MANA, mana);
        }
        amount - left
    }

    /// The life a player loses this frame to poison, bleed and open wounds, paid for in mana.
    pub(super) fn shield_drain(&mut self, unit: UnitId) -> i32 {
        let u = self.u(unit);
        if u.god_mode || u.stat(SHIELD_DRAINS) <= 0 {
            return 0;
        }
        let frame = self.st.frame as i32;
        let drained: i32 = u.states.lists.iter()
            .filter(|list| matches!(list.state, poison::STATE_POISON | STATE_BLEED))
            .filter(|list| u.expiry_before_regen != frame || list.flags & 2 == 0 || list.timeout > frame)
            .map(|list| list.base(stat::HPREGEN).min(0).saturating_neg())
            .fold(0, i32::saturating_add);
        let shields = self.energy_shields(unit);
        if drained == 0 || shields.is_empty() { 0 } else { self.shield_share(unit, &shields, drained) }
    }

    /// A second cast of Energy Shield ends it, without costs. A chance to cast never does.
    pub(super) fn shield_turned_off(&mut self, player: UnitId, skill: i32, row: &SkillRow) -> bool {
        if skill != ENERGY_SHIELD || row.aurastate < 0 || !self.esr_combat() || self.st.combat.current_skill.get(&player) != Some(&skill) {
            return false;
        }
        let Some(index) = self.u(player).states.by_state(row.aurastate as u32) else { return false };
        if self.u(player).states.lists[index].base(aura::MODIFIERLIST_SKILL) != skill {
            return false;
        }
        self.remove_stat_list(player, index);
        true
    }

    /// What a hit of `player` does now, for the character panel. With two weapons each skill has numbers for both.
    pub(crate) fn sheet_hands(&mut self, player: UnitId) -> SheetHands {
        let combat = &self.st.combat;
        let skills = [&combat.left_skill, &combat.right_skill].map(|side| side.get(&player).copied().unwrap_or(0));
        let two = self.two_weapons(player);
        let [sides, other] = match two {
            Some(weapons) => weapons.map(|weapon| {
                self.look_at_weapon(player, Some(weapon));
                Some(skills.map(|skill| self.sheet_hand(player, skill, Some(weapon))))
            }),
            None => [Some(skills.map(|skill| self.sheet_hand(player, skill, None))), None],
        };
        if two.is_some() {
            self.look_at_weapon(player, None);
        }
        let unit = self.u(player);
        let element = |bound: u32, mastery: u32| {
            let bound = unit.stat(bound).max(0);
            bound.wrapping_add(apply_percent(bound, unit.stat(mastery), 100)).max(0) as u32
        };
        use damage::stat::*;
        let elements = [
            (FIREMINDAM, FIREMAXDAM, PASSIVE_FIRE_MASTERY),
            (LIGHTMINDAM, LIGHTMAXDAM, PASSIVE_LTNG_MASTERY),
            (COLDMINDAM, COLDMAXDAM, PASSIVE_COLD_MASTERY),
            (MAGICMINDAM, MAGICMAXDAM, PASSIVE_MAG_MASTERY),
        ].into_iter().filter(|&(_, max, _)| unit.stat(max) > 0).fold([0u32; 2], |[low, high], (min, max, mastery)| {
            [low.saturating_add(element(min, mastery)), high.saturating_add(element(max, mastery))]
        });
        SheetHands { sides: sides.unwrap_or_default(), elements, other }
    }

    /// Count the stats of this weapon alone, or again those of the one in use.
    fn look_at_weapon(&mut self, player: UnitId, weapon: Option<u32>) {
        if weapon.is_some() {
            return update_weapon_stats(self.st, player, WeaponStats::Only(weapon));
        }
        update_weapon_stats(self.st, player, WeaponStats::Equipped);
        damage::DamageHost::recalc_dual_wield_weapon_stats(self, player, 0);
    }

    fn sheet_hand(&mut self, player: UnitId, skill: i32, weapon: Option<u32>) -> SheetHand {
        let level = super::skill_level(self.st, self.u(player), skill);
        let row = self.skill_row(skill);
        let mut percent = self.skill_calc(player, |c| c.calc_to_hit(skill, level));
        if row.progressive() {
            percent = percent.wrapping_add(self.u(player).stat(skill_ass::STAT_PROGRESSIVE_TOHIT));
        }
        let rating = if row.kick() {
            // A kick has neither the rating of the weapon nor its mastery, but the percentages of all that is worn.
            update_weapon_stats(self.st, player, WeaponStats::Only(None));
            let rating = HitHost::attack_rate(self, player);
            self.look_at_weapon(player, weapon);
            rating
        } else {
            let held = weapon.or_else(|| self.active_weapon_guid(player)).and_then(|guid| self.equipped_item(guid)).map(|held| held.profile.clone());
            percent = percent.wrapping_add(held.map_or(0, |profile| self.item_bonus(player, &profile, 0)));
            HitHost::attack_rate(self, player)
        };
        percent = percent.wrapping_add(self.u(player).stat(hit::stat::ITEM_TOHIT_PERCENT));
        let bounds = self.shield_bash_bounds(player, skill, level).or_else(|| self.kick_sheet_bounds(player, skill, level))
            .unwrap_or_else(|| physical_bounds(self, player, true, weapon, (0, 0), 0));
        SheetHand {
            rating: rating.wrapping_add(apply_percent(rating, percent, 100)).max(0) as u32,
            physical: [bounds.min, bounds.max].map(|bound| bound.max(0) as u32),
            percent: [bounds.min_percent, bounds.max_percent].map(|own| own.wrapping_add(bounds.percent)),
        }
    }

    /// weapon-block-rules: a claw in each hand, a sword in each hand, or one sword held with both hands.
    /// Monsters and shapeshifted players keep the usual rule.
    pub(crate) fn weapon_block_stance(&self, unit: UnitId) -> bool {
        const TWO_CLAWS: u32 = 13;
        let class = self.ass_weapon_class(unit);
        if !self.esr_combat() || self.u(unit).kind != UNIT_PLAYER || self.active_form(unit).is_some() {
            return class == TWO_CLAWS;
        }
        let Some(arms) = self.st.combat.arms.get(&unit) else { return false };
        let held: Vec<&Equipped> = arms.weapon.iter().chain(&arms.other).filter(|item| !item.broken && !item.disabled).collect();
        match held[..] {
            [a, b] => [CLAW, SWORD].into_iter().any(|kind| a.profile.is_a(kind) && b.profile.is_a(kind)),
            [sword] => sword.profile.is_a(SWORD) && WEAPON_CLASSES.get(class as usize).is_some_and(|name| name.starts_with("2H")),
            _ => false,
        }
    }

    /// The calc column with the part of a demon's life Blood Boil takes: one each for one, two and three demons.
    pub(super) fn blood_boil_cost(&self, demons: usize) -> usize {
        match demons {
            1..=3 => demons - 1,
            _ if self.esr_combat() => 0,
            _ => 2,
        }
    }

    pub(super) fn lethal_sacrifice(&self, caster: UnitId) -> bool {
        self.esr_combat() && self.u(caster).stat(LETHAL_SACRIFICE) > 0
    }

    /// Whose stats and skills Blood Boil's formulas read, `sksrc()` aside.
    pub(super) fn demon_formula_unit(&self, caster: UnitId, demon: UnitId) -> UnitId {
        if self.esr_combat() { demon } else { caster }
    }

    /// A sequence without rows for the held weapon runs with those of bare hands, as Whirlwind does with a bow.
    pub(super) fn player_sequence(&self, seqnum: i32, weapon_class: u32) -> Option<crate::monster::sequences::SeqTable> {
        use crate::monster::sequences::player_table;
        player_table(seqnum, weapon_class).or_else(|| player_table(seqnum, 0).filter(|_| self.esr_combat()))
    }

    pub(super) fn charge_conversion_calc(&self) -> usize {
        if self.esr_combat() { 4 } else { 3 }
    }

    /// charge-impact: a Charge that connects sends its missiles on through the monster, then runs one Smite.
    pub(super) fn charge_impact(&mut self, unit: UnitId, target: UnitId, skill: i32, level: i32, row: &SkillRow) {
        if !self.esr_combat() || self.u(target).kind != UNIT_MONSTER {
            return;
        }
        let id = self.charge_up_missile(unit, skill);
        if id > 0 && self.missile_row(id as usize).is_some() {
            let count = self.skill_calc_value(unit, row.calc[0], skill, level).max(1);
            let (from, at) = (self.u(unit).pos, self.u(target).pos);
            let aim = (at.0 * 2 - from.0, at.1 * 2 - from.1);
            let args = MissileArgs {
                id: id as usize, skill, level, origin: Some(at), aim, activate: None, flag2: false,
                quantity: -1, velocity: None, frames: None, sub_loop: None,
            };
            for _ in 0..count {
                self.creating_missile(unit, &args);
            }
        }
        let func = self.skill_row(CHARGE_IMPACT).srvdofunc;
        if func > 0 {
            self.dispatch_srvdofunc(unit, CHARGE_IMPACT, level, func);
        }
    }

    /// The item events of a skill a player or hireling just used and paid for: `doactive` for a spell (cast-on-cast),
    /// `dorangedattack` for one that shoots or throws a weapon (ranged-attack-event). `payable` is what
    /// `pays_on_release` said before, as such a skill does nothing without its cost.
    pub(super) fn skill_used_event(&mut self, unit: UnitId, skill: i32, payable: bool) {
        // Only one of a monster's modes is a cast, but both of a player's.
        const CASTS: [&[u32]; 2] = [&[10, 14], &[7]];
        let row = self.skill_row(skill);
        let u = self.u(unit);
        if !self.esr_combat() || !payable {
            return;
        }
        if CASTS[usize::from(u.kind == UNIT_MONSTER)].contains(&u.mode) {
            if row.flags & SKILL_AURA == 0 {
                self.fire_used_event(unit, EVENT_CAST);
            }
        } else if row.ranged_weapon || row.range == 3 && matches!(self.ass_weapon_class(unit), 1 | 7) {
            self.fire_ranged_attack_event(unit);
        }
    }

    /// Whether the unit can pay now for a skill that costs nothing until it is released.
    pub(super) fn pays_on_release(&self, unit: UnitId, skill: i32, level: i32) -> bool {
        let row = self.skill_row(skill);
        !row.use_mana_on_do() || self.check_mana_for_cast(unit, skill, &row, level)
    }

    pub(super) fn fire_ranged_attack_event(&mut self, unit: UnitId) {
        if self.esr_combat() {
            self.fire_used_event(unit, EVENT_RANGED_ATTACK);
        }
    }

    fn fire_used_event(&mut self, unit: UnitId, event: u8) {
        let other = self.u(unit).target.map_or(skill_sor::Other::None, skill_sor::Other::Unit);
        self.dispatch_sorc_events(event, unit, other, None);
    }

    pub(super) fn frenzy_speed(&self, player: UnitId, skill: i32, table: &crate::monster::sequences::SeqTable, rate: i32) -> i32 {
        if skill != FRENZY || !self.esr_combat() {
            return rate;
        }
        let events: Vec<bool> = table.rows.iter().map(|row| row.event != 0).collect();
        faster_sequence(&events, table.counter1 << 8, rate, self.u(player).stat(FRENZY_FRAMES))
    }

    /// The `petmax` formula of a summon skill allows none (petmax-lock).
    pub(super) fn summon_locked(&mut self, unit: UnitId, skill: i32, level: i32, row: &SkillRow) -> bool {
        self.esr_combat() && self.u(unit).kind == UNIT_PLAYER && row.petmax != -1 && self.skill_calc_value(unit, row.petmax, skill, level) <= 0
    }

    pub(crate) fn poison_immune(&self, unit: UnitId) -> bool {
        self.esr_combat() && self.u(unit).state(STATE_POISON_IMMUNITY)
    }

    /// No damage lowers the unit's life. A skill's life cost still does.
    pub(crate) fn invincible(&self, unit: UnitId) -> bool {
        self.esr_combat() && self.u(unit).state(STATE_INVINCIBLE)
    }

    pub(super) fn death_costs_no_experience(&self, victim: UnitId) -> bool {
        self.esr_combat() && SAFE_LEVELS.contains(&self.unit_level_id(victim))
    }

    /// The result flag that hides a hit from kill and damage events. ESR counts holy aura, Iron Maiden and
    /// Attacker Takes Damage kills (soft-hit-removal).
    pub(super) fn soft_hit(&self) -> u16 {
        if self.esr_combat() { 0 } else { 0x20 }
    }

    /// Player monsters have a player's resistance limits, without the difficulty penalty.
    pub(crate) fn caps_summon_resistance(&self, unit: UnitId) -> bool {
        if !self.esr_combat() || self.u(unit).kind != UNIT_MONSTER || self.stat_rules(unit).class.align != 1 {
            return false;
        }
        let (class, stat) = UNCAPPED_SUMMON;
        !(self.u(unit).class_id == class && self.owning_player(unit).is_some_and(|owner| self.u(owner).stat(stat) != 0))
    }

    /// The curse a new one from `caster` replaces or refreshes.
    pub(crate) fn curse_to_replace(&self, caster: UnitId, target: UnitId, state: u32) -> Option<usize> {
        let states = &self.u(target).states;
        if !self.esr_combat() {
            return states.by_flags(0x20);
        }
        let curses = || states.lists.iter().enumerate().filter(|(_, l)| l.flags & 0x20 != 0);
        if let Some((same, _)) = curses().rfind(|(_, l)| l.state == state) {
            return Some(same);
        }
        let room = 1 + self.u(caster).stat(EXTRA_CURSES).max(0) as usize;
        // Lists are attached in order, so the first is the oldest.
        if curses().count() < room { None } else { curses().next().map(|(index, _)| index) }
    }

    /// Make the target bleed for a share of the physical damage left after resistance.
    pub(crate) fn esr_bleed(&mut self, attacker: UnitId, target: UnitId, physical: i32) {
        if !self.esr_combat() || physical <= 0 || attacker as usize >= self.st.units.len() {
            return;
        }
        let unit = self.u(attacker);
        let (min, max, length) = (unit.stat(BLEED_MIN), unit.stat(BLEED_MAX), unit.stat(BLEED_LENGTH));
        if min <= 0 || length <= 0 {
            return;
        }
        let sources = self.bleed_sources(attacker);
        let percent = if max >= min { min + (self.um(attacker).seed.draw() % (max - min + 1) as u32) as i32 } else { min };
        let Some((rate, frames)) = bleed(physical, percent, length, sources) else { return };
        let args = StateArgs { unit: attacker, target, skill: 0, skill_level: rate, duration_frames: frames, stat: stat::HPREGEN, skill_calc: -rate, state: STATE_BLEED };
        self.set_state_with_expiry_list(args, Expire::Default);
    }

    /// Worn items and states that carry a bleed length of their own.
    fn bleed_sources(&self, unit: UnitId) -> i32 {
        let u = self.u(unit);
        let states = u.states.lists.iter().filter(|list| list.base(BLEED_LENGTH) > 0).count();
        states as i32 + u.bleed_sources
    }

    pub(crate) fn esr_hit_chance(&self, attacker: UnitId, defender: UnitId, rating: i32, armor: i32) -> Option<i32> {
        if !self.esr_combat() {
            return None;
        }
        let hostile = self.u(attacker).kind == UNIT_MONSTER && !self.is_players_minion(attacker);
        let ours = self.u(defender).kind == UNIT_PLAYER || self.u(defender).kind == UNIT_MONSTER && self.is_players_minion(defender);
        Some(hit_chance(rating, armor, hostile && ours))
    }

    /// The percent of physical damage a critical hit of `unit` deals, 200 without ESR's stat.
    pub(crate) fn critical_percent(&self, unit: UnitId) -> i32 {
        if !self.esr_combat() {
            return 200;
        }
        let bonus = missile_owner(self.st, unit).map_or(0, |u| u.stat(CRITICAL_DAMAGE));
        (200 + i64::from(bonus)).clamp(0, MAX_CRITICAL_PERCENT) as i32
    }

    /// The life a Crushing Blow takes. `divisor` is the original's, already doubled for a ranged hit.
    pub(super) fn esr_crushing_blow(&self, attacker: UnitId, target: UnitId, divisor: i32, ranged: bool) -> i32 {
        let share = if self.u(target).kind != UNIT_MONSTER || self.ass_is_hireling(target) {
            50
        } else if self.marked_boss(target) || self.check_monster_type(target, montype::SUPERUNIQUE) {
            16
        } else if self.check_monster_type(target, montype::UNIQUE) {
            25
        } else {
            50
        };
        let effect = 100 + self.u(attacker).stat(CRUSHING_EFFECT).max(-100);
        // A ranged hit is as strong as a melee hit.
        let divisor = i64::from(if ranged { (divisor / 2).max(1) } else { divisor });
        let scaled = ((divisor * 100 + share / 2) / share).max(1);
        let mut life = i64::from(self.u(target).stat(stat::HITPOINTS)) / scaled;
        let resist = i64::from(self.u(target).stat(crate::monster::defense::stat::DAMAGERESIST).clamp(0, 100));
        life -= life * resist / 100;
        (life * i64::from(effect) / 100).clamp(0, i32::MAX.into()) as i32
    }

    /// The percent of the cast animation's speed.
    pub(super) fn cast_rate(&self, player: UnitId) -> i32 {
        let faster = self.u(player).stat(anim::DIMINISHED_STATS[2].0);
        if self.esr_combat() { cast_rate(faster) } else { (100 + anim::diminished(2, faster)).min(0xAF) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_rate_follows_the_raised_cap_and_the_mirrored_penalty() {
        assert_eq!([0, 200, 500, 5000].map(cast_rate), [100, 175, 196, 196]);
        assert_eq!([-50, -120, -300, -9000].map(cast_rate), [65, 40, 15, 15]);
    }

    #[test]
    fn a_bleed_averages_its_lengths_and_adds_its_percents() {
        // One item with 40 percent over 100 frames: 40 percent of the hit in all.
        assert_eq!(bleed(25_600, 40, 100, 1), Some((102, 100)));
        // Two of them bleed twice as hard for the same time.
        assert_eq!(bleed(25_600, 80, 200, 2), Some((204, 100)));
        assert_eq!((bleed(1, 1, 100, 1), bleed(25_600, 40, 1, 2)), (None, None));
    }

    #[test]
    fn critical_damage_does_not_wrap() {
        assert_eq!([critical_damage(1000, 200), critical_damage(1000, 350), critical_damage(i32::MAX, 400)], [2000, 3500, i32::MAX]);
    }
}

impl crate::monster::live::Area {
    /// Once a frame, Energy Shield pays for the life its players are about to lose.
    pub(crate) fn shield_player_drains(&mut self) {
        let frame = self.st.frame;
        let shielded: Vec<UnitId> = self.st.units.iter()
            .filter(|u| u.client.is_some() && u.kind == UNIT_PLAYER && u.stat(SHIELD_DRAINS) > 0)
            .filter(|u| self.st.combat.shielded_drains.get(&u.id).is_none_or(|(at, _)| *at != frame))
            .map(|u| u.id).collect();
        for unit in shielded {
            let saved = self.with_ctx(|ctx| if ctx.esr_combat() { ctx.shield_drain(unit) } else { 0 });
            self.st.combat.shielded_drains.insert(unit, (frame, saved));
        }
    }
}

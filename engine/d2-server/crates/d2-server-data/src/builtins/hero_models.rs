//! Off-by-default `hero-models` builtin: tells the players of a game which other model each hero has. The server only
//! passes ids on; whether a model exists and fits is up to each player's own files.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use d2_mod::net::builtin_wire::hero_models::{decode_choice, encode_wears};
use d2_mod::{LogLevel, ModContext, ModNetTarget, ModPlugin, ModResult, PluginMetadata};

use super::BuiltinConfigStore;
use super::player_pages::RateLimiter;

pub const HERO_MODELS_NAME: &str = "hero-models";
/// Heroes remembered; past that the one that spoke longest ago is forgotten.
const HEROES_MAX: usize = 256;

struct Hero {
    model: Option<String>,
    limiter: RateLimiter,
    spoke: u64,
}

#[derive(Default)]
struct Heroes(BTreeMap<u32, Hero>);

impl Heroes {
    /// The frames that answer a choice: what everybody wears for the sender, and the sender's model for the rest.
    fn choose(&mut self, sender: u32, model: Option<String>, now_ms: u64) -> Vec<(ModNetTarget, Vec<u8>)> {
        if self.0.len() >= HEROES_MAX && !self.0.contains_key(&sender) {
            let oldest = self.0.iter().min_by_key(|(_, hero)| hero.spoke).map(|(&unit, _)| unit);
            oldest.map(|unit| self.0.remove(&unit));
        }
        let hero = self.0.entry(sender).or_insert_with(|| Hero { model: None, limiter: RateLimiter::new(6, 1), spoke: 0 });
        if !hero.limiter.allow(now_ms) {
            return Vec::new();
        }
        hero.spoke = now_ms;
        hero.model.clone_from(&model);
        // To all, so that a hero who goes back to the class's own model, or who takes over an old unit id, is right too.
        let mut frames = vec![(ModNetTarget::Broadcast, encode_wears(sender, model.as_deref()))];
        let others = self.0.iter().filter(|(unit, hero)| **unit != sender && hero.model.is_some());
        frames.extend(others.map(|(&unit, hero)| (ModNetTarget::Player(sender), encode_wears(unit, hero.model.as_deref()))));
        frames
    }
}

struct HeroModelsPlugin {
    store: Arc<BuiltinConfigStore>,
    heroes: Heroes,
    started: Instant,
}

impl ModPlugin for HeroModelsPlugin {
    fn metadata(&self) -> PluginMetadata {
        let mut meta = PluginMetadata::new(HERO_MODELS_NAME, "Hero Models", "1.0.0");
        meta.required = false;
        meta.description = "Shows the players of a game the model each of them chose.".to_owned();
        meta
    }

    fn on_enable(&mut self, _ctx: &mut ModContext) -> ModResult<()> {
        Ok(())
    }

    fn on_net_message(&mut self, ctx: &mut ModContext, sender_id: u32, channel_id: u16, payload: &[u8]) -> ModResult<()> {
        if !self.store.is_enabled(ctx.plugin_id().as_str(), HERO_MODELS_NAME) {
            return Ok(());
        }
        let Some(model) = decode_choice(payload) else { return Ok(()) };
        let now_ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        for (target, frame) in self.heroes.choose(sender_id, model, now_ms) {
            if let Err(error) = ctx.send_mod_message_on_channel(target, channel_id, &frame) {
                ctx.log(LogLevel::Warn, &format!("hero models: {error}"));
            }
        }
        Ok(())
    }
}

pub(super) fn create(store: Arc<BuiltinConfigStore>) -> Box<dyn ModPlugin> {
    Box::new(HeroModelsPlugin { store, heroes: Heroes::default(), started: Instant::now() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newcomer_learns_the_models_of_all_and_all_learn_his() {
        let mut heroes = Heroes::default();
        let knight = || Some("knight".to_owned());
        heroes.choose(1, knight(), 0);
        heroes.choose(2, None, 0);
        let frames = heroes.choose(3, Some("thief".into()), 0);
        assert_eq!(frames, [
            (ModNetTarget::Broadcast, encode_wears(3, Some("thief"))),
            (ModNetTarget::Player(3), encode_wears(1, Some("knight"))),
        ]);
        heroes.choose(1, None, 10);
        assert_eq!(heroes.choose(2, None, 10).len(), 2, "only the thief is left to tell");
    }

    #[test]
    fn a_flood_is_dropped_and_the_table_stays_small() {
        let mut heroes = Heroes::default();
        let answered = (0..100).filter(|_| !heroes.choose(1, Some("knight".into()), 5).is_empty()).count();
        assert_eq!(answered, 6);
        for unit in 2..2000 {
            heroes.choose(unit, Some("knight".into()), 5 + u64::from(unit));
        }
        assert_eq!(heroes.0.len(), HEROES_MAX);
        assert!(!heroes.0.contains_key(&1) && heroes.0.contains_key(&1999));
    }
}

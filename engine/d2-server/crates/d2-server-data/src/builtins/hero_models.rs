//! Off-by-default `hero-models` builtin: tells the players of a game which other model each hero has. The server only
//! passes ids on and keeps them in the heroes' saves; whether a model exists and fits is up to each player's own files.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use d2_mod::net::builtin_wire::hero_models::{decode_choice, decode_wish, encode_wears, encode_yours};
use d2_mod::hero_models::valid_id;
use d2_mod::{CharacterLoad, CharacterSave, HookFlow, LogLevel, ModContext, ModNetTarget, ModPlugin, ModResult, Phase, PluginMetadata};

use super::BuiltinConfigStore;
use super::player_pages::RateLimiter;

pub const HERO_MODELS_NAME: &str = d2_mod::hero_models::BUILTIN;
/// Heroes remembered; past that the one that spoke longest ago is forgotten.
const HEROES_MAX: usize = 256;

struct Hero {
    model: Option<String>,
    /// The player chose once, now or in an earlier game.
    chosen: bool,
    limiter: RateLimiter,
    spoke: u64,
}

#[derive(Default)]
struct Heroes(BTreeMap<u32, Hero>);

impl Heroes {
    fn hero(&mut self, unit: u32) -> &mut Hero {
        if self.0.len() >= HEROES_MAX && !self.0.contains_key(&unit) {
            let oldest = self.0.iter().min_by_key(|(_, hero)| hero.spoke).map(|(&unit, _)| unit);
            oldest.map(|unit| self.0.remove(&unit));
        }
        self.0.entry(unit).or_insert_with(|| Hero { model: None, chosen: false, limiter: RateLimiter::new(6, 1), spoke: 0 })
    }

    /// The hero of this unit came with this in his save.
    fn load(&mut self, unit: u32, kept: Option<&str>, now_ms: u64) {
        self.0.remove(&unit);
        let Some(kept) = kept else { return };
        let hero = self.hero(unit);
        (hero.model, hero.chosen, hero.spoke) = (Some(kept.to_owned()).filter(|id| valid_id(id)), true, now_ms);
    }

    /// What his save keeps: an empty text is the class's own model, chosen.
    fn kept(&self, unit: u32) -> Option<String> {
        self.0.get(&unit).filter(|hero| hero.chosen).map(|hero| hero.model.clone().unwrap_or_default())
    }

    /// The wish counts for a hero who never chose. The player hears which model it is.
    fn wish(&mut self, sender: u32, model: Option<String>, now_ms: u64) -> Vec<(ModNetTarget, Vec<u8>)> {
        let model = self.0.get(&sender).filter(|hero| hero.chosen).map_or(model, |hero| hero.model.clone());
        let mut frames = self.choose(sender, model.clone(), now_ms);
        if !frames.is_empty() {
            frames.push((ModNetTarget::Player(sender), encode_yours(model.as_deref())));
        }
        frames
    }

    /// The frames that answer a choice: what everybody wears for the sender, and the sender's model for the rest.
    fn choose(&mut self, sender: u32, model: Option<String>, now_ms: u64) -> Vec<(ModNetTarget, Vec<u8>)> {
        let hero = self.hero(sender);
        if !hero.limiter.allow(now_ms) {
            return Vec::new();
        }
        hero.spoke = now_ms;
        hero.chosen = true;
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
    heroes: Arc<Mutex<Heroes>>,
    started: Instant,
}

fn lock(heroes: &Mutex<Heroes>) -> MutexGuard<'_, Heroes> {
    heroes.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ms_since(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl ModPlugin for HeroModelsPlugin {
    fn metadata(&self) -> PluginMetadata {
        let mut meta = PluginMetadata::new(HERO_MODELS_NAME, "Hero Models", "1.0.0");
        meta.required = false;
        meta.description = "Shows the players of a game the model each of them chose.".to_owned();
        meta
    }

    fn on_enable(&mut self, ctx: &mut ModContext) -> ModResult<()> {
        if !self.store.is_enabled(ctx.plugin_id().as_str(), HERO_MODELS_NAME) {
            return Ok(());
        }
        let (heroes, started) = (Arc::clone(&self.heroes), self.started);
        ctx.register_hook::<CharacterLoad, _>(Phase::After, 0, move |hero| {
            lock(&heroes).load(hero.unit_id, hero.stored.get(HERO_MODELS_NAME).map(String::as_str), ms_since(started));
            HookFlow::Continue
        });
        let heroes = Arc::clone(&self.heroes);
        ctx.register_hook::<CharacterSave, _>(Phase::After, 0, move |hero| {
            if let Some(model) = lock(&heroes).kept(hero.unit_id) {
                hero.stored.insert(HERO_MODELS_NAME.to_owned(), model);
            }
            HookFlow::Continue
        });
        Ok(())
    }

    fn on_net_message(&mut self, ctx: &mut ModContext, sender_id: u32, channel_id: u16, payload: &[u8]) -> ModResult<()> {
        if !self.store.is_enabled(ctx.plugin_id().as_str(), HERO_MODELS_NAME) {
            return Ok(());
        }
        let now_ms = ms_since(self.started);
        let frames = match (decode_choice(payload), decode_wish(payload)) {
            (Some(model), _) => lock(&self.heroes).choose(sender_id, model, now_ms),
            (_, Some(model)) => lock(&self.heroes).wish(sender_id, model, now_ms),
            _ => return Ok(()),
        };
        for (target, frame) in frames {
            if let Err(error) = ctx.send_mod_message_on_channel(target, channel_id, &frame) {
                ctx.log(LogLevel::Warn, &format!("hero models: {error}"));
            }
        }
        Ok(())
    }
}

pub(super) fn create(store: Arc<BuiltinConfigStore>) -> Box<dyn ModPlugin> {
    Box::new(HeroModelsPlugin { store, heroes: Arc::default(), started: Instant::now() })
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
    fn the_save_of_a_hero_goes_before_what_the_client_remembers() {
        let mut heroes = Heroes::default();
        heroes.load(1, None, 0);
        assert_eq!(heroes.kept(1), None, "nothing to keep before a choice");
        let frames = heroes.wish(1, Some("knight".into()), 0);
        assert_eq!(frames.last().unwrap().1, encode_yours(Some("knight")));
        assert_eq!(heroes.kept(1).as_deref(), Some("knight"));
        heroes.choose(1, None, 10);
        let kept = heroes.kept(1);
        // The next game, with an old memory on the client.
        heroes.load(2, kept.as_deref(), 20);
        assert_eq!(heroes.wish(2, Some("knight".into()), 20).last().unwrap().1, encode_yours(None));
        heroes.load(3, Some("../up"), 20);
        assert_eq!(heroes.kept(3).as_deref(), Some(""));
        // The unit id of one who left goes to another.
        heroes.load(1, None, 30);
        assert_eq!(heroes.kept(1), None);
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

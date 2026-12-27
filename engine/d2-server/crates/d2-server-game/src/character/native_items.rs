//! Native item sections for live admission and writeback. The game owns item units and
//! snapshots, while the shared save layouts own the bit stream and the edition-specific tail.

use std::{
    io,
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

use d2_gs::d2gs_messages::ServerMessage;
use d2_items::{
    d2r_item_codec::{d2r_from_item, item_from_d2r},
    item_codec::{MODE_SOCKETED, MODE_STORED},
};
use d2_save::{
    character::SavedItem,
    d2r::D2rSave,
    layout::{
        d2r_head::Merc,
        d2r_item_lists::{Corpse, GolemSection, ItemList, Record},
    },
};
use d2_tables::SaveTables;

use super::{live_world::{LivePlayer, LiveSave}, native_write::encode_save};
use crate::{
    later::MANY_ITEMS,
    seed::streams::UnitType,
    item::{
        generate::{Item, mode},
        ground::{Loot, LootData},
        native,
        pickup::Inventory,
        tables::ItemTables,
    },
    monster::live::{
        Area,
        combat::merc_load::MercSaveData,
    },
};

/// The save version the tables' profile reads and writes.
fn version(tables: &dyn SaveTables) -> u32 {
    d2_save::d2r::save_version(tables.data_profile())
}
use crate::monster::live::combat::esr_pets;

const MERC_DEAD: u32 = 1 << 16;

fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

#[derive(Clone, Debug)]
pub(crate) struct NativeItems {
    pub(super) stash_source: Option<(Arc<d2_tables::TxtSaveTables>, Arc<D2rSave>)>,
    edition: u8,
    class: u8,
    pub(super) player: Arc<Vec<SavedItem>>,
    /// The player's items, placed beside the game. The admission takes them.
    pub(crate) placed: Option<Arc<Mutex<Option<Placed>>>>,
    corpse: Option<Vec<SavedItem>>,
    mercenary: bool,
    equipment: Vec<SavedItem>,
    golem: Option<SavedItem>,
    /// ESR's saved pets, after the last section.
    pub(super) pets: Vec<u8>,
}

pub(super) fn read_record(record: &Record, filler: bool, tables: &dyn SaveTables) -> io::Result<SavedItem> {
    let (item, d2r) = item_from_d2r(&record.item, tables).map_err(invalid)?;
    let pad_bits = record.item.pad_bits;
    if (item.mode == MODE_SOCKETED) != filler
        || (filler && !record.socketed.is_empty())
        || item.ext.as_ref().map_or(0, |e| e.n_socketed as usize) != record.socketed.len()
    {
        return Err(invalid("invalid native socket tree"));
    }
    if item.mode == MODE_STORED && !matches!(item.page, 1 | 4 | 5 | 6 | 7) {
        return Err(invalid("native item outside backpack, cube, stash or extra page"));
    }
    if d2r_from_item(&item, &d2r, pad_bits, version(tables), tables).map_err(invalid)? != record.item {
        return Err(invalid("native item cannot be represented losslessly"));
    }
    let socketed = record.socketed.iter().map(|r| read_record(r, true, tables)).collect::<io::Result<_>>()?;
    Ok(SavedItem { item, pad_bits, d2r, socketed })
}

pub(crate) fn load(save: &D2rSave, tables: &dyn SaveTables) -> io::Result<NativeItems> {
    if save.version() != version(tables)
        || save.items.corpses.corpses.len() > 1
        || usize::from(save.items.corpses.count) != save.items.corpses.corpses.len()
    {
        return Err(invalid("expected a v105 save with at most one corpse"));
    }
    let list = |list: &ItemList| -> io::Result<Vec<SavedItem>> {
        if usize::from(list.count) != list.items.len() {
            return Err(invalid("native item count mismatch"));
        }
        list.items.iter().map(|r| read_record(r, false, tables)).collect()
    };
    let tail = save.items.tail.as_ref();
    let equipment = tail.and_then(|t| t.mercenary.items.as_ref());
    if save.expansion() != tail.is_some() || (save.expansion() && save.has_mercenary()) != equipment.is_some() {
        return Err(invalid("native item sections disagree with character header"));
    }
    Ok(NativeItems {
        stash_source: None,
        edition: save.game_version(),
        class: save.class(),
        placed: None,
        player: Arc::new(list(&save.items.player)?),
        corpse: save.items.corpses.corpses.first().map(|body| list(&body.items)).transpose()?,
        mercenary: save.has_mercenary(),
        equipment: equipment.map(list).transpose()?.unwrap_or_default(),
        golem: tail.and_then(|t| t.golem.item.as_ref()).map(|r| read_record(r, false, tables)).transpose()?,
        pets: if esr_pets::is_block(&save.items.trailing) { save.items.trailing.clone() } else { Vec::new() },
    })
}

impl NativeItems {
    /// Check every placement in an isolated item area before allocating shared GUIDs,
    /// advancing the game's random stream or announcing the player to other clients.
    pub(super) fn preflight(&self, area: &Area, player: &LivePlayer, class: u8, placed: bool) -> io::Result<()> {
        if self.class != class || (self.edition != 1) != area.st.rules.expansion || player.expansion != area.st.rules.expansion {
            return Err(invalid("native inventory owner or expansion mismatch"));
        }
        if self.mercenary != player.hireling.is_some()
            || (player.expansion
                && player
                    .hireling
                    .as_ref()
                    .is_some_and(|saved| area.plan_hireling(saved, player.act).is_none_or(|plan| plan.level.is_none())))
        {
            return Err(invalid("native hireling cannot be restored"));
        }
        if self.golem.is_some() && !player.skills.iter().any(|&(id, level)| id == area.iron_golem() && level > 0) {
            return Err(invalid("native golem item without Iron Golem skill"));
        }
        let data = &area.st.loot.as_ref().ok_or_else(|| invalid("missing native loot tables"))?.data;
        let mut probe = Loot::new(Arc::clone(data), 1);
        if !placed {
            self.restore_player(&mut probe, 0, player.gold, 1)?;
        }
        self.restore_corpse(&mut probe, 0, 2)?;
        self.restore_merc(&mut probe, 0, 3)?;
        self.restore_golem(&mut probe)?;
        Ok(())
    }

    /// Place the hero's items beside the game, with item IDs that the game set aside for them.
    pub(crate) fn place(&self, desk: &Desk, gold: i32, owner: u32) -> io::Result<Placed> {
        let mut loot = Loot::new(Arc::clone(&desk.data), desk.first_guid | 1);
        let guids = crate::unit_guids::UnitGuids::default();
        guids.set(UnitType::Item, desk.first_guid.wrapping_sub(1));
        loot.guids = Some(guids);
        loot.runtime_profile = desk.runtime_profile;
        loot.current_frame = desk.frame;
        let messages = self.restore_player(&mut loot, 0, gold, owner)?;
        // An ID beyond those set aside may belong to another item of the game.
        let used = loot.guids.as_ref().map_or(0, |guids| guids.last(UnitType::Item));
        if used >= desk.first_guid + self.guids_needed() {
            return Err(invalid("the hero's items need more item IDs than were set aside"));
        }
        let inventory = std::mem::take(loot.inventory(0));
        let ordered = Arc::new(native::ordered(&inventory.items, inventory.primary_weapon));
        let items = Items::new(&loot.data, Arc::clone(&ordered));
        items.get().map_err(invalid)?;
        Ok(Placed { inventory, timers: loot.replenish_timers, frame: desk.frame, messages, arrived: Arrived { items, ordered } })
    }

    pub(super) fn take_placed(&self) -> Option<Placed> {
        self.placed.as_ref()?.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    /// How many item IDs the hero's own items need.
    pub(crate) fn guids_needed(&self) -> u32 {
        self.player.iter().map(|item| 1 + item.socketed.len() as u32).sum()
    }

    pub(crate) fn is_large(&self) -> bool {
        self.player.len() >= MANY_ITEMS
    }

    fn restore_list(&self, loot: &mut Loot, client: usize, gold: i32, owner: u32, records: &[SavedItem]) -> io::Result<()> {
        loot.set_native_inventory_owner(client, self.class, self.edition).ok_or_else(|| invalid("missing native inventory grid"))?;
        loot.inventory(client).native = true;
        let data = Arc::clone(&loot.data);
        let trees: Vec<_> = records.iter().map(SavedItem::tree).collect();
        let reported = loot.unported.len();
        let restored = loot.restore_loaded(client, &trees, gold, owner);
        if loot.unported.len() != reported || restored.len() != records.len() {
            return Err(invalid("incomplete native inventory placement"));
        }
        native::bind(&data.tables, &mut loot.inventory(client).items, records).map_err(invalid)
    }

    pub(super) fn restore_player(&self, loot: &mut Loot, client: usize, gold: i32, owner: u32) -> io::Result<Vec<ServerMessage>> {
        self.restore_list(loot, client, gold, owner, &self.player)?;
        let reported = loot.unported.len();
        let messages_span = crate::stall_profile::span("hero messages");
        let messages = loot.updated_item_messages(client, owner);
        drop(messages_span);
        if loot.unported.len() != reported {
            return Err(invalid("native inventory cannot be sent to the player"));
        }
        loot.finish_item_updates();
        Ok(messages)
    }

    pub(super) fn has_corpse(&self) -> bool {
        self.corpse.is_some()
    }

    pub(super) fn restore_corpse(&self, loot: &mut Loot, client: usize, guid: u32) -> io::Result<Vec<Vec<u8>>> {
        let Some(records) = &self.corpse else { return Ok(Vec::new()) };
        let mut body = Inventory::default();
        body.client = client;
        body.player_guid = guid;
        body.skills = crate::item::stack::DEFAULT_ITEM_SKILLS.to_vec();
        let player = std::mem::replace(loot.inventory(client), body);
        let result = self.restore_list(loot, client, 0, guid, records);
        let body = std::mem::replace(loot.inventory(client), player);
        result?;
        Ok(loot.register_loaded_body(client, guid, body))
    }

    pub(super) fn restore_merc(&self, loot: &mut Loot, client: usize, guid: u32) -> io::Result<()> {
        if self.equipment.is_empty() {
            return Ok(());
        }
        let trees: Vec<_> = self.equipment.iter().map(SavedItem::tree).collect();
        let reported = loot.unported.len();
        loot.restore_hireling_items(client, guid, &trees, None);
        if loot.unported.len() != reported {
            return Err(invalid("incomplete native hireling placement"));
        }
        let merc = loot.hirelings.iter_mut().find(|h| h.guid == guid).ok_or_else(|| invalid("missing native hireling"))?;
        native::bind(&loot.data.tables, &mut merc.inventory.items, &self.equipment).map_err(invalid)
    }

    pub(super) fn restore_golem(&self, loot: &mut Loot) -> io::Result<Option<u32>> {
        let Some(saved) = &self.golem else { return Ok(None) };
        let guid = loot.restore_golem_item(&saved.tree(), (0, 0), None).ok_or_else(|| invalid("invalid native golem item"))?;
        let root = loot.items.iter_mut().find(|g| g.item.guid == guid).ok_or_else(|| invalid("missing native golem item"))?;
        native::bind(&loot.data.tables, std::slice::from_mut(&mut root.item), std::slice::from_ref(saved)).map_err(invalid)?;
        Ok(Some(guid))
    }

    pub(super) fn pets_restored(&self, area: &Area, client: usize) -> bool {
        (!self.mercenary || self.edition == 1 || area.merc_save_data(client).is_some())
            && (self.golem.is_none() || area.golem_save_item(client).is_some())
    }
}

/// What placing items needs of the game.
pub struct Desk {
    pub(super) data: Arc<LootData>,
    pub(super) first_guid: u32,
    pub(super) runtime_profile: Option<crate::RuntimeProfile>,
    pub(super) frame: u32,
}

/// A hero's items as the game holds them, ready to go in.
#[derive(Clone, Debug)]
pub struct Placed {
    inventory: Inventory,
    timers: std::collections::BTreeMap<u32, u32>,
    frame: u32,
    messages: Vec<ServerMessage>,
    pub(super) arrived: Arrived,
}

/// The items a hero came with, in the order of its save.
#[derive(Clone, Debug)]
pub(crate) struct Arrived {
    pub(super) items: Items,
    pub(super) ordered: Arc<Vec<Item>>,
}

impl Placed {
    /// Hand the items to the player `client`, and return what tells the player of them.
    pub(super) fn install(self, loot: &mut Loot, client: usize) -> Vec<ServerMessage> {
        let waited = loot.current_frame.wrapping_sub(self.frame);
        loot.replenish_timers.extend(self.timers.into_iter().map(|(guid, due)| (guid, due.wrapping_add(waited))));
        let mut inventory = self.inventory;
        inventory.client = client;
        inventory.expansion = loot.inventory(client).expansion;
        *loot.inventory(client) = inventory;
        self.messages
    }
}

/// The carried items of one instant. Many of them take long to turn into their saved form, so whoever writes the hero
/// does that, away from the game's frame.
#[derive(Clone)]
pub(crate) struct Items(Arc<ItemsCell>);

struct ItemsCell {
    live: Mutex<Option<(Arc<LootData>, Arc<Vec<Item>>)>>,
    saved: OnceLock<Result<Vec<SavedItem>, String>>,
}

impl Items {
    fn new(data: &Arc<LootData>, items: Arc<Vec<Item>>) -> Self {
        Self(Arc::new(ItemsCell { live: Mutex::new(Some((Arc::clone(data), items))), saved: OnceLock::new() }))
    }

    pub(super) fn get(&self) -> Result<&[SavedItem], String> {
        let saved = self.0.saved.get_or_init(|| {
            let _span = crate::stall_profile::span("items convert");
            let live = self.0.live.lock().unwrap_or_else(PoisonError::into_inner).take();
            let (data, items) = live.ok_or("the carried items were taken")?;
            inventory(&data.tables, &items)
        });
        saved.as_deref().map_err(Clone::clone)
    }
}

impl PartialEq for Items {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.get() == other.get()
    }
}

impl std::fmt::Debug for Items {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Body {
    guid: u32,
    x: u32,
    y: u32,
    items: Vec<SavedItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Snapshot {
    player: Items,
    /// Many items: write this hero beside the game.
    pub(crate) large: bool,
    corpse: Option<Body>,
    merc: Option<MercSaveData>,
    equipment: Vec<SavedItem>,
    golem: Option<SavedItem>,
    pets: Option<Vec<u8>>,
}

fn inventory(tables: &ItemTables, items: &[Item]) -> Result<Vec<SavedItem>, String> {
    items
        .iter()
        .map(|item| {
            if !matches!(item.mode, mode::CONTAINER | mode::EQUIPMENT | mode::CURSOR | mode::BELT)
                || (item.mode == mode::CONTAINER
                    && !matches!(item.page, 0 | 3 | 4)
                    && !tables.inventory_grids.is_extra_page(item.page))
            {
                return Err("unrepresentable native inventory placement".into());
            }
            native::snapshot(tables, item)
        })
        .collect()
}

/// The carried items of a capture: a copy of the live ones, or the ones that came with the hero just now.
pub(super) enum Carried {
    Copy(Arc<Vec<Item>>),
    Ready(Items),
}

pub(super) fn capture(area: &Area, client: usize, player: Carried, body: Option<(u32, (i32, i32))>, pets: Option<Vec<u8>>) -> Result<Snapshot, String> {
    let loot = area.st.loot.as_ref().ok_or("missing native item state")?;
    let tables = &loot.data.tables;
    if !loot.inventories.iter().any(|inv| inv.client == client && inv.native && !inv.trade.native_restore_failed) {
        return Err("native inventory is missing or incomplete".into());
    }
    if body.is_none() && loot.corpses.iter().any(|b| b.owner_client == client && !b.inventory.items.is_empty()) {
        return Err("native corpse has no live placement".into());
    }
    let corpse = if let Some((guid, (x, y))) = body {
        let body = loot.corpses.iter().find(|body| body.guid == guid).ok_or("missing native corpse inventory")?;
        let items = native::ordered(&body.inventory.items, body.inventory.primary_weapon);
        Some(Body { guid, x: x as u32, y: y as u32, items: inventory(tables, &items)? })
    } else {
        None
    };
    let merc = area.merc_save_data(client);
    if loot.hirelings.iter().any(|h| h.owner_client == client && !h.inventory.items.is_empty() && merc.is_none_or(|m| m.guid != h.guid)) {
        return Err("native equipment has no live hireling".into());
    }
    let equipment = if let Some(h) = merc.and_then(|m| loot.hirelings.iter().find(|h| h.guid == m.guid)) {
        inventory(tables, &native::ordered(&h.inventory.items, h.inventory.primary_weapon))?
    } else {
        Vec::new()
    };
    let (player, large) = match player {
        Carried::Ready(items) => (items, true),
        Carried::Copy(items) => {
            let large = items.len() >= MANY_ITEMS;
            let items = Items::new(&loot.data, items);
            if !large {
                items.get()?;
            }
            (items, large)
        }
    };
    Ok(Snapshot {
        player,
        large,
        corpse,
        merc,
        equipment,
        golem: area.golem_save_item(client).map(|item| native::snapshot(tables, item)).transpose()?,
        pets,
    })
}

pub(super) fn record(saved: &SavedItem, tables: &dyn SaveTables) -> io::Result<Record> {
    let item = d2r_from_item(&saved.item, &saved.d2r, saved.pad_bits, version(tables), tables).map_err(invalid)?;
    let (decoded, data) = item_from_d2r(&item, tables).map_err(invalid)?;
    if decoded != saved.item || data != saved.d2r {
        return Err(invalid(format!("native item {} loses fields or exceeds a field width", saved.item.code_str())));
    }
    let socketed = saved.socketed.iter().map(|s| record(s, tables)).collect::<io::Result<_>>()?;
    Ok(Record { item, socketed })
}

pub(super) fn list(items: &[SavedItem], tables: &dyn SaveTables) -> io::Result<ItemList> {
    let count = u16::try_from(items.len()).map_err(invalid)?;
    let items = items.iter().map(|item| record(item, tables)).collect::<io::Result<_>>()?;
    Ok(ItemList { count, items })
}

fn snapshot(live: &LiveSave) -> io::Result<&Snapshot> {
    live.native_items.as_ref().ok_or_else(|| invalid("missing native inventory snapshot"))?.as_ref().map_err(invalid)
}

/// Refuse an incomplete inventory before retaining the live admission baseline.
pub fn validate(live: &LiveSave) -> io::Result<()> {
    snapshot(live)?.player.get().map(|_| ()).map_err(invalid)
}

/// Write only changed sections. Preserve the loaded body's position and unknown word when
/// it was relocated to town on admission, and retain every unrelated hireling flag.
pub(crate) fn apply(save: &mut D2rSave, baseline: &LiveSave, live: &LiveSave, tables: &dyn SaveTables) -> io::Result<()> {
    if save.version() != version(tables) {
        return Err(invalid("expected a v105 save"));
    }
    if live.carried.is_some() || live.corpse.is_some() || live.pets.is_some() {
        return Err(invalid("classic item sections on a native character"));
    }
    if baseline.native_items.is_none() && live.native_items.is_none() {
        return Ok(());
    }
    let (before, now) = (snapshot(baseline)?, snapshot(live)?);
    let (carried, first) = (now.player.get().map_err(invalid)?, before.player.get().map_err(invalid)?);
    // The save itself says what is stored: a pet that could not come back must not stay in it.
    let trailing = &save.items.trailing;
    let pets = now.pets.as_ref().filter(|pets| *pets != trailing && (trailing.is_empty() || esr_pets::is_block(trailing)));
    if before == now && pets.is_none() {
        return Ok(());
    }
    let mut next = save.clone();
    if carried != first {
        next.items.player = list(carried, tables)?;
    }
    if now.corpse != before.corpse {
        let bodies = &mut next.items.corpses;
        let old = bodies.corpses.pop();
        if let Some(body) = &now.corpse {
            let mut out = if before.corpse.as_ref().is_some_and(|b| b.guid == body.guid) {
                old.ok_or_else(|| invalid("missing original native corpse"))?
            } else {
                Corpse { x: body.x, y: body.y, ..Corpse::default() }
            };
            out.items = list(&body.items, tables)?;
            bodies.corpses.push(out);
        }
        bodies.count = bodies.corpses.len() as u16;
    }
    if now.merc != before.merc {
        let header = &mut next.head.header.merc;
        *header = match now.merc {
            Some(m) => Merc {
                flags: (header.flags & !MERC_DEAD) | if m.dead { MERC_DEAD } else { 0 },
                seed: m.seed,
                name: m.name_index,
                hireling_id: m.hireling_id,
                experience: m.experience,
            },
            None => Merc::default(),
        };
        if next.has_mercenary() != now.merc.is_some() {
            return Err(invalid("unrepresentable native hireling header"));
        }
    }
    if let Some(tail) = next.items.tail.as_mut() {
        if now.merc.is_some() != before.merc.is_some() || now.equipment != before.equipment {
            tail.mercenary.items = now.merc.map(|_| list(&now.equipment, tables)).transpose()?;
        }
        if now.golem != before.golem {
            tail.golem = GolemSection {
                present: u8::from(now.golem.is_some()),
                item: now.golem.as_ref().map(|item| record(item, tables)).transpose()?,
            };
        }
    } else if !now.equipment.is_empty() || now.golem.is_some() {
        return Err(invalid("expansion items without native expansion tail"));
    }
    if let Some(pets) = pets {
        next.items.trailing.clone_from(pets);
    }
    encode_save(&next, tables).map_err(invalid)?;
    *save = next;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests;

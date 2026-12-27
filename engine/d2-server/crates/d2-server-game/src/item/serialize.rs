//! Serialize network and save items least significant bit first. Save records include a 0x4D4A
//! header, initial seed, realm data and modifier lists even for unidentified items. Extended
//! records carry quality fields, names and modifiers in item, partial-set and runeword order.

use d2_bits::self_sized;
use d2_gs::d2gs_messages::{ServerMessage, s2c};
use d2_items::item_codec::grouped;
use d2_tables::DataProfile;

use super::affix::{self, ModList};
use super::drop::quality;
use super::generate::{Item, flag, mode, stat};
use super::pickup::UNIT_ITEM;
use super::runeword;
use super::tables::{ItemTables, item_type};

/// Field widths of the ids in a network item record. Save records of the wide profiles go through `d2_save`.
struct IdBits {
    affix: u32,
    rare_name: u32,
    quality_row: u32,
}

impl IdBits {
    const fn of(profile: DataProfile) -> Self {
        if profile.is_d2rloader() {
            Self { affix: 16, rare_name: 17, quality_row: 16 }
        } else {
            Self { affix: 11, rare_name: 8, quality_row: 12 }
        }
    }
}

/// The Fog bit writer.
#[derive(Default)]
pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    /// Write the low `width` bits least significant first.
    pub(crate) fn write(&mut self, value: u32, width: u32) {
        for bit in 0..width {
            if self.bits % 8 == 0 {
                self.bytes.push(0);
            }
            if (value >> bit) & 1 != 0 {
                *self.bytes.last_mut().expect("byte") |= 1 << (self.bits % 8);
            }
            self.bits += 1;
        }
    }

    /// Write a number that stores its own size, one of [`self_sized`]'s kinds.
    fn number(&mut self, kind: u32, value: i64) -> Option<()> {
        let (bits, width) = self_sized::encode(value as u64, kind)?;
        self.write(bits as u32, width.min(32));
        if width > 32 {
            self.write((bits >> 32) as u32, width - 32);
        }
        Some(())
    }

    /// Clamp unsigned values to the field width.
    pub(crate) fn clamped(&mut self, width: u32, value: u32) {
        let value = if width != 32 { value.min((1u32 << (width & 31)) - 1) } else { value };
        self.write(value, width);
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

fn stat_field(w: &mut BitWriter, tables: &ItemTables, id: u32, value: i32) -> Option<()> {
    if tables.data_profile().self_sized_stats() {
        return w.number(self_sized::SIGNED, value.into());
    }
    let save = tables.stat_save.get(id as usize)?;
    w.clamped(u32::from(save.save_bits), (value.wrapping_add(save.save_add)) as u32);
    Some(())
}

/// Include the requested flags for this network record only.
pub(crate) fn serialize_item(tables: &ItemTables, item: &Item, extra_flags: u32) -> Option<Vec<u8>> {
    serialize(tables, item, extra_flags, false)
}

/// Write a save record followed by byte-aligned socket filler records.
pub(crate) fn serialize_item_save(tables: &ItemTables, item: &Item) -> Option<Vec<u8>> {
    let mut out = serialize(tables, item, 0, true)?;
    for child in &item.socketed {
        out.extend(serialize_item_save(tables, child)?);
    }
    Some(out)
}

fn serialize(tables: &ItemTables, item: &Item, extra_flags: u32, save: bool) -> Option<Vec<u8>> {
    let row = tables.item(item.class_id)?;
    let mut flags = (item.flags | extra_flags) & 0xFFF7_FFFF | flag::SAVED;
    if row.compact_save() {
        flags |= flag::COMPACT;
    }
    let mut w = BitWriter::default();
    if save {
        w.write(0x4D4A, 16);
    } else if flags & flag::IDENTIFIED == 0 {
        flags &= !flag::SOCKETED;
    }
    w.write(flags, 32);
    if flags & flag::COMPACT != 0 {
        simple_item(&mut w, tables, item, save)?;
    } else {
        complex_item(&mut w, tables, item, flags, save)?;
    }
    Some(w.into_bytes())
}

fn position(w: &mut BitWriter, item: &Item) {
    if item.mode == mode::GROUND || item.mode == mode::DROPPED {
        w.write((item.pos.0 as u32).min(0xFFFF), 16);
        w.write((item.pos.1 as u32).min(0xFFFF), 16);
    } else {
        let (body_loc, page) = item.stored_fields();
        let (first, further) = d2_tables::extra_pages::split_body_loc(body_loc, page);
        w.write(u32::from(first), 4);
        w.write((item.pos.0 as u32).min(0xF), 4);
        w.write((item.pos.1 as u32).min(0xF), 4);
        w.write(u32::from(page).min(7), 3);
        if let Some(further) = further {
            w.write(u32::from(further), 8);
        }
    }
}

fn header(w: &mut BitWriter, item: &Item) {
    w.write(u32::from(item.version).min(0x3FF), 10);
    w.write(u32::from(item.mode).min(7), 3);
    position(w, item);
}

/// Clamp name characters to seven bits and append a zero terminator.
fn player_name(w: &mut BitWriter, name: &[u8]) {
    for &c in name.iter().take_while(|&&c| c != 0) {
        // (int)(char)c clamped unsigned: high characters write 0x7F.
        w.clamped(7, c as i8 as i32 as u32);
    }
    w.write(0, 7);
}

/// Write the victim's class in three bits, level in seven bits and then the name.
fn ear(w: &mut BitWriter, item: &Item) {
    w.clamped(3, item.file_index as u32);
    w.clamped(7, u32::from(item.named.ear_level));
    player_name(w, &item.named.name);
}

/// A nonzero second realm word enables both words and a trailing zero word. Otherwise write one
/// zero bit.
fn realm(w: &mut BitWriter, item: &Item) {
    let (first, second) = item.named.realm;
    if second != 0 {
        w.write(1, 1);
        w.write(first, 32);
        w.write(second, 32);
        w.write(0, 32);
    } else {
        w.write(0, 1);
    }
}

/// Write a compact item record.
fn simple_item(w: &mut BitWriter, tables: &ItemTables, item: &Item, save: bool) -> Option<()> {
    let row = tables.item(item.class_id)?;
    header(w, item);
    // The ear branch reads the unit data flags, not the serialized flags.
    if item.flags & flag::BODYPART != 0 {
        ear(w, item);
    } else {
        w.write(row.code(), 32);
        if tables.is_a(item.class_id, item_type::GOLD) {
            let gold = current(item, stat::GOLD);
            w.write(u32::from(gold >= 0x1000), 1);
            w.clamped(if gold >= 0x1000 { 32 } else { 12 }, gold as u32);
        }
    }
    if row.quest() && row.quest_diff_check() {
        let save = tables.stat_save.get(stat::QUESTITEMDIFFICULTY as usize)?;
        let value = current(item, stat::QUESTITEMDIFFICULTY) >> (save.val_shift & 31);
        stat_field(w, tables, stat::QUESTITEMDIFFICULTY, value)?;
    }
    if save {
        realm(w, item);
    }
    Some(())
}

/// Combine the base value with active modifier lists.
fn current(item: &Item, id: u32) -> i32 {
    item.stat(id).wrapping_add(affix::mod_total(item, id))
}

/// One magic affix id in its 11-bit field: prefix and automagic ids drop their table offset.
fn affix_field(id: u16, start: usize) -> u32 {
    let id = u32::from(id);
    if id as i32 > start as i32 { id - start as u32 } else { id }
}

/// The item level a record holds. Bosses of Resurrected drop items above the player level cap, and ESR gives the Hellfire
/// Torch level 130, which is more than the seven bits hold: such an item keeps its level only while it is in the game.
pub(super) fn written_level(tables: &ItemTables, item: &Item) -> u32 {
    item.item_level.clamp(1, if tables.uses_d2r_schema() { 0x7F } else { 99 }) as u32
}

/// Write an extended item record.
fn complex_item(w: &mut BitWriter, tables: &ItemTables, item: &Item, flags: u32, save: bool) -> Option<()> {
    let row = tables.item(item.class_id)?;
    let a = &tables.affix;
    let id_bits = IdBits::of(tables.data_profile());
    header(w, item);
    w.write(row.code(), 32);
    // Count socket fillers in the item's inventory.
    w.write((item.socketed.len() as u32).min(7), 3);
    if save {
        w.write(item.init_seed, 32);
    }
    w.write(written_level(tables, item), 7);
    let quality = item.quality;
    w.write((quality.max(0) as u32).min(0xF), 4);
    let var = tables.item_type_row(item.item_type).map_or(0, |t| t.var_inv_gfx());
    w.write(u32::from(var != 0), 1);
    if var != 0 {
        w.write(u32::from(item.variant).min(7), 3);
    }
    let auto = affix_field(item.auto_magic, a.automagic_start) as u16;
    w.write(u32::from(auto != 0), 1);
    if auto != 0 {
        w.clamped(id_bits.affix, u32::from(auto));
    }
    let identified = save || flags & flag::IDENTIFIED != 0;
    let mut reset = false;
    match quality {
        quality::LOW | quality::SUPERIOR => w.clamped(3, item.file_index as u32),
        quality::RARE | 8 => {
            if identified {
                w.clamped(id_bits.rare_name, u32::from(item.rare_prefix));
                w.clamped(id_bits.rare_name, u32::from(item.rare_suffix));
            }
            for k in 0..3 {
                let prefix = affix_field(item.prefixes[k], a.prefix_start);
                if prefix as i16 != 0 {
                    w.write(1, 1);
                    w.clamped(id_bits.affix, u32::from(prefix as u16));
                } else {
                    w.write(0, 1);
                }
                let suffix = item.suffixes[k];
                if suffix != 0 {
                    w.write(1, 1);
                    w.clamped(id_bits.affix, u32::from(suffix));
                } else {
                    w.write(0, 1);
                }
            }
        }
        9 => {
            if identified {
                w.clamped(id_bits.rare_name, u32::from(item.rare_prefix));
                w.clamped(id_bits.rare_name, u32::from(item.rare_suffix));
            }
        }
        quality::MAGIC => {
            if identified {
                w.clamped(id_bits.affix, u32::from(affix_field(item.prefixes[0], a.prefix_start) as u16));
                w.clamped(id_bits.affix, u32::from(item.suffixes[0]));
            }
        }
        quality::SET | quality::UNIQUE => {
            if identified {
                let none = (1 << id_bits.quality_row) - 1;
                w.clamped(id_bits.quality_row, if item.file_index < 0 { none } else { item.file_index as u32 });
            }
        }
        _ => {
            reset = quality != quality::NORMAL;
            if tables.is_charm(item.class_id) && identified {
                let mut id = affix_field(item.prefixes[0], a.prefix_start);
                w.write(u32::from(id as i16 != 0), 1);
                if id as i16 == 0 {
                    id = u32::from(item.suffixes[0]);
                }
                w.clamped(id_bits.affix, u32::from(id as u16));
            }
            if tables.is_a(item.class_id, item_type::BODY_PART) && !tables.is_a(item.class_id, item_type::PLAYER_BODY_PART) {
                w.clamped(10, item.file_index as u32);
            }
            if tables.is_a(item.class_id, item_type::SCROLL) || tables.is_a(item.class_id, item_type::BOOK) {
                w.clamped(5, u32::from(item.suffixes[0]));
            }
        }
    }
    // The runeword, ear and name fields read the unit data flags.
    let runeword = item.flags & flag::RUNEWORD != 0;
    if runeword {
        let id = runeword::calculate_runeword(tables, item).map_or(0xFFFF, |r| u32::from(r.string_id));
        w.clamped(16, id);
    }
    if item.flags & flag::BODYPART != 0 {
        ear(w, item);
    } else if item.flags & flag::PLAYERNAME != 0 {
        player_name(w, &item.named.name);
    }
    if save {
        realm(w, item);
    }
    if tables.is_a(item.class_id, item_type::ANY_ARMOR) {
        stat_field(w, tables, stat::ARMORCLASS, item.stat(stat::ARMORCLASS))?;
        let max = item.stat(stat::MAXDURABILITY);
        stat_field(w, tables, stat::MAXDURABILITY, max)?;
        if max != 0 {
            stat_field(w, tables, stat::DURABILITY, current(item, stat::DURABILITY))?;
        }
    } else if tables.is_a(item.class_id, item_type::WEAPON) {
        let max = item.stat(stat::MAXDURABILITY);
        stat_field(w, tables, stat::MAXDURABILITY, max)?;
        if max != 0 {
            stat_field(w, tables, stat::DURABILITY, current(item, stat::DURABILITY))?;
        }
    } else if tables.is_a(item.class_id, item_type::GOLD) {
        let gold = current(item, stat::GOLD);
        w.write(u32::from(gold >= 0x1000), 1);
        w.clamped(if gold >= 0x1000 { 32 } else { 12 }, gold as u32);
    }
    if row.stackable() {
        let quantity = current(item, stat::QUANTITY);
        if tables.data_profile().self_sized_stats() {
            w.number(self_sized::UNSIGNED, quantity.max(0).into())?;
        } else {
            w.write((quantity as u32).min(0x1FF), 9);
        }
    }
    // An unidentified item hides the socket flag in the header, but its
    // socket count still follows the base stats before the modifier lists.
    if item.flags & flag::SOCKETED != 0 {
        let sockets = item.stat(stat::ITEM_NUMSOCKETS);
        if tables.data_profile().self_sized_stats() {
            w.number(self_sized::SIGNED, sockets.into())?;
        } else {
            let save_row = tables.stat_save.get(stat::ITEM_NUMSOCKETS as usize)?;
            w.clamped(u32::from(save_row.save_bits), sockets as u32);
        }
    }
    if !save && flags & flag::IDENTIFIED == 0 {
        return Some(());
    }
    let mut set_lists = 0usize;
    if quality == quality::SET {
        let mut mask = 0u32;
        for (k, &state) in affix::SET_STATES.iter().enumerate() {
            if affix::get_stat_list(item, state, 0x2040).or_else(|| affix::get_stat_list(item, state, 0x40)).is_some() {
                set_lists = k + 1;
                mask += 1 << k;
            }
        }
        w.clamped(5, mask);
    }
    // Write the item's own list, then partial set lists and the runeword list. With the runeword
    // flag set, even missing lists need a terminator.
    let count = set_lists as i32 + i32::from(runeword);
    // The perks of the wearer, only while it is worn or a charm at work.
    let worn = matches!(item.mode, mode::EQUIPMENT | mode::CONTAINER | mode::SOCKETED);
    let shown = (!save && worn && !reset && item.shown != Default::default() && tables.data_profile().self_sized_stats()).then_some(&item.shown);
    let mut raised = None;
    let in_runeword = runeword && affix::get_stat_list(item, 0, 0x40).is_none();
    for index in -1..count {
        let list = if index < 0 {
            affix::get_stat_list(item, 0, 0x40)
        } else if runeword && index == count - 1 {
            affix::find_list(item, runeword::STATE_RUNEWORD, 0x40)
        } else {
            let state = affix::SET_STATES[index as usize];
            affix::get_stat_list(item, state, 0x2040).or_else(|| affix::get_stat_list(item, state, 0x40))
        };
        let own = list.map(|at| &item.mods[at]);
        if let Some(shown) = shown.filter(|_| if in_runeword { index >= 0 && index == count - 1 } else { index < 0 }) {
            let (lines, rest) = shown.lists(tables, own);
            stat_list(w, tables, &lines)?;
            raised = Some(rest).filter(|list| !list.stats.is_empty());
        } else if let Some(own) = own.filter(|_| !reset) {
            stat_list(w, tables, own)?;
        }
        if index < 0 || list.is_some() || runeword {
            end_stat_list(w, tables);
        }
    }
    // Only an item with a raise has this list, so the space behind the others tells whether it is there.
    if let Some(raised) = raised {
        for (key, value) in raised.stats {
            stat_id(w, tables.data_profile(), key.stat());
            w.number(self_sized::OPTIONAL, key.layer().into())?;
            w.number(self_sized::SIGNED, value.into())?;
        }
        end_stat_list(w, tables);
    }
    Some(())
}

/// Write a stat ID, as wide as the profile's IDs; the terminator is the highest value.
fn stat_id(w: &mut BitWriter, profile: DataProfile, id: u32) {
    if profile.self_sized_stats() {
        w.number(self_sized::ID, id.min(0xFFFF).into()).expect("a 16-bit id");
        return;
    }
    w.write(id.min(u32::from(profile.stat_id_terminator())), u32::from(profile.stat_id_bits()));
}

/// Write the stat ID that ends a modifier list.
fn end_stat_list(w: &mut BitWriter, tables: &ItemTables) {
    let profile = tables.data_profile();
    stat_id(w, profile, u32::from(profile.stat_id_terminator()));
}

/// A stat the engine derives from the others of its list, so no record holds it.
pub(crate) fn derived(id: u32) -> bool {
    const POISON_COUNT: u32 = 326;
    id == POISON_COUNT
}

/// Write one modifier list whose numbers store their own size. Every stat fits, whatever its table row says.
fn self_sized_list(w: &mut BitWriter, tables: &ItemTables, list: &ModList) -> Option<()> {
    let mut written = Vec::new();
    for &(key, value) in &list.stats {
        let (id, param) = (key.stat(), key.layer());
        let v = value >> (tables.stat_save.get(id as usize)?.val_shift & 31);
        if v == 0 || derived(id) || written.contains(&id) {
            continue;
        }
        stat_id(w, tables.data_profile(), id);
        let partners = grouped(id);
        if partners.is_empty() {
            w.number(self_sized::OPTIONAL, param.into())?;
        } else if param != 0 {
            return None;
        }
        w.number(self_sized::SIGNED, v.into())?;
        for &partner in partners {
            written.push(partner);
            w.number(self_sized::SIGNED, list.get(partner, 0).into())?;
        }
    }
    Some(())
}

/// Write one modifier list.
fn stat_list(w: &mut BitWriter, tables: &ItemTables, list: &ModList) -> Option<()> {
    let profile = tables.data_profile();
    if profile.self_sized_stats() {
        return self_sized_list(w, tables, list);
    }
    // Partner values already written behind their group's leader.
    let mut written = Vec::new();
    let raw = |id: u32| list.get(id, 0);
    for &(key, value) in list.stats.iter().take(profile.max_stat_count()) {
        let id = key.stat();
        let param = key.layer();
        let save = tables.stat_save.get(id as usize)?;
        if save.save_bits == 0 {
            continue;
        }
        let param_bits = profile.param_bits(save.save_param_bits.max(0) as u32);
        let partners = grouped(id);
        // A state may carry a layer that the item form cannot represent.
        // Refuse the native record before a layer can be dropped, capped
        // or mistaken for a grouped value already written by its leader.
        if tables.uses_d2r_schema()
            && param != 0
            && (!partners.is_empty()
                || !(1..=32).contains(&param_bits)
                || u64::from(param) >> param_bits != 0)
        {
            return None;
        }
        let v = value >> (save.val_shift & 31);
        if v == 0 || written.contains(&(id, v)) {
            continue;
        }
        stat_id(w, profile, id);
        if id == 326 {
            continue;
        }
        if partners.is_empty() {
            if param_bits > 0 {
                w.clamped(param_bits, param);
            }
            w.clamped(u32::from(save.save_bits), v.wrapping_add(save.save_add) as u32);
            continue;
        }
        w.clamped(u32::from(save.save_bits), v.wrapping_add(save.save_add) as u32);
        for &partner in partners {
            let partner_save = tables.stat_save.get(partner as usize)?;
            let value = raw(partner);
            written.push((partner, value));
            w.clamped(u32::from(partner_save.save_bits), value.wrapping_add(partner_save.save_add) as u32);
        }
    }
    Some(())
}

/// One modifier list and its terminator.
#[cfg(test)]
pub(crate) fn stat_list_bytes(tables: &ItemTables, list: &ModList) -> Option<Vec<u8>> {
    let mut w = BitWriter::default();
    stat_list(&mut w, tables, list)?;
    end_stat_list(&mut w, tables);
    Some(w.into_bytes())
}

/// Item actions for 0x9C and 0x9D messages.
pub(crate) mod action {
    pub(crate) const ADD_TO_GROUND: u8 = 0;
    pub(crate) const PICKED_FROM_GROUND: u8 = 1;
    pub(crate) const DROPPED_TO_GROUND: u8 = 2;
    /// Existing ground item entering view again.
    pub(crate) const ON_GROUND: u8 = 3;
    pub(crate) const PUT_IN_CONTAINER: u8 = 4;
    /// Remove from a container (0x9D action 5).
    pub(crate) const REMOVE_FROM_CONTAINER: u8 = 5;
    pub(crate) const EQUIP: u8 = 6;
    /// Swap the opposite arm item (0x9D).
    pub(crate) const EXCHANGE_OPPOSITE: u8 = 7;
    /// Unequip, including on death (0x9D).
    pub(crate) const UNEQUIP: u8 = 8;
    /// Swap equipped items (0x9D).
    pub(crate) const SWAP_BODY_ITEM: u8 = 9;
    pub(crate) const ADD_QUANTITY: u8 = 0x0A;
    /// Swap items in storage (0x9C).
    pub(crate) const SWAP_IN_CONTAINER: u8 = 0x0D;
    pub(crate) const PUT_IN_BELT: u8 = 0x0E;
    pub(crate) const REMOVE_FROM_BELT: u8 = 0x0F;
    /// Swap belt items (0x9C).
    pub(crate) const SWAP_IN_BELT: u8 = 0x10;
    pub(crate) const TO_CURSOR: u8 = 0x12;
    pub(crate) const ITEM_IN_SOCKET: u8 = 0x13;
    /// Equip from storage (0x9D).
    pub(crate) const MOVE_TO_BODYLOC: u8 = 0x14;
    /// Reload item stats (0x9D).
    pub(crate) const UPDATE_STATS: u8 = 0x15;
    /// Automatically unequip (0x9D).
    pub(crate) const AUTO_UNEQUIP: u8 = 0x11;
    /// Switch weapon sets (0x9D).
    pub(crate) const WEAPON_SWITCH: u8 = 0x17;
}

/// Owner-aware 0x9D item message with a 13-byte header. Size includes the header and item bits.
pub(crate) fn item_unit_packet(
    tables: &ItemTables,
    item: &Item,
    item_action: u8,
    extra_flags: u32,
    owner: (u8, u32),
) -> Option<Vec<u8>> {
    item_unit_message(tables, item, item_action, extra_flags, owner).and_then(|message| ServerMessage::ItemOwned(message).frame_for_profile(tables.data_profile()))
}

/// The largest 0x9C or 0x9D the server sends. A larger item message is never built: the item
/// does not serialize, like one the codec cannot write.
pub(crate) const ITEM_MESSAGE_LIMIT: usize = 0xFC;

/// [`ITEM_MESSAGE_LIMIT`] of the tables' profile, for a message with the 8-bit length field. The D2RLoader profile's
/// length field has one byte more, which its limit includes.
fn message_limit(tables: &ItemTables) -> usize {
    if tables.data_profile().is_d2rloader() { d2_items::items::D2RLOADER_MAX_ITEM_PACKET_LEN - 1 } else { ITEM_MESSAGE_LIMIT }
}

/// The note of an item, or an item in its sockets, whose 0x9D would exceed
/// [`ITEM_MESSAGE_LIMIT`]. Such an item can only come from a save the client supplied; the
/// live world disconnects that client (`LiveWorld::kick`).
pub(crate) const OVERSIZED_ITEM: &str = "item message above the size limit";

/// Whether `item` or an item in its sockets serializes to a 0x9D above [`ITEM_MESSAGE_LIMIT`].
pub(crate) fn item_message_oversized(tables: &ItemTables, item: &Item) -> bool {
    serialize_item(tables, item, 0).is_some_and(|bits| bits.len() + 0xD > message_limit(tables))
        || item.socketed.iter().any(|child| item_message_oversized(tables, child))
}

/// The message of [`item_unit_packet`]; `None` above [`ITEM_MESSAGE_LIMIT`].
pub(crate) fn item_unit_message(
    tables: &ItemTables,
    item: &Item,
    item_action: u8,
    extra_flags: u32,
    owner: (u8, u32),
) -> Option<s2c::ItemOwned> {
    let bits = serialize_item(tables, item, extra_flags)?;
    if bits.len() + 0xD > message_limit(tables) {
        return None;
    }
    let component = tables.item(item.class_id)?.component();
    Some(s2c::ItemOwned { action: item_action, component, item_id: item.guid, owner_type: owner.0, owner_id: owner.1, bits })
}

/// After the parent's 0x9C or 0x9D, recursively send fillers as 0x9D action 0x13 with the parent as
/// owner and flag 8 added. Skip removed parents and items without inventories. Return `None` if a
/// filler cannot serialize.
pub(crate) fn socketed_item_packets(tables: &ItemTables, parent: &Item, extra_flags: u32) -> Option<Vec<Vec<u8>>> {
    let messages = socketed_item_messages(tables, parent, extra_flags)?;
    messages.into_iter().map(|message| ServerMessage::ItemOwned(message).frame_for_profile(tables.data_profile())).collect()
}

/// The messages of [`socketed_item_packets`].
pub(crate) fn socketed_item_messages(tables: &ItemTables, parent: &Item, extra_flags: u32) -> Option<Vec<s2c::ItemOwned>> {
    let mut messages = Vec::new();
    if !tables.item(parent.class_id).is_some_and(|r| r.has_inv()) || extra_flags & flag::REMOVED != 0 {
        return Some(messages);
    }
    // Keep the flag set for subsequent fillers.
    let flags = extra_flags | 8;
    for child in &parent.socketed {
        messages.push(item_unit_message(tables, child, action::ITEM_IN_SOCKET, flags, (UNIT_ITEM, parent.guid))?);
        messages.extend(socketed_item_messages(tables, child, flags)?);
    }
    Some(messages)
}

/// Shop action 0x0B omits extra item data. Extended records stop after the header and normal item
/// code.
pub(crate) fn shop_item_packet(tables: &ItemTables, item: &Item) -> Option<Vec<u8>> {
    let crude = item.quality >= quality::MAGIC && item.flags & flag::IDENTIFIED == 0;
    if !crude {
        return item_packet(tables, item, 0x0B, 0);
    }
    let row = tables.item(item.class_id)?;
    let mut flags = item.flags & 0xFFF7_FFFF | flag::SAVED;
    if row.compact_save() {
        flags |= flag::COMPACT;
    }
    flags = flags & !flag::ETHEREAL | flag::CRUDE;
    if flags & flag::IDENTIFIED == 0 {
        flags &= !flag::SOCKETED;
    }
    let mut w = BitWriter::default();
    w.write(flags, 32);
    if flags & flag::COMPACT != 0 {
        simple_item(&mut w, tables, item, false)?;
    } else {
        header(&mut w, item);
        w.write(row.norm_code(), 32);
    }
    let bits = w.into_bytes();
    let message = s2c::ItemWorld { action: 0x0B, component: row.component(), item_id: item.guid, bits };
    ServerMessage::ItemWorld(message).frame_for_profile(tables.data_profile())
}

/// Item message 0x9C includes an eight-byte header and the item component as category.
pub(crate) fn item_packet(tables: &ItemTables, item: &Item, item_action: u8, extra_flags: u32) -> Option<Vec<u8>> {
    item_message(tables, item, item_action, extra_flags).and_then(|message| ServerMessage::ItemWorld(message).frame_for_profile(tables.data_profile()))
}

/// The message of [`item_packet`]; `None` above [`ITEM_MESSAGE_LIMIT`].
pub(crate) fn item_message(tables: &ItemTables, item: &Item, item_action: u8, extra_flags: u32) -> Option<s2c::ItemWorld> {
    let bits = serialize_item(tables, item, extra_flags)?;
    if bits.len() + 8 > message_limit(tables) {
        return None;
    }
    // Component 6 denotes a dual-wielded secondary arm item, which ground loot cannot be.
    let category = tables.item(item.class_id)?.component();
    Some(s2c::ItemWorld { action: item_action, component: category, item_id: item.guid, bits })
}

#[cfg(test)]
mod stat_id_tests {
    use super::*;

    fn written(profile: DataProfile, ids: &[u32]) -> (Vec<u8>, usize) {
        let mut w = BitWriter::default();
        for &id in ids {
            stat_id(&mut w, profile, id);
        }
        let bits = w.bits;
        (w.into_bytes(), bits)
    }

    #[test]
    fn stat_ids_are_nine_bits_except_in_the_extended_profile() {
        for profile in [DataProfile::Legacy114d, DataProfile::D2r34Vanilla] {
            assert_eq!(written(profile, &[0x1FF]), (vec![0xFF, 0x01], 9));
            assert_eq!(written(profile, &[600]), (vec![0xFF, 0x01], 9), "an ID past the field clamps to the terminator");
            assert_eq!(written(profile, &[510, 3]), (vec![0xFE, 0x07, 0x00], 18));
        }
        let extended = DataProfile::D2r34Extended;
        assert_eq!(written(extended, &[0x3FF]), (vec![0xFF, 0x03], 10));
        assert_eq!(written(extended, &[511]), (vec![0xFF, 0x01], 10), "a stat past the 9-bit range is a plain ID");
        assert_eq!(written(extended, &[538, 1022]), (vec![0x1A, 0xFA, 0x0F], 20));
        assert_eq!(written(extended, &[5000]), (vec![0xFF, 0x03], 10));
    }
}

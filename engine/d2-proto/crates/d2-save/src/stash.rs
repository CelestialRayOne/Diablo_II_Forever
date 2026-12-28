//! Shared stash codec: vanilla version 105 ([`Stash`]) and extended profile ([`ExtendedStash`]).
//! A file is a concatenation of independently length-prefixed sections. Keep section order, flags
//! and padding intact. Tab edits never rewrite the Chronicle and discoveries never rewrite item records.

mod chronicle;
mod extended;
pub use chronicle::{ChronicleEntry, ChronicleKind};
pub use extended::{ExtendedSection, ExtendedStash};

use std::io::{self, Error, ErrorKind};
use d2_bits::{Reader, Writer};
use d2_items::d2r_item_codec::{SELF_SIZED_ITEM_FORMAT, d2r_from_item, item_from_d2r};
use d2_items::layout::d2r_item::{D2rItem, Params as ItemParams, StashStack};
use d2_tables::SaveTables;
use crate::d2r::{D2RLOADER_VERSION, is_extended_version, save_version};
use crate::layout::d2r_item_lists::Record;
use crate::layout::d2r_stash::{Chronicle, D2rStash, Header, Items, Params};

/// The shared tabs that every stash file has.
pub const SHARED_PAGES: usize = 5;
/// The most shared tabs of a D2RLoader stash. The file ends at the last tab with something in it.
pub const MAX_SHARED_PAGES: usize = 1_000;
pub const SECTION_COUNT: usize = SHARED_PAGES + 2;
/// The original's limit of one shared tab. The layout itself accepts what fits an `i32`; `DataProfile::gold` has the
/// limit of a data set.
pub const GOLD_LIMIT: u32 = 2_500_000;
pub const VANILLA_STASH_FORMAT: u32 = 2;
pub const VANILLA_STASH_VERSION: u32 = 105;
pub const EXTENDED_STASH_FORMAT: u32 = 2;
pub const EXTENDED_STASH_VERSION: u32 = crate::d2r::EXTENDED_VERSION;
pub const TAB_KIND_REGULAR: u8 = 0;
pub const TAB_KIND_ADVANCED: u8 = 1;
pub const TAB_KIND_CHRONICLE: u8 = 2;
pub const TAB_KIND_EXTENDED_GRID: u8 = 3;
pub const TAB_KIND_EXTENDED_ADVANCED: u8 = 4;
pub const EXTENDED_GRID_WIDTH: u8 = crate::d2r::EXTENDED_CUSTOM_GRID_WIDTH;
pub const EXTENDED_GRID_HEIGHT: u8 = crate::d2r::EXTENDED_CUSTOM_GRID_HEIGHT;
pub const EXTENDED_GRID_MAX_ITEMS: usize = (EXTENDED_GRID_WIDTH as usize) * (EXTENDED_GRID_HEIGHT as usize);
const REGULAR: u8 = TAB_KIND_REGULAR;
const ADVANCED: u8 = TAB_KIND_ADVANCED;
const CHRONICLE: u8 = TAB_KIND_CHRONICLE;

fn invalid(message: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::InvalidData, message.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    /// At least [`SHARED_PAGES`]; more only in a D2RLoader stash ([`Self::reach`]).
    pub pages: Vec<Tab>,
    pub materials: Tab,
    chronicle: Vec<u8>,
    /// Section kinds in file order.
    order: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub gold: u32,
    pub items: Vec<Record>,
    header: Header,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub code: [u8; 4],
    pub x: u8,
    pub y: u8,
    /// Number of material units in this stack. Non-material records count as one.
    pub count: u32,
}

/// The save version of a shared stash under `tables`. Classic tables read the vanilla D2R stash.
pub(super) fn stash_version(tables: &dyn SaveTables) -> u32 {
    let profile = tables.data_profile();
    if profile.is_extended() { save_version(profile) } else { VANILLA_STASH_VERSION }
}

pub(super) fn header_with(format: u32, version: u32, kind: u8) -> Header {
    Header { format, version, kind, reserved: vec![0; 3], extra: vec![0; 36], ..Header::default() }
}

/// Whether `h` is a page of a stash of save version `version` (see [`crate::d2r::save_version`]).
pub(super) fn check_header_version(h: &Header, version: u32) -> io::Result<()> {
    if h.format == VANILLA_STASH_FORMAT && h.version == version {
        return Ok(());
    }
    Err(invalid(if is_extended_version(version) {
        if h.version == VANILLA_STASH_VERSION {
            "raw retail/unimported stash (version 105); convert it with d2r_extended_save_import first".to_owned()
        } else {
            format!(
                "expected extended shared stash format {EXTENDED_STASH_FORMAT} version {version:#x}, got {} {:#x}",
                h.format, h.version
            )
        }
    } else if is_extended_version(h.version) {
        "extended shared stash format; vanilla readers cannot open it".to_owned()
    } else {
        format!(
            "expected vanilla shared stash format {VANILLA_STASH_FORMAT} version {VANILLA_STASH_VERSION}, got {} {}",
            h.format, h.version
        )
    }))
}

/// Return the exact file slices used by the native vanilla transfer. A length in
/// the header includes that header. Never search item bytes for the next magic.
pub fn sections(bytes: &[u8]) -> io::Result<Vec<&[u8]>> {
    sections_for(bytes, VANILLA_STASH_VERSION)
}

/// Return the exact file slices used by the native extended transfer.
pub fn sections_extended(bytes: &[u8]) -> io::Result<Vec<&[u8]>> {
    sections_for(bytes, EXTENDED_STASH_VERSION)
}

/// Return the exact file slices of a native transfer of any one save version (never mixing versions), along with
/// that version.
pub fn sections_any(bytes: &[u8]) -> io::Result<(Vec<&[u8]>, u32)> {
    let h = Header::read(&mut Reader::new(bytes), &Params {}).map_err(invalid)?;
    let version = if is_extended_version(h.version) { h.version } else { VANILLA_STASH_VERSION };
    Ok((sections_for(bytes, version)?, version))
}

/// The most shared tabs a stash of save version `version` can have.
pub const fn page_limit(version: u32) -> usize {
    if version == D2RLOADER_VERSION { MAX_SHARED_PAGES } else { SHARED_PAGES }
}

const HEADER_LEN: usize = 68;
/// Body bytes counted by one step of a D2RLoader section's wide length.
const WIDE_STEP: usize = 65_000;

/// Section bytes, header included. A D2RLoader section can pass the 65,535 bytes of the length field: the first two
/// spare header bytes, zero in every other file, count further steps of [`WIDE_STEP`]. The field itself never goes
/// below the header's own length, which the layout requires.
pub(super) fn section_len(h: &Header) -> usize {
    let steps = if h.version == D2RLOADER_VERSION { usize::from(u16::from_le_bytes([h.extra[0], h.extra[1]])) } else { 0 };
    steps * WIDE_STEP + usize::from(h.length)
}

/// Return the exact file slices of a native transfer of save version `version`.
pub fn sections_for(mut bytes: &[u8], version: u32) -> io::Result<Vec<&[u8]>> {
    let mut files = Vec::with_capacity(SECTION_COUNT);
    let mut counts = [0; 3];
    while !bytes.is_empty() {
        let h = Header::read(&mut Reader::new(bytes), &Params {}).map_err(invalid)?;
        check_header_version(&h, version)?;
        if h.kind > CHRONICLE {
            return Err(invalid("extended stash tab kind requires ExtendedStash"));
        }
        if files.len() == page_limit(version) + 2 {
            return Err(invalid("incomplete or unexpected stash sections"));
        }
        let (part, rest) = bytes.split_at_checked(section_len(&h)).filter(|(part, _)| !part.is_empty())
            .ok_or_else(|| invalid("truncated stash section"))?;
        counts[usize::from(h.kind)] += 1;
        let section = D2rStash::decode(part).map_err(invalid)?;
        if let Some(c) = section.chronicle {
            chronicle::validate(&c, &section.trailing)?;
        } else if let Some(list) = section.items {
            if (h.kind == REGULAR && usize::from(list.count) > EXTENDED_GRID_MAX_ITEMS)
                || usize::from(list.count) > section.trailing.len() / 6
                || (list.count == 0 && !section.trailing.is_empty())
            {
                return Err(invalid("invalid stash item count"));
            }
        }
        files.push(part);
        bytes = rest;
    }
    if !(SHARED_PAGES..=page_limit(version)).contains(&counts[0]) || counts[1..] != [1, 1] {
        return Err(invalid("incomplete or unexpected stash sections"));
    }
    Ok(files)
}

pub fn item_code(item: &D2rItem) -> io::Result<[u8; 4]> {
    if let Some(c) = &item.compact {
        if c.ear.is_some() {
            return Ok(*b"ear ");
        }
        if let Some(coded) = &c.coded {
            return Ok(coded.code.to_le_bytes());
        }
    } else if let Some(b) = &item.complete {
        return Ok(b.code.to_le_bytes());
    }
    Err(invalid("missing stash item code"))
}

pub fn stack_count(item: &D2rItem) -> io::Result<Option<u32>> {
    let stack = item.compact.as_ref().and_then(|b| b.stash_stack.as_ref())
        .or_else(|| item.complete.as_ref().and_then(|b| b.rest.stash_stack.as_ref()));
    match stack {
        Some(StashStack { present: false, size: None }) => Ok(None),
        Some(StashStack { present: true, size: Some(n) }) => Ok(Some(*n)),
        _ => Err(invalid("invalid shared stash stack size")),
    }
}

/// Preserve the distinction between an ordinary eligible item (Some(0))
/// and an item without the optional count field (None). Gameplay applies
/// the material tab limit separately from lossless file decoding.
pub fn set_stack_count(item: &mut D2rItem, count: Option<u32>) -> io::Result<()> {
    let slot = if let Some(c) = &mut item.compact {
        &mut c.stash_stack
    } else {
        &mut item.complete.as_mut().ok_or_else(|| invalid("missing stash item"))?.rest.stash_stack
    };
    *slot = Some(StashStack { present: count.is_some(), size: count });
    Ok(())
}

/// `item` with numbers that store their own size. The older D2RLoader form ends a stack at 255, and would never equal
/// the same item in the new form, which a deposit compares.
fn self_sized(item: D2rItem, tables: &dyn SaveTables, item_version: u32) -> io::Result<D2rItem> {
    if item.wide_format.is_none_or(|format| format == SELF_SIZED_ITEM_FORMAT) {
        return Ok(item);
    }
    let (plain, data) = item_from_d2r(&item, tables).map_err(invalid)?;
    d2r_from_item(&plain, &data, 0, item_version, tables).map_err(invalid)
}

fn read_record(reader: &mut Reader<'_>, tables: &dyn SaveTables, item_version: u32, socket: bool) -> io::Result<Record> {
    let item = D2rItem::read(reader, &ItemParams { version: i64::from(item_version) }, tables).map_err(invalid)?;
    let count = item.complete.as_ref().map_or(0, |b| b.rest.n_socketed);
    if socket && (count != 0 || item.mode != 6) {
        return Err(invalid("invalid or nested socket filler"));
    }
    let code = item_code(&item)?;
    if tables.base(code).is_none() {
        return Err(invalid("unknown item in stash"));
    }
    let mut socketed = Vec::new();
    for _ in 0..count {
        socketed.push(read_record(reader, tables, item_version, true)?);
    }
    Ok(Record { item: self_sized(item, tables, item_version)?, socketed })
}

impl Tab {
    /// Creates an empty extended stash tab with the specified kind (`TAB_KIND_*`).
    pub fn empty_extended(kind: u8) -> Self {
        Self::empty_for(EXTENDED_STASH_VERSION, kind)
    }

    /// Creates an empty tab of a stash of save version `version`.
    pub fn empty_for(version: u32, kind: u8) -> Self {
        Self { header: header_with(EXTENDED_STASH_FORMAT, version, kind), gold: 0, items: Vec::new() }
    }

    pub(crate) fn from_parts(gold: u32, items: Vec<Record>, mut header: Header) -> Self {
        header.gold = 0;
        header.length = 0;
        Self { gold, items, header }
    }

    pub fn kind(&self) -> u8 {
        self.header.kind
    }

    /// The save version of the stash the tab belongs to.
    pub fn version(&self) -> u32 {
        self.header.version
    }

    pub fn withdraw_only(&self) -> bool {
        self.header.withdraw_only != 0
    }

    pub fn season(&self) -> u16 {
        self.header.season
    }

    pub fn projection(&self) -> io::Result<Vec<Entry>> {
        self.items.iter().map(|r| {
            let pos = r.item.stored.as_ref().ok_or_else(|| invalid("missing stash coordinates"))?;
            let count = stack_count(&r.item)?;
            Ok(Entry {
                code: item_code(&r.item)?, x: pos.x, y: pos.y,
                count: count.unwrap_or(1).max(1),
            })
        }).collect()
    }

    pub(super) fn parse(section: D2rStash, tables: &dyn SaveTables, item_version: u32) -> io::Result<Self> {
        let mut h = section.header;
        let gold = std::mem::take(&mut h.gold);
        h.length = 0;
        if h.version == D2RLOADER_VERSION {
            h.extra[..2].fill(0);
        }
        let mut items = Vec::new();
        let mut reader = Reader::new(&section.trailing);
        let count = section.items.ok_or_else(|| invalid("missing stash list"))?.count;
        for _ in 0..count {
            let record = read_record(&mut reader, tables, item_version, false)?;
            let pos = record.item.stored.as_ref().ok_or_else(|| invalid("missing stored position"))?;
            let bad_pos = match h.kind {
                // A mod can have larger tabs than the usual 10 x 10; the server checks the size of its own table.
                TAB_KIND_REGULAR | TAB_KIND_EXTENDED_GRID => pos.x >= EXTENDED_GRID_WIDTH || pos.y >= EXTENDED_GRID_HEIGHT,
                _ => false,
            };
            if record.item.mode != 0 || bad_pos {
                return Err(invalid("invalid stash item position"));
            }
            stack_count(&record.item)?;
            items.push(record);
        }
        if !reader.eof() {
            return Err(invalid("extra bytes after stash items"));
        }
        Ok(Self { gold, items, header: h })
    }

    pub(super) fn write(&self, out: &mut Vec<u8>, tables: Option<&dyn SaveTables>) -> io::Result<()> {
        let count = u16::try_from(self.items.len()).map_err(invalid)?;
        let mut writer = Writer::default();
        for r in &self.items {
            if r.socketed.iter().any(|child| !child.socketed.is_empty()) {
                return Err(invalid("nested sockets in stash"));
            }
            r.write(&mut writer, tables.ok_or_else(|| invalid("missing stash tables"))?).map_err(invalid)?;
        }
        let trailing = writer.finish();
        let mut header = self.header.clone();
        header.gold = self.gold;
        let mut body = trailing.len();
        if header.version == D2RLOADER_VERSION {
            header.extra[..2].copy_from_slice(&u16::try_from(body / WIDE_STEP).map_err(invalid)?.to_le_bytes());
            body %= WIDE_STEP;
        }
        header.length = u16::try_from(HEADER_LEN + body).map_err(invalid)?;
        out.extend(D2rStash { header, items: Some(Items { count }), chronicle: None, trailing }.encode());
        Ok(())
    }
}

impl Stash {
    /// A new non-seasonal vanilla stash, with an empty Chronicle and deterministic padding.
    pub fn empty() -> Self {
        Self::empty_with(VANILLA_STASH_FORMAT, VANILLA_STASH_VERSION)
    }

    /// A new non-seasonal extended stash with the fixed 5+1+1 layout and extended version header.
    pub fn empty_extended() -> Self {
        Self::empty_for(EXTENDED_STASH_VERSION)
    }

    /// A new non-seasonal stash of save version `version` with the fixed 5+1+1 layout.
    pub fn empty_for(version: u32) -> Self {
        Self::empty_with(VANILLA_STASH_FORMAT, version)
    }

    /// The bytes of [`Self::empty_for`].
    pub fn empty_bytes_for(version: u32) -> Vec<u8> {
        Self::empty_for(version).write(None).expect("fixed empty stash has no item records")
    }

    fn empty_with(format: u32, version: u32) -> Self {
        let tab = |kind| Tab { header: header_with(format, version, kind), gold: 0, items: Vec::new() };
        let chronicle = D2rStash {
            header: Header { length: 148, ..header_with(format, version, CHRONICLE) },
            items: None,
            chronicle: Some(Chronicle { reserved: vec![0; 8], ..Chronicle::default() }),
            trailing: vec![0; 64],
        }.encode();
        Self {
            pages: (0..SHARED_PAGES).map(|_| tab(REGULAR)).collect(), materials: tab(ADVANCED),
            chronicle, order: vec![REGULAR, REGULAR, REGULAR, REGULAR, REGULAR, ADVANCED, CHRONICLE],
        }
    }

    pub fn empty_bytes() -> Vec<u8> {
        Self::empty().write(None).expect("fixed empty stash has no item records")
    }

    pub fn empty_extended_bytes() -> Vec<u8> {
        Self::empty_extended().write(None).expect("fixed empty extended stash has no item records")
    }

    /// The complete Chronicle section, including its header and any writer padding.
    pub fn chronicle(&self) -> &[u8] {
        &self.chronicle
    }

    pub fn parse_native(bytes: &[u8], tables: &dyn SaveTables) -> io::Result<Self> {
        Self::parse_where(bytes, tables, |_, _| true)
    }

    /// [`Self::parse_native`] of only the shared tabs `wanted` names by index and exact file bytes. The others come
    /// out empty, for a reader that has them from an earlier version of the file.
    pub fn parse_where(bytes: &[u8], tables: &dyn SaveTables, mut wanted: impl FnMut(usize, &[u8]) -> bool) -> io::Result<Self> {
        let item_version = stash_version(tables);
        let mut stash = Self::empty_for(item_version);
        stash.pages.clear();
        stash.order.clear();
        for part in sections_for(bytes, item_version)? {
            let header = Header::read(&mut Reader::new(part), &Params {}).map_err(invalid)?;
            stash.order.push(header.kind);
            if header.kind == REGULAR && !wanted(stash.pages.len(), part) {
                stash.pages.push(Self::empty_for(item_version).pages.swap_remove(0));
                continue;
            }
            let section = D2rStash::decode(part).map_err(invalid)?;
            match header.kind {
                REGULAR => stash.pages.push(Tab::parse(section, tables, item_version)?),
                ADVANCED => stash.materials = Tab::parse(section, tables, item_version)?,
                CHRONICLE => stash.chronicle = part.to_vec(),
                _ => return Err(invalid("unknown stash section")),
            }
        }
        Ok(stash)
    }

    fn write(&self, tables: Option<&dyn SaveTables>) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut pages = self.pages.iter();
        for k in &self.order {
            match *k {
                REGULAR => pages.next().ok_or_else(|| invalid("extra stash page"))?.write(&mut out, tables)?,
                ADVANCED => self.materials.write(&mut out, tables)?,
                CHRONICLE => out.extend_from_slice(&self.chronicle),
                _ => return Err(invalid("unknown stash section")),
            }
        }
        Ok(out)
    }

    /// Makes shared tab `page` exist. False: this stash cannot have it.
    pub fn reach(&mut self, page: usize) -> bool {
        let version = self.materials.version();
        if page >= page_limit(version) {
            return false;
        }
        while self.pages.len() <= page {
            self.pages.push(Tab::empty_for(version, REGULAR));
            self.order.push(REGULAR);
        }
        true
    }

    /// Drops the empty tabs after the last used one, down to [`SHARED_PAGES`].
    pub fn trim(&mut self) {
        while self.pages.len() > SHARED_PAGES && self.order.last() == Some(&REGULAR)
            && self.pages.last().is_some_and(|tab| *tab == Tab::empty_for(tab.version(), REGULAR))
        {
            self.pages.pop();
            self.order.pop();
        }
    }

    /// This stash with only `pages` filled, for an edit of those tabs and the materials. [`Self::adopt`] takes the
    /// edit back.
    #[must_use]
    pub fn excerpt(&self, pages: &[usize]) -> Self {
        let version = self.materials.version();
        let copy = |(i, tab): (usize, &Tab)| if pages.contains(&i) { tab.clone() } else { Tab::empty_for(version, REGULAR) };
        Self {
            pages: self.pages.iter().enumerate().map(copy).collect(),
            materials: self.materials.clone(),
            chronicle: self.chronicle.clone(),
            order: self.order.clone(),
        }
    }

    /// Takes `pages` and the materials from an [`Self::excerpt`]. True when that changed something.
    pub fn adopt(&mut self, edited: Self, pages: &[usize]) -> bool {
        let mut changed = self.materials != edited.materials;
        self.materials = edited.materials;
        for (i, tab) in edited.pages.into_iter().enumerate().filter(|(i, _)| pages.contains(i)) {
            changed |= self.pages[i] != tab;
            self.pages[i] = tab;
        }
        changed
    }

    /// [`Self::encode_native`] after an edit of `pages`, the materials and the Chronicle: every other section is copied from
    /// `before`, the encoding of the stash before that edit. A stash of many full tabs is slow to encode.
    pub fn encode_edited(&self, before: &[u8], pages: &[usize], tables: &dyn SaveTables) -> io::Result<Vec<u8>> {
        let version = stash_version(tables);
        let old = sections_for(before, version)?;
        let mut out = Vec::with_capacity(before.len());
        let mut page = 0;
        for (i, &kind) in self.order.iter().enumerate() {
            let tab = match kind {
                REGULAR => {
                    page += 1;
                    pages.contains(&(page - 1)).then(|| &self.pages[page - 1])
                }
                ADVANCED => Some(&self.materials),
                _ => None,
            };
            if kind == CHRONICLE {
                out.extend_from_slice(&self.chronicle);
            } else if let Some(tab) = tab {
                check_header_version(&tab.header, version)?;
                let start = out.len();
                tab.write(&mut out, Some(tables))?;
                let section = D2rStash::decode(&out[start..]).map_err(invalid)?;
                if Tab::parse(section, tables, version)? != *tab {
                    return Err(invalid("stash fields changed during encoding"));
                }
            } else {
                out.extend_from_slice(old.get(i).ok_or_else(|| invalid("new stash section was not named as edited"))?);
            }
        }
        Ok(out)
    }

    pub fn encode_native(&self, tables: &dyn SaveTables) -> io::Result<Vec<u8>> {
        let version = stash_version(tables);
        for tab in self.pages.iter().chain([&self.materials]) {
            check_header_version(&tab.header, version)?;
        }
        let ch = Header::read(&mut Reader::new(&self.chronicle), &Params {}).map_err(invalid)?;
        check_header_version(&ch, version)?;
        let out = self.write(Some(tables))?;
        if &Self::parse_native(&out, tables)? != self {
            return Err(invalid("stash fields changed during encoding"));
        }
        Ok(out)
    }
}

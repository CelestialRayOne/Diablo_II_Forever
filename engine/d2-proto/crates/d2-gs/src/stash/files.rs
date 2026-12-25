use std::borrow::Cow;

use super::{CHECKPOINT, CHUNK, CONTROL, Control, decode_control, invalid, io, wire};
use crate::layout::d2r_stash_chunk::{D2rStashChunk as Chunk, Header};
use crate::open_game::D2R_UPLOAD_LIMIT;
use d2_save::save_header::{MAGIC, checksum};
use d2_save::d2r::D2RLOADER_VERSION;
use d2_save::stash::{MAX_SHARED_PAGES, SECTION_COUNT, SHARED_PAGES, Stash, sections_any, sections_for};

/// A file of this stream that stands for sections the receiver already has: `[SAME, count u16]`, the next `count`
/// sections of the snapshot before this one. Only a D2RLoader stash, which can have [`MAX_SHARED_PAGES`] tabs, is sent
/// this way. A real section starts with its magic word, and the checkpoint's CRC covers the joined result.
const SAME: u8 = b'=';
/// Bounds of a D2RLoader stash on the wire: one section, and all of them.
const WIDE_SECTION_LIMIT: usize = 4 << 20;
const WIDE_STASH_LIMIT: usize = 32 << 20;
/// Most frames one snapshot takes: a stash at its limit in chunks of 255 bytes, a character and the controls.
pub const MAX_SNAPSHOT_FRAMES: usize = WIDE_STASH_LIMIT / 255 + 8_192;

fn is_wide(stash: &[u8]) -> bool {
    stash.get(8..12) == Some(&D2RLOADER_VERSION.to_le_bytes()[..])
}

/// A full replacement, never a partial file. Realm clients receive an empty
/// character field and must keep both images off local persistent storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub generation: u64,
    pub final_save: bool,
    pub character: Vec<u8>,
    pub stash: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Snapshot(Snapshot),
    Result { nonce: u32, generation: u64, accepted: bool },
    /// A complete replacement mask for this player. Zero clears all three effects.
    Rewards { owner_id: u32, enabled: u8 },
}

/// The save version of a paired character image, which its shared stash must have too.
fn check_character(bytes: &[u8]) -> io::Result<u32> {
    if bytes.len() < 0xf9 || bytes.len() >= D2R_UPLOAD_LIMIT as usize || bytes[..4] != MAGIC
        || bytes[0xf8] != 3
        || bytes[8..12] != (bytes.len() as u32).to_le_bytes()
        || bytes[12..16] != checksum(bytes).to_le_bytes()
    {
        return Err(invalid("invalid native paired character header, length or checksum"));
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version == d2_save::d2r::DEFAULT_VERSION || d2_save::d2r::is_extended_version(version) {
        Ok(version)
    } else {
        Err(invalid("invalid native paired character header, length or checksum"))
    }
}

fn file_frames(character: &[u8], stash: &[u8], before: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let sections = if !character.is_empty() {
        sections_for(stash, check_character(character)?)?
    } else {
        sections_any(stash)?.0
    };
    let old = if is_wide(stash) && is_wide(before) { sections_any(before)?.0 } else { Vec::new() };
    let mut parts: Vec<Cow<'_, [u8]>> = Vec::with_capacity(sections.len());
    let mut at = 0;
    while at < sections.len() {
        let same = sections[at..].iter().zip(old.get(at..).unwrap_or_default()).take_while(|(a, b)| a == b).count();
        if same == 0 {
            parts.push(sections[at].into());
            at += 1;
        } else {
            let [low, high] = (same as u16).to_le_bytes();
            parts.push(vec![SAME, low, high].into());
            at += same;
        }
    }
    let mut frames = Vec::new();
    for file in std::iter::once(character).chain(parts.iter().map(|part| &part[..])) {
        for (i, data) in file.chunks(255).enumerate() {
            frames.push(Chunk {
                header: Header { length: data.len() as u8, new_file: (i == 0).into() },
                data: data.to_vec(), trailing: Vec::new(),
            }.encode());
        }
    }
    frames.push(Chunk::default().encode());
    Ok(frames)
}

/// A new connection always starts at zero. An absent local stash is represented
/// on the wire by a complete initialized file, never by a missing section.
pub fn upload_frames(character: &[u8], stash: &[u8], generation: u64) -> io::Result<Vec<Vec<u8>>> {
    if character.is_empty() || generation != 0 {
        return Err(invalid("expected an initial paired upload"));
    }
    let version = check_character(character)?;
    if stash.is_empty() {
        file_frames(character, &Stash::empty_bytes_for(version), &[])
    } else {
        file_frames(character, stash, &[])
    }
}

impl Snapshot {
    fn crc(&self) -> u32 {
        let mut h = crc32fast::Hasher::new();
        h.update(&self.generation.to_le_bytes());
        h.update(&[u8::from(self.final_save)]);
        h.update(&self.character);
        h.update(&self.stash);
        h.finalize()
    }

    /// The complete native stream, then its distinct server confirmation.
    pub fn frames(&self) -> io::Result<Vec<Vec<u8>>> {
        self.frames_after(&[])
    }

    /// [`Self::frames`] for a receiver whose last snapshot had the stash `before`. Empty: it has none.
    pub fn frames_after(&self, before: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        if self.generation == 0 {
            return Err(invalid("missing checkpoint generation"));
        }
        let mut frames = file_frames(&self.character, &self.stash, before)?;
        frames.push(Control {
            header: wire::Header { kind: CHECKPOINT, generation: self.generation },
            checkpoint: Some(wire::Checkpoint { final_save: self.final_save.into(), crc32: self.crc() }),
            ..Default::default()
        }.encode());
        Ok(frames)
    }
}

/// One bounded, ordered native transfer. A short packet never ends a file
/// by itself. A full-size last packet is also a valid file boundary.
#[derive(Default)]
struct Stream {
    character: Vec<u8>,
    stash: Vec<u8>,
    lengths: Vec<usize>,
    files: usize,
    continued: bool,
    ended: bool,
}

impl Stream {
    /// `before`: the stash of the last snapshot.
    fn push(&mut self, frame: &[u8], realm: bool, before: &[u8]) -> io::Result<bool> {
        if self.ended || frame.len() > 258 {
            return Err(invalid("unexpected save chunk"));
        }
        let packet = Chunk::decode(frame).map_err(invalid)?;
        if !packet.trailing.is_empty() {
            return Err(invalid("excess data in save chunk"));
        }
        let start = packet.header.new_file == 1;
        let char_files = usize::from(!realm);
        if packet.data.is_empty() {
            if start || self.files < char_files || self.lengths.len() < SECTION_COUNT {
                return Err(invalid("premature or invalid save terminator"));
            }
            let slices = if !realm {
                sections_for(&self.stash, check_character(&self.character)?)?
            } else {
                sections_any(&self.stash)?.0
            };
            if !slices.iter().map(|part| part.len()).eq(self.lengths.iter().copied()) {
                return Err(invalid("stash boundaries disagree with file lengths"));
            }
            self.ended = true;
            return Ok(true);
        }
        if start {
            let limit = if is_wide(&self.stash) { MAX_SHARED_PAGES } else { SHARED_PAGES } + SECTION_COUNT - SHARED_PAGES;
            if self.lengths.len() >= limit {
                return Err(invalid("too many save files"));
            }
            self.files += 1;
            if self.files > char_files {
                if let [SAME, low, high] = packet.data[..] {
                    let old = if is_wide(before) { sections_any(before)?.0 } else { Vec::new() };
                    let (at, count) = (self.lengths.len(), usize::from(u16::from_le_bytes([low, high])));
                    let same = old.get(at..at + count).filter(|same| !same.is_empty())
                        .ok_or_else(|| invalid("unknown stash sections named as unchanged"))?;
                    for part in same {
                        self.lengths.push(part.len());
                        self.stash.extend_from_slice(part);
                    }
                    self.continued = false;
                    return Ok(false);
                }
                self.lengths.push(0);
            }
        } else if !self.continued {
            return Err(invalid("unexpected file continuation"));
        }
        self.continued = packet.data.len() == 255;
        if self.files == char_files {
            if self.character.len() + packet.data.len() >= D2R_UPLOAD_LIMIT as usize {
                return Err(invalid("oversized character upload"));
            }
            self.character.extend(packet.data);
        } else {
            let length = self.lengths.last_mut().ok_or_else(|| invalid("unexpected file continuation"))?;
            *length += packet.data.len();
            let wide = is_wide(&self.stash) && self.stash.len() <= WIDE_STASH_LIMIT;
            if *length > if wide { WIDE_SECTION_LIMIT } else { usize::from(u16::MAX) } {
                return Err(invalid("oversized stash section"));
            }
            self.stash.extend(packet.data);
        }
        Ok(false)
    }

    fn finish(self, generation: u64, final_save: bool) -> Snapshot {
        Snapshot { generation, final_save, character: self.character, stash: self.stash }
    }
}

/// Server-side, one per admitted TCP/IP connection. Never construct on realm.
#[derive(Default)]
pub struct Upload {
    stream: Stream,
    closed: bool,
}

impl Upload {
    pub fn push(&mut self, frame: &[u8]) -> io::Result<Option<Snapshot>> {
        if self.closed {
            return Err(invalid("paired upload already closed"));
        }
        self.closed = true;
        if self.stream.push(frame, false, &[])? {
            return Ok(Some(std::mem::take(&mut self.stream).finish(0, false)));
        }
        self.closed = false;
        Ok(None)
    }
}

/// One inbox per connection. A framing error poisons the inbox and an orderly
/// final save seals it. Missing final confirmation cannot publish a partial pair.
pub struct Inbox {
    realm: bool,
    generation: u64,
    last_nonce: u32,
    stream: Stream,
    closed: bool,
    awaiting_snapshot: bool,
    /// The stash of the last snapshot.
    stash: Vec<u8>,
}

impl Inbox {
    pub fn new(generation: u64) -> Self {
        Self {
            realm: false, generation, stream: Stream::default(), last_nonce: 0,
            closed: false, awaiting_snapshot: false, stash: Vec::new(),
        }
    }

    /// For an owner that has uploaded `stash` itself: the first snapshot names what the server left as it was.
    pub fn after_upload(stash: &[u8]) -> Self {
        let stash = if stash.is_empty() { Stash::empty_bytes_for(D2RLOADER_VERSION) } else { stash.to_vec() };
        Self { stash, ..Self::new(0) }
    }

    pub fn realm() -> Self {
        Self { realm: true, ..Self::new(0) }
    }

    pub fn push(&mut self, frame: &[u8]) -> io::Result<Option<Update>> {
        if self.closed {
            return Err(invalid("closed stash inbox"));
        }
        let result = self.receive(frame);
        if result.is_err() {
            self.closed = true;
            self.stream = Stream::default();
        }
        result
    }

    fn receive(&mut self, frame: &[u8]) -> io::Result<Option<Update>> {
        match frame.first().copied() {
            Some(CHUNK) => {
                self.stream.push(frame, self.realm, &self.stash)?;
                return Ok(None);
            }
            Some(CONTROL) => (),
            _ => return Err(invalid("expected stash traffic")),
        }
        let msg = decode_control(frame)?;
        let generation = msg.header.generation;
        if let Some(rewards) = msg.rewards {
            if self.stream.files != 0 || self.awaiting_snapshot || generation != self.generation {
                return Err(invalid("out-of-order Chronicle appearance"));
            }
            return Ok(Some(Update::Rewards { owner_id: rewards.owner_id, enabled: rewards.enabled }));
        }
        if let Some(result) = msg.result {
            if self.stream.files != 0 || self.awaiting_snapshot || generation != self.generation
                || result.nonce <= self.last_nonce {
                return Err(invalid("out-of-order stash result"));
            }
            self.last_nonce = result.nonce;
            let accepted = result.accepted != 0;
            self.awaiting_snapshot = accepted;
            return Ok(Some(Update::Result { nonce: result.nonce, generation, accepted }));
        }
        let checkpoint = msg.checkpoint.ok_or_else(|| invalid("expected checkpoint"))?;
        if !self.stream.ended || Some(generation) != self.generation.checked_add(1) {
            return Err(invalid("incomplete or stale checkpoint"));
        }
        let snapshot = std::mem::take(&mut self.stream).finish(generation, checkpoint.final_save != 0);
        if snapshot.crc() != checkpoint.crc32 {
            return Err(invalid("checkpoint integrity failure"));
        }
        self.generation = generation;
        self.awaiting_snapshot = false;
        self.closed = snapshot.final_save;
        if is_wide(&snapshot.stash) {
            self.stash.clone_from(&snapshot.stash);
        }
        Ok(Some(Update::Snapshot(snapshot)))
    }
}

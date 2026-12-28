//! Opt-in native session profile. Exchange these blocks on the raw connection,
//! before the normal greeting, compression, login or saved character data.
//! The caller owns the connection deadline and closes on any negotiation failure.

use std::io::{self, Error, ErrorKind, Read, Write};

use d2_tables::DataProfile;
use d2_tables::environment::{Part, installed};

use crate::{d2r_door, d2r_rule_parts};
use crate::layout::d2r_profile::D2rProfile;
pub use crate::d2r_events::{
    CHEAT_RIGHT, DEBUG_LINES, DIFFICULTY_SCALING, DebugLines, Event, HIRELING_SPEEDS, MONSTER_DETAILS, MONSTER_STATUS, MonsterDetails, NEW_GAME, SHEET_HANDS, SheetHand, SheetHands, TERROR_ZONE, TerrorLevel, TerrorZone,
    WARLOCK_SKILL_SUCCESS, WARLOCK_STATE, WarlockMinion, WarlockState, decode_difficulty_scaling_request,
    decode_mod_message, encode_difficulty_scaling_request, encode_mod_message, frame_len,
};
pub use crate::d2r_mods::{
    ClientModEntry, MAX_MOD_MANIFEST_ENTRIES, MAX_MOD_MESSAGE_PAYLOAD, MAX_MOD_STRING_LEN,
    MOD_HANDSHAKE, MOD_MANIFEST, MOD_MESSAGE, MOD_REJECT, ModHandshake, ModManifest,
    ModManifestEntry, ModNegotiationError, ModReject, ModRejectIssue, ModRejectReason, SemVer,
    compare_semver, validate_mod_handshake, version_satisfies_min,
};
pub use crate::d2r_proof::{
    CHALLENGE_LEN, MACHINE_HASH_SIZE, MAX_PROOF_DETAIL_LEN, MAX_PROOF_TTL_SECS, MAX_TOKEN_LEN,
    PRESENTATION_HEADER_LEN, PROOF_ACTION_CHALLENGE, PROOF_ACTION_PRESENTATION,
    PROOF_ACTION_RESULT, PROOF_OPCODE, PROOF_PROTOCOL_VERSION, PROOF_SIZE, ProofChallenge,
    ProofNegotiationError, ProofPresentation, ProofResult, ProofStatus, SESSION_EXPIRED_MESSAGE,
};

pub const CAP_NATIVE_TABLES: u32 = 1;
pub const CAP_NATIVE_SAVE: u32 = 1 << 1;
pub const CAP_TERROR_ZONES: u32 = 1 << 2;
pub const CAP_WARLOCK: u32 = 1 << 3;
pub const CAP_MONSTER_STATUS: u32 = 1 << 4;
pub const CAP_HIRELING_SPEEDS: u32 = 1 << 7;
pub const CAP_DIFFICULTY_SCALING: u32 = 1 << 8;
pub const CAP_MOD_PROTOCOL: u32 = 1 << 9;
/// Explicit opt-in TLS channel-bound realm eligibility proof handshake (single `0xED` opcode with
/// a Challenge/Presentation/Result action byte).
/// Deliberately excluded from [`ALL_CAPABILITIES`] and [`STASH_CAPABILITIES`] so stock 1.14d and
/// standard native sessions never negotiate or probe proof extensions unless explicitly opted in.
pub const CAP_REALM_PROOF: u32 = 1 << 10;
pub const REQUIRED_CAPABILITIES: u32 = CAP_NATIVE_TABLES | CAP_NATIVE_SAVE;
pub const ALL_CAPABILITIES: u32 = REQUIRED_CAPABILITIES
    | CAP_TERROR_ZONES
    | CAP_WARLOCK
    | CAP_MONSTER_STATUS
    | CAP_HIRELING_SPEEDS
    | CAP_DIFFICULTY_SCALING
    | CAP_MOD_PROTOCOL;
/// Dedicated edition-three shared storage. Ordinary native games keep their original capabilities.
pub const CAP_SHARED_STASH: u32 = 1 << 6;
pub const STASH_CAPABILITIES: u32 = ALL_CAPABILITIES | CAP_SHARED_STASH;
/// Extended data profile wire encoding (10-bit stat IDs with `0x3FF` terminator, 2-byte attribute stat IDs).
pub const CAP_WIDE_STATS: u32 = 1 << 11;
/// The D2RLoader form of [`CAP_WIDE_STATS`]: 16-bit stat ids closed by `0xFFFF`, 32-bit stat parameters, 16-bit state
/// ids and 16-bit item packet lengths. Valid only together with [`CAP_WIDE_STATS`].
pub const CAP_D2RLOADER: u32 = 1 << 12;
/// Full native capabilities with extended wide-stat wire encoding enabled.
pub const EXTENDED_CAPABILITIES: u32 = ALL_CAPABILITIES | CAP_WIDE_STATS;
/// Full native capabilities with shared storage and extended wide-stat wire encoding enabled.
pub const EXTENDED_STASH_CAPABILITIES: u32 = STASH_CAPABILITIES | CAP_WIDE_STATS;
/// Full native capabilities with the D2RLoader wire encoding.
pub const D2RLOADER_CAPABILITIES: u32 = EXTENDED_CAPABILITIES | CAP_D2RLOADER;
/// Full native capabilities with shared storage and the D2RLoader wire encoding.
pub const D2RLOADER_STASH_CAPABILITIES: u32 = EXTENDED_STASH_CAPABILITIES | CAP_D2RLOADER;
pub const PROFILE_LEN: usize = 24;
pub const PROTOCOL_VERSION: u16 = 1;
pub const SAVE_VERSION: u32 = 105;
pub const LAYOUT_VERSION: u32 = 2;
/// Explicit opt-in extended 1.14d profile constants (used exclusively with [`CAP_REALM_PROOF`]).
pub const CLASSIC_114D_BUILD: u32 = 114;
pub const CLASSIC_114D_SAVE_VERSION: u32 = 96;
pub const CLASSIC_114D_LAYOUT_VERSION: u32 = 1;
/// Mandatory TLS 1.3 ALPN identifier for connections negotiating [`CAP_REALM_PROOF`].
pub const REALM_PROOF_ALPN: &[u8] = b"d2-realm-proof/1";
/// RFC 5705 / RFC 8446 TLS exporter label for 32-byte realm-proof channel binding.
pub const REALM_PROOF_EXPORTER_LABEL: &[u8] = b"EXPORTER-Channel-Binding";

impl crate::d2gs_messages::c2s::NewGame {
    /// Set the creator's choice for a game using negotiated native layout 2.
    /// The host checks eligibility separately. Do not apply this to classic games.
    #[must_use]
    pub fn with_d2r_terror_zones(mut self, enabled: bool) -> Self {
        self.unused_2b = i8::from(enabled);
        self
    }

    /// Read the native game option only after profile negotiation. Classic requests
    /// retain both unused bytes verbatim, including values other than zero and one.
    pub fn d2r_terror_zones(&self) -> io::Result<bool> {
        match self.unused_2b {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid("invalid native Terror Zone choice")),
        }
    }
}

const HELLO: u8 = 1;
const SELECT: u8 = 2;
const RESULT: u8 = 3;
/// Like [`SELECT`], and the player wants to be able to return ([`crate::resume`]). D2RLoader profile only.
const SELECT_KEPT: u8 = 4;
/// In place of a selection: the player returns to a session.
const RETURN: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub build: u32,
    pub save_version: u32,
    pub capabilities: u32,
    pub layout: u32,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

impl Profile {
    /// Construct a local selection. Each endpoint validates it before writing.
    pub const fn new(build: u32, capabilities: u32) -> Self {
        Self { build, save_version: SAVE_VERSION, capabilities, layout: LAYOUT_VERSION }
    }

    /// Explicit opt-in extended 1.14d profile requiring the TLS channel-bound realm eligibility proof.
    /// Keeps 1.14d classic wire layout (`build = 114`, `save_version = 96`, `layout = 1`) after proof acceptance.
    pub const fn extended_114d_proof() -> Self {
        Self {
            build: CLASSIC_114D_BUILD,
            save_version: CLASSIC_114D_SAVE_VERSION,
            capabilities: CAP_REALM_PROOF,
            layout: CLASSIC_114D_LAYOUT_VERSION,
        }
    }

    /// Returns `true` iff this profile is the explicit opt-in extended 1.14d realm-proof profile.
    pub const fn is_extended_114d_proof(self) -> bool {
        self.build == CLASSIC_114D_BUILD
            && self.save_version == CLASSIC_114D_SAVE_VERSION
            && self.layout == CLASSIC_114D_LAYOUT_VERSION
            && self.capabilities == CAP_REALM_PROOF
    }

    /// Opt this profile into the TLS channel-bound realm eligibility proof handshake.
    #[must_use]
    pub const fn with_realm_proof(mut self) -> Self {
        self.capabilities |= CAP_REALM_PROOF;
        self
    }

    pub const fn supports(self, capability: u32) -> bool {
        self.capabilities & capability == capability
    }

    /// Construct a local selection whose wide-stat capability follows `data_profile`.
    pub const fn for_data_profile(build: u32, capabilities: u32, data_profile: DataProfile) -> Self {
        let base = capabilities & !(CAP_WIDE_STATS | CAP_D2RLOADER);
        let capabilities = match data_profile {
            DataProfile::Legacy114d | DataProfile::D2r34Vanilla => base,
            DataProfile::D2r34Extended => base | CAP_WIDE_STATS,
            DataProfile::D2rLoader => base | CAP_WIDE_STATS | CAP_D2RLOADER,
        };
        Self::new(build, capabilities)
    }

    /// Same profile with the wide-stat capability set for `data_profile`.
    pub const fn with_data_profile(self, data_profile: DataProfile) -> Self {
        Self { capabilities: Self::for_data_profile(self.build, self.capabilities, data_profile).capabilities, ..self }
    }

    /// The data profile the negotiated capabilities select.
    pub const fn data_profile(self) -> DataProfile {
        if self.supports(CAP_WIDE_STATS | CAP_D2RLOADER) {
            DataProfile::D2rLoader
        } else if self.supports(CAP_WIDE_STATS) {
            DataProfile::D2r34Extended
        } else {
            DataProfile::D2r34Vanilla
        }
    }

    pub const fn stat_id_bits(self) -> u8 {
        self.data_profile().stat_id_bits()
    }

    pub const fn stat_id_terminator(self) -> u16 {
        self.data_profile().stat_id_terminator()
    }

    pub const fn shared_stash(self) -> bool {
        let base_caps = self.capabilities & !CAP_REALM_PROOF;
        self.build == 95032 && self.save_version == SAVE_VERSION && self.layout == LAYOUT_VERSION
            && matches!(base_caps, STASH_CAPABILITIES | EXTENDED_STASH_CAPABILITIES | D2RLOADER_STASH_CAPABILITIES)
    }

    pub fn validate(self) -> io::Result<()> {
        if self.is_extended_114d_proof() {
            return Ok(());
        }
        let base_caps = self.capabilities & !CAP_REALM_PROOF;
        let reason = if !matches!(self.build, 93847 | 95032) {
            "unsupported D2R data build"
        } else if self.save_version != SAVE_VERSION {
            "unsupported D2R save version"
        } else if self.layout != LAYOUT_VERSION {
            "unsupported D2R wire layout"
        } else if !self.shared_stash()
            && ((base_caps & REQUIRED_CAPABILITIES != REQUIRED_CAPABILITIES)
                || base_caps & !D2RLOADER_CAPABILITIES != 0
                || base_caps & (CAP_WIDE_STATS | CAP_D2RLOADER) == CAP_D2RLOADER)
        {
            "unsupported D2R capabilities"
        } else {
            return Ok(());
        };
        Err(Error::new(ErrorKind::InvalidInput, reason))
    }

    fn block(self, kind: u8, status: u8) -> io::Result<[u8; PROFILE_LEN]> {
        self.validate()?;
        D2rProfile {
            kind, status, protocol: PROTOCOL_VERSION, build: self.build,
            save_version: self.save_version, capabilities: self.capabilities, layout: self.layout,
            trailing: Vec::new(),
        }.encode().try_into().map_err(|_| invalid("invalid local profile length"))
    }

    fn check(self, data: &[u8], kind: u8) -> io::Result<u8> {
        self.validate()?;
        if data.len() != PROFILE_LEN {
            return Err(invalid("wrong D2R profile length"));
        }
        let profile = D2rProfile::decode(data).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        if profile.kind != kind || !profile.trailing.is_empty() {
            return Err(invalid("out-of-order D2R profile block"));
        }
        if profile.status != 0 {
            if kind != RESULT || profile.status > 5 {
                return Err(invalid("invalid D2R negotiation status"));
            }
            return Err(Error::new(ErrorKind::ConnectionRefused,
                format!("server rejected D2R profile (status {})", profile.status)));
        }
        // There is no common subset fallback. The selected profile is also the
        // contract for all table-dependent fields that follow this exchange.
        Ok(if profile.protocol != PROTOCOL_VERSION { 1 }
            else if profile.build != self.build { 2 }
            else if profile.save_version != self.save_version { 3 }
            else if profile.capabilities != self.capabilities { 4 }
            else if profile.layout != self.layout { 5 }
            else { 0 })
    }

    fn require(self, data: &[u8], kind: u8) -> io::Result<()> {
        match self.check(data, kind)? {
            0 => Ok(()),
            status => Err(invalid(format!("incompatible D2R profile (status {status})"))),
        }
    }

    /// The host writes this first, in place of sending an immediate greeting.
    pub fn hello(self) -> io::Result<[u8; PROFILE_LEN]> {
        self.block(HELLO, 0)
    }

    /// Check the offered profile before selecting it.
    pub fn select(self, hello: &[u8]) -> io::Result<[u8; PROFILE_LEN]> {
        self.require(hello, HELLO)?;
        self.block(SELECT, 0)
    }

    fn select_kept(self, hello: &[u8]) -> io::Result<[u8; PROFILE_LEN]> {
        self.require(hello, HELLO)?;
        self.block(SELECT_KEPT, 0)
    }

    /// Whether the player can return to a session of this profile after its connection died.
    pub fn keepable(self) -> bool {
        self.data_profile() == DataProfile::D2rLoader
    }

    pub(crate) fn come_back(self, hello: &[u8]) -> io::Result<[u8; PROFILE_LEN]> {
        self.require(hello, HELLO)?;
        self.block(RETURN, 0)
    }

    /// Send the returned block even on a well-formed mismatch. Only a true
    /// second value permits the host to send the greeting.
    pub fn answer(self, selection: &[u8]) -> io::Result<([u8; PROFILE_LEN], bool)> {
        self.answer_to(selection, SELECT)
    }

    fn answer_to(self, selection: &[u8], kind: u8) -> io::Result<([u8; PROFILE_LEN], bool)> {
        let status = self.check(selection, kind)?;
        Ok((self.block(RESULT, status)?, status == 0))
    }

    /// The client waits for acceptance before sending the character.
    pub fn accepted(self, result: &[u8]) -> io::Result<()> {
        self.require(result, RESULT)
    }
}

pub(crate) fn receive(stream: &mut impl Read) -> io::Result<[u8; PROFILE_LEN]> {
    let mut block = [0; PROFILE_LEN];
    stream.read_exact(&mut block[..1])?;
    // In particular, never wait on a classic host that already sent 0xAF
    // and is itself waiting for the login request.
    if block[0] != b'D' {
        return Err(invalid("expected a D2R session profile"));
    }
    stream.read_exact(&mut block[1..])?;
    Ok(block)
}

pub fn negotiate_server<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    negotiate_server_with_mods(stream, profile, &ModManifest::default()).map(|_| ())
}

/// Negotiate the native D2R session profile and, when [`CAP_MOD_PROTOCOL`] is enabled on `profile`,
/// perform the 0xE9 (`ModManifest`) -> 0xEA (`ModHandshake`) -> 0xEB (`ModReject`) mod handshake
/// before the `0xAF` greeting.
pub fn negotiate_server_with_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    manifest: &ModManifest,
) -> io::Result<ModHandshake> {
    if profile.supports(CAP_REALM_PROOF) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "profile requires realm proof negotiation (use negotiate_server_with_proof)",
        ));
    }
    if profile.supports(CAP_MOD_PROTOCOL) {
        manifest.validate()?;
    }
    negotiate_server_profile_blocks(stream, profile)?;
    if !profile.supports(CAP_MOD_PROTOCOL) {
        return Ok(ModHandshake::default());
    }
    negotiate_server_mod_blocks(stream, profile, manifest, installed())
}

/// What a player wants from the server after the profile.
pub enum Opening {
    /// A session that ends with its connection.
    Plain,
    /// A session its player can return to.
    Kept(crate::resume::Secret),
    /// The player returns; [`crate::resume::Sessions`] takes over.
    Return,
}

/// [`negotiate_server_with_mods`] for a listener whose players may return.
pub fn negotiate_server_opening<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    manifest: &ModManifest,
) -> io::Result<Opening> {
    if !profile.keepable() || profile.supports(CAP_REALM_PROOF) {
        return negotiate_server_with_mods(stream, profile, manifest).map(|_| Opening::Plain);
    }
    let opening = match serve_choice(stream, profile)? {
        Choice::Return => return Ok(Opening::Return),
        Choice::Plain => Opening::Plain,
        Choice::Kept => Opening::Kept(crate::resume::Secret::offer(stream)?),
    };
    if profile.supports(CAP_MOD_PROTOCOL) {
        negotiate_server_mod_blocks(stream, profile, manifest, installed())?;
    }
    Ok(opening)
}

/// [`negotiate_server_with_proof_and_mods`] for a listener whose players may return. A return needs no proof of the
/// login: its secret was agreed on after one, on a line that the proof was bound to.
pub fn negotiate_server_opening_with_proof<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    challenge: &ProofChallenge,
    verify: impl FnOnce(&ProofPresentation) -> ProofResult,
    manifest: &ModManifest,
) -> io::Result<(Opening, ModHandshake)> {
    if !profile.keepable() {
        let (_, handshake) = negotiate_server_with_proof_and_mods(stream, profile, challenge, verify, manifest)?;
        return Ok((Opening::Plain, handshake));
    }
    if !profile.supports(CAP_REALM_PROOF) {
        return Err(Error::new(ErrorKind::InvalidInput, "the realm proof requires CAP_REALM_PROOF"));
    }
    if profile.supports(CAP_MOD_PROTOCOL) {
        manifest.validate()?;
    }
    challenge.validate()?;
    let choice = serve_choice(stream, profile)?;
    if let Choice::Return = choice {
        return Ok((Opening::Return, ModHandshake::default()));
    }
    negotiate_server_proof_blocks(stream, challenge, verify)?;
    let opening = if let Choice::Kept = choice { Opening::Kept(crate::resume::Secret::offer(stream)?) } else { Opening::Plain };
    let handshake = if profile.supports(CAP_MOD_PROTOCOL) {
        negotiate_server_mod_blocks(stream, profile, manifest, installed())?
    } else {
        ModHandshake::default()
    };
    Ok((opening, handshake))
}

/// Serves only a returning player, on a line that brought nothing else that would admit anybody.
pub fn negotiate_server_return<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    match serve_choice(stream, profile)? {
        Choice::Return => Ok(()),
        _ => Err(Error::new(ErrorKind::PermissionDenied, "only a returning player is admitted")),
    }
}

enum Choice {
    Plain,
    Kept,
    Return,
}

fn serve_choice<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<Choice> {
    stream.write_all(&profile.hello()?)?;
    stream.flush()?;
    let selection = receive(stream)?;
    let kind = selection[4];
    if kind == RETURN {
        profile.require(&selection, RETURN)?;
        return Ok(Choice::Return);
    }
    let kept = kind == SELECT_KEPT;
    let (result, accepted) = profile.answer_to(&selection, if kept { SELECT_KEPT } else { SELECT })?;
    stream.write_all(&result)?;
    stream.flush()?;
    if !accepted {
        return Err(invalid("client selected a different D2R profile"));
    }
    Ok(if kept { Choice::Kept } else { Choice::Plain })
}

/// [`negotiate_client_with_mods`] for a session the player can return to.
pub fn negotiate_client_kept<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    installed_mods: &[ClientModEntry],
) -> Result<(ModManifest, crate::resume::Secret), ModNegotiationError> {
    choose_kept(stream, profile)?;
    let secret = crate::resume::Secret::accept(stream)?;
    if !profile.supports(CAP_MOD_PROTOCOL) {
        return Ok((ModManifest::default(), secret));
    }
    let manifest = exchange_mod_blocks(stream, profile, |manifest| installed_of(manifest, installed_mods))?;
    Ok((manifest, secret))
}

fn choose_kept<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    let selection = profile.select_kept(&receive(stream)?)?;
    stream.write_all(&selection)?;
    stream.flush()?;
    profile.accepted(&receive(stream)?)
}

/// The server's mods this client has.
fn installed_of(manifest: &ModManifest, installed_mods: &[ClientModEntry]) -> ModHandshake {
    let mods = installed_mods.iter().filter(|m| manifest.mods.iter().any(|s| s.mod_id == m.mod_id)).cloned().collect();
    ModHandshake { mods, refusal_reason: None }
}

fn negotiate_server_profile_blocks<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    stream.write_all(&profile.hello()?)?;
    stream.flush()?;
    let (result, accepted) = profile.answer(&receive(stream)?)?;
    stream.write_all(&result)?;
    stream.flush()?;
    if !accepted {
        return Err(invalid("client selected a different D2R profile"));
    }
    Ok(())
}

fn negotiate_server_mod_blocks<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    manifest: &ModManifest,
    rules: &[Part],
) -> io::Result<ModHandshake> {
    stream.write_all(&manifest.encode()?)?;
    if profile.supports(CAP_D2RLOADER) {
        stream.write_all(&d2r_rule_parts::encode(rules))?;
    }
    let door = profile.supports(CAP_D2RLOADER).then(d2r_door::host);
    let asked = door.as_ref().map(d2r_door::ask);
    if let Some((frame, _)) = &asked {
        stream.write_all(frame)?;
    }
    stream.flush()?;
    let turned_away = match door.zip(asked) {
        Some((door, (_, salt))) => d2r_door::refusal(stream, &door, &salt)?,
        None => None,
    };
    let handshake = ModHandshake::read_from(stream)?;
    let mut outcome = validate_mod_handshake(manifest, &handshake);
    if let Some(why) = turned_away.filter(|_| outcome.accepted) {
        outcome = ModReject::rejected(why, Vec::new());
    }
    stream.write_all(&outcome.encode()?)?;
    stream.flush()?;
    if outcome.accepted {
        Ok(handshake)
    } else {
        Err(Error::new(ErrorKind::PermissionDenied, outcome.message))
    }
}

/// Negotiate an explicit opt-in profile requiring [`CAP_REALM_PROOF`] (such as
/// [`Profile::extended_114d_proof`]) on the server side, executing `D2RX` followed by
/// the `0xED` Challenge/Presentation/Result exchange and leaving any subsequent protocol frames (`0xE9..0xEB` when
/// [`CAP_MOD_PROTOCOL`] is also set, or `0xAF` otherwise) on `stream`.
pub fn negotiate_server_profile_and_proof<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    challenge: &ProofChallenge,
    verify: impl FnOnce(&ProofPresentation) -> ProofResult,
) -> io::Result<ProofPresentation> {
    if !profile.supports(CAP_REALM_PROOF) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "negotiate_server_profile_and_proof requires CAP_REALM_PROOF",
        ));
    }
    challenge.validate()?;
    negotiate_server_profile_blocks(stream, profile)?;
    negotiate_server_proof_blocks(stream, challenge, verify)
}

/// Negotiate an explicit opt-in profile requiring [`CAP_REALM_PROOF`] without [`CAP_MOD_PROTOCOL`]
/// (such as [`Profile::extended_114d_proof`]) on the server side:
/// 1. `D2RX` `HELLO` / `SELECT` / `RESULT` (exact profile match, zero downgrade/fallback).
/// 2. `0xED` [`ProofChallenge`] -> `0xED` [`ProofPresentation`] -> `0xED` [`ProofResult`] (action byte).
///
/// Fails closed if `CAP_REALM_PROOF` is absent or if verification returns any status other than
/// [`ProofStatus::Accepted`]. Must be invoked over an authenticated TLS 1.3 stream (`ALPN =
/// d2-realm-proof/1`, session tickets disabled) where `verify` binds the live TLS exporter value.
pub fn negotiate_server_with_proof<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    challenge: &ProofChallenge,
    verify: impl FnOnce(&ProofPresentation) -> ProofResult,
) -> io::Result<ProofPresentation> {
    if profile.supports(CAP_MOD_PROTOCOL) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "profile also negotiates CAP_MOD_PROTOCOL (use negotiate_server_with_proof_and_mods)",
        ));
    }
    negotiate_server_profile_and_proof(stream, profile, challenge, verify)
}

/// Like [`negotiate_server_with_proof`], additionally performing the `0xE9..0xEB` mod handshake
/// after proof acceptance when [`CAP_MOD_PROTOCOL`] is also enabled on `profile`.
pub fn negotiate_server_with_proof_and_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    challenge: &ProofChallenge,
    verify: impl FnOnce(&ProofPresentation) -> ProofResult,
    manifest: &ModManifest,
) -> io::Result<(ProofPresentation, ModHandshake)> {
    if !profile.supports(CAP_REALM_PROOF) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "negotiate_server_with_proof_and_mods requires CAP_REALM_PROOF",
        ));
    }
    if profile.supports(CAP_MOD_PROTOCOL) {
        manifest.validate()?;
    }
    challenge.validate()?;
    negotiate_server_profile_blocks(stream, profile)?;
    let presentation = negotiate_server_proof_blocks(stream, challenge, verify)?;
    let handshake = if profile.supports(CAP_MOD_PROTOCOL) {
        negotiate_server_mod_blocks(stream, profile, manifest, installed())?
    } else {
        ModHandshake::default()
    };
    Ok((presentation, handshake))
}

fn negotiate_server_proof_blocks<S: Read + Write>(
    stream: &mut S,
    challenge: &ProofChallenge,
    verify: impl FnOnce(&ProofPresentation) -> ProofResult,
) -> io::Result<ProofPresentation> {
    stream.write_all(&challenge.encode()?)?;
    stream.flush()?;
    let presentation = match ProofPresentation::read_from(stream) {
        Ok(pres) => pres,
        Err(err) => {
            let status = match err.kind() {
                ErrorKind::Unsupported => Some(ProofStatus::VersionMismatch),
                ErrorKind::InvalidData => Some(ProofStatus::Malformed),
                _ => None,
            };
            if let Some(status) = status {
                let rej = ProofResult::rejected(status, err.to_string());
                if let Ok(encoded) = rej.encode() {
                    let _ = stream.write_all(&encoded);
                    let _ = stream.flush();
                }
            }
            return Err(err);
        }
    };
    let outcome = verify(&presentation);
    stream.write_all(&outcome.encode()?)?;
    stream.flush()?;
    if outcome.is_accepted() {
        Ok(presentation)
    } else {
        Err(Error::new(
            ErrorKind::PermissionDenied,
            if outcome.detail.is_empty() {
                format!("realm proof rejected ({:?})", outcome.status)
            } else {
                outcome.detail
            },
        ))
    }
}

pub fn negotiate_client<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    negotiate_client_with_mods(stream, profile, &[])
        .map(|_| ())
        .map_err(|err| match err {
            ModNegotiationError::Rejected(reject) => {
                Error::new(ErrorKind::ConnectionRefused, reject.message)
            }
            ModNegotiationError::Io(io_err) => io_err,
        })
}

/// Negotiate the native D2R session profile and, when [`CAP_MOD_PROTOCOL`] is enabled, respond
/// to the server's `0xE9` [`ModManifest`] with matching `installed_mods` (`0xEA`) and check the
/// server's `0xEB` [`ModReject`] decision before reading the `0xAF` greeting.
pub fn negotiate_client_with_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    installed_mods: &[ClientModEntry],
) -> Result<ModManifest, ModNegotiationError> {
    exchange_client_mods(stream, profile, |manifest| installed_of(manifest, installed_mods))
}

/// Like [`negotiate_client_with_mods`], allowing the caller to inspect the server's [`ModManifest`]
/// and construct a custom [`ModHandshake`] (including an optional `refusal_reason`).
pub fn exchange_client_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    build_handshake: impl FnOnce(&ModManifest) -> ModHandshake,
) -> Result<ModManifest, ModNegotiationError> {
    if profile.supports(CAP_REALM_PROOF) {
        return Err(ModNegotiationError::Io(Error::new(
            ErrorKind::InvalidInput,
            "profile requires realm proof negotiation (use negotiate_client_with_proof)",
        )));
    }
    negotiate_client_profile_blocks(stream, profile)?;
    if !profile.supports(CAP_MOD_PROTOCOL) {
        return Ok(ModManifest::default());
    }
    exchange_mod_blocks(stream, profile, build_handshake)
}

fn negotiate_client_profile_blocks<S: Read + Write>(stream: &mut S, profile: Profile) -> io::Result<()> {
    profile.validate()?;
    let selection = profile.select(&receive(stream)?)?;
    stream.write_all(&selection)?;
    stream.flush()?;
    profile.accepted(&receive(stream)?)
}

/// The client's part of the mod handshake, on a stream that already agreed on `profile`.
pub fn exchange_mod_blocks<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    build_handshake: impl FnOnce(&ModManifest) -> ModHandshake,
) -> Result<ModManifest, ModNegotiationError> {
    negotiate_client_mod_blocks(stream, profile, installed(), build_handshake)
}

fn negotiate_client_mod_blocks<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    rules: &[Part],
    build_handshake: impl FnOnce(&ModManifest) -> ModHandshake,
) -> Result<ModManifest, ModNegotiationError> {
    let manifest = ModManifest::read_from(stream)?;
    let refusal = if profile.supports(CAP_D2RLOADER) {
        let theirs = d2r_rule_parts::read_from(stream)?;
        let answer = d2r_door::answer(stream, &d2r_door::guest())?;
        stream.write_all(&answer)?;
        d2r_rule_parts::refusal(rules, &theirs)
    } else {
        None
    };
    let mut handshake = build_handshake(&manifest);
    if refusal.is_some() {
        handshake.refusal_reason = Some(d2r_rule_parts::REFUSAL.to_owned());
    }
    stream.write_all(&handshake.encode()?)?;
    stream.flush()?;
    let outcome = ModReject::read_from(stream)?;
    if outcome.accepted {
        Ok(manifest)
    } else {
        Err(ModNegotiationError::Rejected(refusal.unwrap_or(outcome)))
    }
}

/// Negotiate an explicit opt-in profile requiring [`CAP_REALM_PROOF`] (such as
/// [`Profile::extended_114d_proof`]) on the client side:
/// 1. `D2RX` `HELLO` / `SELECT` / `RESULT` (rejects stock servers immediately without probing).
/// 2. `0xED` [`ProofChallenge`] -> `0xED` [`ProofPresentation`] -> `0xED` [`ProofResult`] (action byte).
pub fn negotiate_client_profile_and_proof<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
) -> Result<ProofChallenge, ProofNegotiationError> {
    if !profile.supports(CAP_REALM_PROOF) {
        return Err(ProofNegotiationError::Io(Error::new(
            ErrorKind::InvalidInput,
            "negotiate_client_profile_and_proof requires CAP_REALM_PROOF",
        )));
    }
    negotiate_client_profile_blocks(stream, profile)?;
    negotiate_client_proof_blocks(stream, build_presentation).map(|(challenge, _)| challenge)
}

fn negotiate_client_proof_blocks<S: Read + Write>(
    stream: &mut S,
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
) -> Result<(ProofChallenge, ProofPresentation), ProofNegotiationError> {
    let challenge = ProofChallenge::read_from(stream)?;
    let presentation = build_presentation(&challenge)?;
    stream.write_all(&presentation.encode()?)?;
    stream.flush()?;
    let result = ProofResult::read_from(stream)?;
    if result.is_accepted() {
        Ok((challenge, presentation))
    } else {
        Err(ProofNegotiationError::Rejected(result))
    }
}

/// Negotiate an explicit opt-in profile requiring [`CAP_REALM_PROOF`] without [`CAP_MOD_PROTOCOL`]
/// (such as [`Profile::extended_114d_proof`]) on the client side.
pub fn negotiate_client_with_proof<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
) -> Result<ProofChallenge, ProofNegotiationError> {
    if profile.supports(CAP_MOD_PROTOCOL) {
        return Err(ProofNegotiationError::Io(Error::new(
            ErrorKind::InvalidInput,
            "profile also negotiates CAP_MOD_PROTOCOL",
        )));
    }
    negotiate_client_profile_and_proof(stream, profile, build_presentation)
}

/// The client side of a combined realm-proof and mod negotiation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProofOutcome {
    /// The negotiated profile without [`CAP_REALM_PROOF`]: the contract for every table-dependent field that follows.
    pub base_profile: Profile,
    /// The server's mod manifest, present when [`CAP_MOD_PROTOCOL`] was negotiated and the server accepted this client's mods.
    pub manifest_accepted: Option<ModManifest>,
    pub challenge: ProofChallenge,
    pub presentation: ProofPresentation,
}

/// Failure of [`negotiate_client_proof_and_mods`]: the proof stage or the mod stage.
#[derive(Debug)]
pub enum ProofAndModsError {
    Proof(ProofNegotiationError),
    Mods(ModNegotiationError),
}

impl std::fmt::Display for ProofAndModsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Proof(err) => err.fmt(f),
            Self::Mods(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ProofAndModsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Proof(err) => Some(err),
            Self::Mods(err) => Some(err),
        }
    }
}

impl From<ProofNegotiationError> for ProofAndModsError {
    fn from(err: ProofNegotiationError) -> Self {
        Self::Proof(err)
    }
}

impl From<ModNegotiationError> for ProofAndModsError {
    fn from(err: ModNegotiationError) -> Self {
        Self::Mods(err)
    }
}

impl From<io::Error> for ProofAndModsError {
    fn from(err: io::Error) -> Self {
        Self::Proof(ProofNegotiationError::Io(err))
    }
}

/// Client side of [`negotiate_server_with_proof_and_mods`] on one stream: `D2RX`, the `0xED` proof exchange, then
/// (when [`CAP_MOD_PROTOCOL`] is also set) the `0xE9`–`0xEB` handshake advertising the `installed_mods` the server lists.
/// The stream is left before the `0xAF` greeting; continue with `Session::resume_after_proof`.
pub fn negotiate_client_proof_and_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    installed_mods: &[ClientModEntry],
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
) -> Result<ProofOutcome, ProofAndModsError> {
    prove_and_exchange_mods(stream, profile, installed_mods, build_presentation, false).map(|(outcome, _)| outcome)
}

/// [`negotiate_client_proof_and_mods`] for a session the player can return to; its profile is [`Profile::keepable`].
pub fn negotiate_client_proof_kept<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    installed_mods: &[ClientModEntry],
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
) -> Result<(ProofOutcome, crate::resume::Secret), ProofAndModsError> {
    let (outcome, secret) = prove_and_exchange_mods(stream, profile, installed_mods, build_presentation, true)?;
    Ok((outcome, secret.expect("agreed on")))
}

fn prove_and_exchange_mods<S: Read + Write>(
    stream: &mut S,
    profile: Profile,
    installed_mods: &[ClientModEntry],
    build_presentation: impl FnOnce(&ProofChallenge) -> Result<ProofPresentation, ProofNegotiationError>,
    kept: bool,
) -> Result<(ProofOutcome, Option<crate::resume::Secret>), ProofAndModsError> {
    if !profile.supports(CAP_REALM_PROOF) {
        return Err(ProofNegotiationError::Io(Error::new(
            ErrorKind::InvalidInput,
            "negotiate_client_proof_and_mods requires CAP_REALM_PROOF",
        ))
        .into());
    }
    if kept {
        choose_kept(stream, profile).map_err(ProofNegotiationError::Io)?;
    } else {
        negotiate_client_profile_blocks(stream, profile).map_err(ProofNegotiationError::Io)?;
    }
    let (challenge, presentation) = negotiate_client_proof_blocks(stream, build_presentation)?;
    let secret = kept.then(|| crate::resume::Secret::accept(stream)).transpose().map_err(ProofNegotiationError::Io)?;
    let manifest_accepted = if profile.supports(CAP_MOD_PROTOCOL) {
        Some(exchange_mod_blocks(stream, profile, |manifest| installed_of(manifest, installed_mods))?)
    } else {
        None
    };
    let base_profile = Profile { capabilities: profile.capabilities & !CAP_REALM_PROOF, ..profile };
    Ok((ProofOutcome { base_profile, manifest_accepted, challenge, presentation }, secret))
}

#[cfg(test)]
#[path = "d2r_tests.rs"]
mod tests;

#[cfg(test)]
mod proof_and_mods_tests {
    use super::*;
    use d2_transport::PeerStream;
    use std::thread;

    fn proof_profile(mods: bool) -> Profile {
        let caps = if mods { ALL_CAPABILITIES } else { REQUIRED_CAPABILITIES };
        Profile::new(95032, caps).with_realm_proof()
    }

    fn presentation(_challenge: &ProofChallenge) -> ProofPresentation {
        ProofPresentation::new(vec![0xAB; PROOF_SIZE], vec![0xCD; 64], [7; MACHINE_HASH_SIZE])
    }

    #[test]
    fn combined_negotiation_matches_the_server_over_a_peer_stream() {
        let profile = proof_profile(true);
        let challenge = ProofChallenge::new(30, [9; 32]);
        let manifest = ModManifest { mods: vec![] };
        let (mut client, mut server) = PeerStream::test_pair().unwrap();
        let served = {
            let challenge = challenge.clone();
            thread::spawn(move || {
                negotiate_server_with_proof_and_mods(
                    &mut server,
                    profile,
                    &challenge,
                    |_| ProofResult::accepted(),
                    &manifest,
                )
                .unwrap()
            })
        };
        let outcome = negotiate_client_proof_and_mods(&mut client, profile, &[], |c| Ok(presentation(c))).unwrap();
        let (seen, handshake) = served.join().unwrap();
        assert_eq!(outcome.challenge, challenge);
        assert_eq!(outcome.presentation, seen);
        assert_eq!(outcome.base_profile, Profile::new(95032, ALL_CAPABILITIES));
        assert_eq!(outcome.manifest_accepted, Some(ModManifest::default()));
        assert!(handshake.mods.is_empty());
    }

    #[test]
    fn without_the_mod_capability_no_mod_blocks_are_exchanged() {
        let profile = proof_profile(false);
        let challenge = ProofChallenge::new(30, [1; 32]);
        let (mut client, mut server) = PeerStream::test_pair().unwrap();
        let served = {
            let challenge = challenge.clone();
            thread::spawn(move || {
                negotiate_server_with_proof(&mut server, profile, &challenge, |_| ProofResult::accepted()).unwrap()
            })
        };
        let outcome = negotiate_client_proof_and_mods(&mut client, profile, &[], |c| Ok(presentation(c))).unwrap();
        served.join().unwrap();
        assert_eq!(outcome.manifest_accepted, None);
        assert_eq!(outcome.base_profile, Profile::new(95032, REQUIRED_CAPABILITIES));
    }

    #[test]
    fn a_proof_rejection_is_reported_as_a_proof_error() {
        let profile = proof_profile(true);
        let challenge = ProofChallenge::new(30, [2; 32]);
        let (mut client, mut server) = PeerStream::test_pair().unwrap();
        let served = thread::spawn(move || {
            negotiate_server_with_proof_and_mods(
                &mut server,
                profile,
                &challenge,
                |_| ProofResult::rejected(ProofStatus::Malformed, "no"),
                &ModManifest::default(),
            )
        });
        let error = negotiate_client_proof_and_mods(&mut client, profile, &[], |c| Ok(presentation(c))).unwrap_err();
        assert!(matches!(error, ProofAndModsError::Proof(ProofNegotiationError::Rejected(_))), "{error}");
        assert!(served.join().unwrap().is_err());
    }

    #[test]
    fn a_profile_without_the_proof_capability_is_refused_before_any_io() {
        let (mut client, _server) = PeerStream::test_pair().unwrap();
        let error = negotiate_client_proof_and_mods(&mut client, Profile::new(95032, ALL_CAPABILITIES), &[], |c| {
            Ok(presentation(c))
        })
        .unwrap_err();
        assert!(matches!(error, ProofAndModsError::Proof(ProofNegotiationError::Io(_))));
    }
}

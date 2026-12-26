//! The host's rule tables and settings (0xEF), sent after the mod manifest under D2RLoader. A guest whose own files
//! differ refuses to join, and its player reads which files they are.

use std::io::{self, Error, ErrorKind, Read};

use d2_tables::environment::{Part, differences};

use crate::d2r_mods::ModReject;
use crate::layout::d2r_rule_parts as wire;

pub const RULE_PARTS: u8 = 0xef;
/// What the host reads when a guest's files differ.
pub(crate) const REFUSAL: &str = "the tables or settings of the mods differ";
/// More names than these do not fit the notice.
const NAMES_SHOWN: usize = 12;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, message.into())
}

pub(crate) fn encode(parts: &[Part]) -> Vec<u8> {
    let parts: Vec<_> = parts
        .iter()
        .filter(|p| (1..=128).contains(&p.name.len()))
        .take(4096)
        .map(|p| wire::Part { digest: p.digest, name_len: p.name.len() as u8, name: p.name.clone().into_bytes() })
        .collect();
    wire::D2rRuleParts { header: wire::Header { count: parts.len() as u16 }, parts, trailing: Vec::new() }.encode()
}

/// Reads the one frame and nothing after it.
pub(crate) fn read_from(stream: &mut impl Read) -> io::Result<Vec<Part>> {
    let mut raw = vec![0; 3];
    stream.read_exact(&mut raw)?;
    if raw[0] != RULE_PARTS {
        return Err(invalid(format!("expected the host's rules (0x{RULE_PARTS:02X}), got 0x{:02X}", raw[0])));
    }
    for _ in 0..u16::from_le_bytes([raw[1], raw[2]]) {
        let mut fixed = [0; 9];
        stream.read_exact(&mut fixed)?;
        raw.extend(fixed);
        let start = raw.len();
        raw.resize(start + usize::from(fixed[8]), 0);
        stream.read_exact(&mut raw[start..])?;
    }
    let parts = wire::D2rRuleParts::decode(&raw).map_err(|e| invalid(e.to_string()))?.parts;
    let part = |p: wire::Part| {
        let name = String::from_utf8(p.name).map_err(|_| invalid("a rule file has no readable name"))?;
        Ok(Part { name, digest: p.digest })
    };
    parts.into_iter().map(part).collect()
}

/// Why a guest with `ours` cannot play by the rules of `theirs`. A side without a list has nothing to compare.
pub(crate) fn refusal(ours: &[Part], theirs: &[Part]) -> Option<ModReject> {
    if ours.is_empty() || theirs.is_empty() {
        return None;
    }
    let names = differences(ours, theirs);
    let (settings, tables): (Vec<_>, Vec<_>) = names.iter().map(String::as_str).partition(|name| name.ends_with(".toml"));
    let line = |what: &str, names: &[&str]| {
        let more = names.len().saturating_sub(NAMES_SHOWN);
        let shown = names[..names.len() - more].join(", ");
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        (!names.is_empty()).then(|| format!("{what}: {shown}{more}"))
    };
    let lines: Vec<_> = [line("Tables", &tables), line("Settings", &settings)].into_iter().flatten().collect();
    (!lines.is_empty()).then(|| ModReject {
        accepted: false,
        message: format!("Your mod files are not the host's. Both need the same version of the mod.\n{}", lines.join("\n")),
        issues: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(list: &[(&str, u64)]) -> Vec<Part> {
        list.iter().map(|&(name, digest)| Part { name: name.into(), digest }).collect()
    }

    #[test]
    fn the_list_reads_back_and_leaves_what_follows() {
        let list = parts(&[("skills", 7), ("whirlwind.toml", u64::MAX)]);
        let mut stream = encode(&list);
        stream.extend([0xEB, 1]);
        let mut stream = std::io::Cursor::new(stream);
        assert_eq!(read_from(&mut stream).unwrap(), list);
        assert_eq!(stream.get_ref().len() as u64 - stream.position(), 2);
    }

    #[test]
    fn a_refusal_names_the_files_that_differ() {
        let host = parts(&[("armor", 1), ("skills", 2), ("whirlwind.toml", 3)]);
        assert!(refusal(&host, &host).is_none());
        assert!(refusal(&[], &host).is_none());
        let text = refusal(&parts(&[("armor", 1), ("skills", 9)]), &host).unwrap().message;
        assert!(text.ends_with("\nTables: skills\nSettings: whirlwind.toml"), "{text}");
    }
}

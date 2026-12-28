//! One bounded request per process, or one after another (`realm-characters`). Reserve stdout for the save or its
//! summary.
use std::{
    collections::{HashMap, hash_map::Entry},
    error::Error,
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use d2_gs::open_game::D2R_UPLOAD_LIMIT;
use d2_save::{
    d2r::game_version,
    layout::d2r_head::{D2rHead, HeaderLadder, Params, Reader},
};
use d2_server::{
    RuntimeProfile,
    character::{native_load::NativeTables, native_starter},
    data_source::{DataRoot, DataSource},
    seed::streams::FORCED_SEED_SENTINEL,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Starter {
    name: String,
    class: u8,
    hardcore: bool,
    ladder: bool,
    #[serde(default)]
    edition: Option<u8>,
}

pub(super) enum Action {
    Create,
    Inspect,
}

impl Action {
    /// One byte more than a request may have.
    fn limit(&self) -> u64 {
        match self {
            Action::Create => 4097,
            Action::Inspect => u64::from(D2R_UPLOAD_LIMIT),
        }
    }
}

fn options(mut args: impl Iterator<Item = OsString>) -> Result<DataRoot, &'static str> {
    let mut native = false;
    let mut path = None;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--d2r") if !native => native = true,
            Some("--data-dir") if path.is_none() => {
                let value = args.next().filter(|v| !v.is_empty()).ok_or("missing --data-dir value")?;
                path = Some(PathBuf::from(value));
            }
            _ => return Err("expected --d2r and --data-dir PATH exactly once"),
        }
    }
    if !native {
        return Err("realm character tools require --d2r");
    }
    Ok(DataRoot::native_d2r(path.ok_or("missing --data-dir PATH")?))
}

fn confirmed_act(towns: &[u8]) -> Option<u8> {
    let mut marked = towns.iter().copied().filter(|town| town & 0x80 != 0);
    let act = marked.next()? & 0x7f;
    (act < 5 && marked.next().is_none()).then_some(act)
}

/// The tables of one edition: read once, however many characters are asked for.
type Opened = HashMap<u8, (DataSource, NativeTables)>;

fn opened<'a>(root: &DataRoot, opened: &'a mut Opened, edition: u8) -> Result<&'a mut (DataSource, NativeTables), Box<dyn Error>> {
    Ok(match opened.entry(edition) {
        Entry::Occupied(ready) => ready.into_mut(),
        Entry::Vacant(place) => {
            let mut source = root.for_native_edition(edition).open(edition != game_version::CLASSIC)?;
            let tables = NativeTables::read(&mut source)?;
            place.insert((source, tables))
        }
    })
}

fn create(root: &DataRoot, tables: &mut Opened, input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    // Struct deserialization also accepts positional arrays. This command
    // requires named fields so a new field cannot shift an older request.
    if !input.trim_ascii_start().starts_with(b"{") {
        return Err("expected one realm character object".into());
    }
    let req: Starter = serde_json::from_slice(input)?;
    let edition = req.edition.unwrap_or(game_version::WARLOCK);
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let (source, _) = opened(root, tables, edition)?;
    Ok(native_starter::create_for_edition(
        source, &req.name, req.class, edition, req.hardcore, req.ladder,
        FORCED_SEED_SENTINEL, u32::try_from(seconds)?,
    )?)
}

fn inspect(root: &DataRoot, tables: &mut Opened, input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let head = D2rHead::read(&mut Reader::new(input), &Params {})
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid native realm character"))?;
    let HeaderLadder::LadderV104(ladder) = &head.header.ladder else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid native realm character").into());
    };
    let edition = ladder.game_version;
    if !matches!(edition, game_version::CLASSIC | game_version::EXPANSION | game_version::WARLOCK) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid native realm character edition").into());
    }
    let expansion = edition != game_version::CLASSIC;
    let save = opened(root, tables, edition)?.1.inspect_realm(input)?;
    let header = &save.head.header;
    let progression = header.progression & 0x1f;
    // The edition determines expansion. Only the three mode flags
    // below come from the status byte. The gateway packs titles itself.
    let flags = (header.status & (0x04 | 0x08 | 0x40)) | if expansion { 0x20 } else { 0 };
    let acts = if expansion { 5 } else { 4 };
    let summary = serde_json::json!({
        "version": save.version(), "edition": save.game_version(),
        "name": save.name(), "class": save.class(), "level": save.level(),
        "flags": flags, "progression": progression,
        "max_difficulty": (progression / acts).min(2),
        "act": confirmed_act(&header.town),
        "appearance": &header.component[..11], "colors": &header.comp_color[..11],
    });
    let mut bytes = serde_json::to_vec(&summary)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn answer(root: &DataRoot, tables: &mut Opened, action: &Action, input: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    if input.is_empty() || input.len() as u64 >= action.limit() {
        return Err("invalid realm character request length".into());
    }
    match action {
        Action::Create => create(root, tables, input),
        Action::Inspect => inspect(root, tables, input),
    }
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    action: Action,
    runtime_profile: RuntimeProfile,
) -> Result<(), Box<dyn Error>> {
    let root = options(args)?.with_data_profile(runtime_profile.data_profile)?;
    let mut input = Vec::new();
    io::stdin().lock().take(action.limit()).read_to_end(&mut input)?;
    let bytes = answer(&root, &mut Opened::new(), &action, &input)?;
    let mut output = io::stdout().lock();
    output.write_all(&bytes)?;
    output.flush()?;
    Ok(())
}

/// Answers requests until the input ends, because reading the tables takes seconds and an answer milliseconds.
pub(super) fn serve(args: impl Iterator<Item = OsString>, runtime_profile: RuntimeProfile) -> Result<(), Box<dyn Error>> {
    let root = options(args)?.with_data_profile(runtime_profile.data_profile)?;
    let mut tables = Opened::new();
    opened(&root, &mut tables, game_version::WARLOCK)?;
    talk(io::stdin().lock(), io::stdout().lock(), |action, input| answer(&root, &mut tables, &action, input))
}

/// A request is a line `create SIZE` or `inspect SIZE` and that many bytes. The reply is a line with its size and
/// the bytes; size 0 refuses the request.
fn talk(
    mut requests: impl BufRead,
    mut replies: impl Write,
    mut answer: impl FnMut(Action, &[u8]) -> Result<Vec<u8>, Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    loop {
        let mut line = String::new();
        if requests.by_ref().take(32).read_line(&mut line)? == 0 {
            return Ok(());
        }
        let (action, size) = match line.trim_end().split_once(' ') {
            Some(("create", size)) => (Action::Create, size),
            Some(("inspect", size)) => (Action::Inspect, size),
            _ => return Err("expected create SIZE or inspect SIZE".into()),
        };
        let size: u32 = size.parse()?;
        if u64::from(size) >= action.limit() {
            return Err("the realm character request is too long".into());
        }
        let mut input = vec![0; size as usize];
        requests.read_exact(&mut input)?;
        let reply = answer(action, &input).unwrap_or_else(|error| {
            eprintln!("d2-server: {error}");
            Vec::new()
        });
        writeln!(replies, "{}", reply.len())?;
        replies.write_all(&reply)?;
        replies.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realm_character_tools_require_one_native_installation() {
        for args in [
            "", "--data-dir data", "--d2r", "--d2r --data-dir",
            "--d2r --d2r --data-dir data", "--d2r --data-dir a --data-dir b",
            "--d2r --data-dir data --data legacy", "--d2r --data-dir data --d2r-unverified-build",
        ] {
            assert!(options(args.split_whitespace().map(OsString::from)).is_err(), "{args}");
        }
        assert!(options(["--data-dir", "saved data", "--d2r"].into_iter().map(OsString::from))
            .unwrap().is_native_d2r());
        assert_eq!(confirmed_act(&[0x80, 0, 0]), Some(0));
        assert_eq!(confirmed_act(&[0, 0x84, 0]), Some(4));
        for banks in [[0x83, 0, 0x80], [0, 0, 4], [0, 0x85, 0]] {
            assert_eq!(confirmed_act(&banks), None);
        }
    }

    #[test]
    fn one_process_answers_request_after_request() {
        let mut replies = Vec::new();
        let requests: &[u8] = b"create 3\nnewinspect 4\nsave\ninspect 4\ngood";
        // The third request starts with a stray line end: the talk stops instead of guessing.
        let end = talk(requests, &mut replies, |action, input| match (action, input) {
            (Action::Create, b"new") => Ok(b"made\n".to_vec()),
            (Action::Inspect, b"save") => Err("a bad save".into()),
            other => panic!("{:?}", other.1),
        });
        assert!(end.is_err());
        assert_eq!(replies, b"5\nmade\n0\n");
        assert!(talk(&b""[..], Vec::new(), |_, _| unreachable!()).is_ok());
        assert!(talk(&b"create 4097\n"[..], Vec::new(), |_, _| unreachable!()).is_err());
    }
}

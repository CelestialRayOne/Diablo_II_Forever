//! `.build.info` and the build and CDN configuration files of the active build.
use super::*;

pub(crate) struct Config {
    pub io: Arc<io::InstallIo>,
    pub build_sha: Key32,
    pub version: String,
    /// The `vfs-root` manifest's encoding key.
    pub root_key: Key,
    /// `vfs-root` and `vfs-N`: (content key, encoding key, decoded size).
    pub roots: BTreeMap<String, (Key, Key, usize)>,
    /// Bytes of `.build.info` and the two configuration files.
    pub total_bytes: usize,
    build: BTreeMap<String, Vec<String>>,
    /// The full path of `.build.info`.
    build_info: PathBuf,
    /// The fingerprint of the `.build.info` last hashed, once it has settled.
    fingerprint: Mutex<Option<io::Fingerprint>>,
}

/// A full 32-digit hexadecimal key.
pub(crate) fn key(s: &str) -> Result<Key> {
    if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(corrupt("invalid hexadecimal key"));
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| corrupt("invalid hexadecimal key"))?;
    }
    Ok(out)
}

pub(crate) fn hex(k: &[u8]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

/// A storage path of the `data` namespace in its lookup form: ASCII, lower case, `/` separators, without the
/// `data:` prefix, with no empty, `.` or `..` component and no `:`.
pub(crate) fn original_path(path: &str, max: usize) -> Result<String> {
    check_text(path, max)?;
    let p = path.strip_prefix("data:").unwrap_or(path).replace('\\', "/").to_ascii_lowercase();
    check_components(&p)?;
    Ok(p)
}

/// The checks of [`original_path`] on a path that is already in lookup form (lower case, `/` separators, no
/// `data:` prefix).
pub(crate) fn check_original(path: &str, max: usize) -> Result<()> {
    check_text(path, max)?;
    check_components(path)
}

fn check_text(path: &str, max: usize) -> Result<()> {
    if path.is_empty() || path.len() > max || !path.is_ascii() || path.bytes().any(|b| b < 32 || b == 127) {
        return Err(corrupt("invalid storage path"));
    }
    Ok(())
}

fn check_components(p: &str) -> Result<()> {
    if p.split('/').any(|s| s.is_empty() || matches!(s, "." | "..") || s.contains(':')) {
        return Err(corrupt("unsafe storage path"));
    }
    Ok(())
}

/// `key = value value ...` lines; `#` starts a comment.
fn document(b: &[u8]) -> Result<BTreeMap<String, Vec<String>>> {
    let text = std::str::from_utf8(b).map_err(|_| corrupt("configuration is not UTF-8"))?;
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (k, v) = line.split_once('=').ok_or_else(|| corrupt("configuration line without '='"))?;
        let values = v.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        if map.insert(k.trim().to_owned(), values).is_some() {
            return Err(corrupt("duplicate configuration key"));
        }
    }
    Ok(map)
}

/// A configuration file, stored under its own MD5 in `Data/config/xx/yy/`.
fn load_config(io: &Arc<io::InstallIo>, k: &str, w: &mut Work) -> Result<Vec<u8>> {
    let expected = key(k)?;
    let p = Path::new("Data/config").join(&k[..2]).join(&k[2..4]).join(k);
    let b = io.read_file(&p, 1 << 20, w)?;
    if md5(&b) != expected {
        return Err(corrupt("configuration file differs from its key"));
    }
    Ok(b)
}

/// `name = <content key> <encoding key>` with `name-size = <decoded> <encoded>`.
fn spec(m: &BTreeMap<String, Vec<String>>, name: &str) -> Result<(Key, Key, usize)> {
    let keys = m.get(name).ok_or_else(|| corrupt(format!("configuration lacks {name}")))?;
    let sizes = m.get(&format!("{name}-size")).ok_or_else(|| corrupt(format!("configuration lacks {name}-size")))?;
    if keys.len() != 2 || sizes.len() != 2 {
        return Err(corrupt("configured keys or sizes"));
    }
    let n = sizes[0].parse().map_err(|_| corrupt("invalid configured decoded size"))?;
    Ok((key(&keys[0])?, key(&keys[1])?, n))
}

impl Config {
    /// Reads the active build. `expected`: the SHA-256 `.build.info` must have.
    pub fn open(root: &Path, expected: Option<Key32>, w: &mut Work) -> Result<Self> {
        let io = io::InstallIo::new(root)?;
        io.enumerate(Path::new("Data"), 1 << 16)?;
        let (bi, build_info, fingerprint) = io.read_file_versioned(Path::new(".build.info"), 1 << 20, w)?;
        let sha: Key32 = Sha256::digest(&bi).into();
        if expected.is_some_and(|e| e != sha) {
            return Err(Error::ChangedContext);
        }
        let text = std::str::from_utf8(&bi).map_err(|_| corrupt(".build.info is not UTF-8"))?;
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        // `Name!TYPE:size|...` header, then `|`-separated rows.
        let heads: Vec<_> = lines
            .next()
            .ok_or_else(|| corrupt("empty .build.info"))?
            .split('|')
            .map(|s| s.split('!').next().unwrap_or(""))
            .collect();
        let col = |n: &str| heads.iter().position(|h| *h == n).ok_or_else(|| corrupt(format!(".build.info lacks {n}")));
        let active = col("Active")?;
        let bk = col("Build Key")?;
        let ck = col("CDN Key")?;
        let version = col("Version")?;
        let mut selected = None;
        for line in lines {
            let row: Vec<_> = line.split('|').collect();
            if row.get(active) == Some(&"1") {
                if selected.is_some() {
                    return Err(corrupt("more than one active build"));
                }
                selected = Some(row);
            }
        }
        let row = selected.ok_or_else(|| corrupt("no active build"))?;
        let field = |i: usize| {
            row.get(i).copied().filter(|s| !s.is_empty()).ok_or_else(|| corrupt("active build field missing"))
        };
        let build_bytes = load_config(&io, field(bk)?, w)?;
        let cdn_bytes = load_config(&io, field(ck)?, w)?;
        let build = document(&build_bytes)?;
        document(&cdn_bytes)?;
        let mut roots = BTreeMap::new();
        let manifest = |k: &str| {
            k == "vfs-root"
                || k.strip_prefix("vfs-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        };
        for name in build.keys().filter(|k| manifest(k)) {
            roots.insert(name.clone(), spec(&build, name)?);
        }
        let root_key = roots
            .get("vfs-root")
            .ok_or_else(|| Error::Unsupported("the build has no TVFS vfs-root manifest".into()))?
            .1;
        Ok(Self {
            io,
            build_sha: sha,
            version: field(version)?.into(),
            root_key,
            roots,
            total_bytes: bi.len() + build_bytes.len() + cdn_bytes.len(),
            build,
            build_info,
            fingerprint: Mutex::new(fingerprint.settled().then_some(fingerprint)),
        })
    }

    /// [`Error::ChangedContext`] if `.build.info` has another SHA-256 than at open: it is read and hashed.
    pub fn check(&self) -> Result<()> {
        let (bytes, _, fingerprint) =
            self.io.read_file_versioned(Path::new(".build.info"), 1 << 20, &mut Work::new(1 << 20))?;
        if <Key32>::from(Sha256::digest(bytes)) != self.build_sha {
            return Err(Error::ChangedContext);
        }
        *self.fingerprint.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            fingerprint.settled().then_some(fingerprint);
        Ok(())
    }

    /// [`Self::check`] only when the fingerprint of `.build.info` differs from the one last hashed, or that
    /// one had not settled yet.
    pub fn check_fingerprint(&self) -> Result<()> {
        let known = *self.fingerprint.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if known.is_some() && io::InstallIo::fingerprint(&self.build_info) == known {
            return Ok(());
        }
        self.check()
    }

    pub fn encoding(&self) -> Result<(Key, Key, usize)> {
        spec(&self.build, "encoding")
    }

    pub fn encoded_size(&self, name: &str) -> Result<usize> {
        self.build
            .get(&format!("{name}-size"))
            .and_then(|v| v.get(1))
            .ok_or_else(|| corrupt("missing encoded size"))?
            .parse()
            .map_err(|_| corrupt("invalid encoded size"))
    }
}

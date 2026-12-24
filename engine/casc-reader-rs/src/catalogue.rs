//! Enumeration of the files of the `data` namespace.
use super::*;
use std::collections::BTreeSet;

/// The files a walk of the manifests found, before they are named and described: each name (in `text`, as
/// the manifest spells it) with its spans.
#[derive(Default)]
struct Found {
    text: String,
    files: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    spans: Vec<tvfs::Span>,
    /// The path being visited.
    path: String,
}

/// A file of the storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The storage path in lookup form: lower case, `/` separators, without the `data:` prefix
    /// (for example `data/global/excel/skills.txt`).
    pub path: String,
    /// Decoded size.
    pub size: u64,
    /// The content key (MD5 of the file) of a single-span file; the key of the first span otherwise.
    pub content_key: Key,
    /// Whether ENCODING and the local indices name the data of every span: a hint, [`Storage::read`] still
    /// proves every key.
    pub available: bool,
    /// Number of spans (1 to 224): the parts the file is stored in, each with its own content key.
    pub spans: usize,
}

/// What a folder listing found under a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File { size: u64, available: bool },
    Folder,
}

/// One child of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    /// The name inside the folder (lower case).
    pub name: String,
    pub kind: EntryKind,
}

impl Storage {
    /// Every file of the storage, sorted by path. Built once and kept.
    fn all_entries(&self) -> Result<&[Entry]> {
        if let Some(entries) = self.catalogue.get() {
            return Ok(entries);
        }
        let built = self.build_catalogue()?;
        Ok(self.catalogue.get_or_init(|| built))
    }

    /// Every file below `folder` (any depth), sorted by path. `folder` is a storage path as for
    /// [`Storage::read`]; an empty string, `data` or `data:` lists the whole namespace.
    pub fn list(&self, folder: &str) -> Result<Vec<Entry>> {
        self.checked(self.list_impl(folder))
    }

    fn list_impl(&self, folder: &str) -> Result<Vec<Entry>> {
        let all = self.all_entries()?;
        let trimmed = folder.trim_end_matches(['/', '\\']);
        let prefix = if trimmed.is_empty() || trimmed == "data:" {
            String::new()
        } else {
            let mut p = config::original_path(trimmed, self.limits.path_bytes)?;
            p.push('/');
            p
        };
        let start = all.partition_point(|e| e.path.as_str() < prefix.as_str());
        Ok(all[start..].iter().take_while(|e| e.path.starts_with(&prefix)).cloned().collect())
    }

    /// The files and folders directly in `folder`, sorted by name.
    pub fn list_dir(&self, folder: &str) -> Result<Vec<DirEntry>> {
        let entries = self.list(folder)?;
        let trimmed = folder.trim_end_matches(['/', '\\']);
        let skip = if trimmed.is_empty() || trimmed == "data:" {
            0
        } else {
            config::original_path(trimmed, self.limits.path_bytes)?.len() + 1
        };
        let mut out: BTreeMap<String, EntryKind> = BTreeMap::new();
        for e in &entries {
            let rest = &e.path[skip..];
            match rest.split_once('/') {
                Some((name, _)) => {
                    out.entry(name.to_owned()).or_insert(EntryKind::Folder);
                }
                None => {
                    out.insert(rest.to_owned(), EntryKind::File { size: e.size, available: e.available });
                }
            }
        }
        Ok(out.into_iter().map(|(name, kind)| DirEntry { name, kind }).collect())
    }

    /// Walks every manifest reachable from `vfs-root` and keeps the files of the `data` namespace.
    fn build_catalogue(&self) -> Result<Vec<Entry>> {
        let mut work = Work::new(self.limits.work);
        let budget = self
            .limits
            .metadata_retained
            .checked_sub(self.stats.metadata_bytes)
            .ok_or(Error::Limit("catalogue memory"))?;
        let mut stack = BTreeSet::new();
        let mut found = Found::default();
        self.visit_catalogue(self.config.root_key, "", &mut stack, &mut work, &mut found)?;
        // The files are named and described on several threads, each part against all the work left; the
        // parts are counted in order, so the first failing part reports.
        let Found { text, files, spans, .. } = found;
        let left = work.left;
        let described = par::groups(&files, 1024, |part| {
            let mut w = Work::new(left);
            let out = part
                .iter()
                .map(|(name, at)| self.entry_of(&text[name.clone()], &spans[at.clone()], &mut w))
                .collect::<Result<Vec<_>>>();
            (out, left - w.left)
        });
        drop((text, files, spans));
        let mut entries = Vec::new();
        for (part, used) in described {
            let part = part?;
            work.add(used)?;
            entries.try_reserve_exact(part.len()).map_err(|_| Error::Limit("catalogue allocation"))?;
            entries.extend(part);
        }
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        // A name listed twice must name the same file.
        let mut duplicate = false;
        entries.dedup_by(|later, kept| {
            let same = later.path == kept.path;
            duplicate |= same && later != kept;
            same
        });
        if duplicate {
            return Err(corrupt("two different files under one name"));
        }
        // Each name is charged once.
        let charge =
            entries.iter().try_fold(0usize, |n, e| n.checked_add(e.path.len() + 2 * std::mem::size_of::<Entry>()));
        if charge.is_none_or(|charge| charge > budget) {
            return Err(Error::Limit("catalogue memory"));
        }
        entries.shrink_to_fit();
        Ok(entries)
    }

    /// The entry of the file `name` (below `data:`, as the manifest spells it) with `spans`.
    fn entry_of(&self, name: &str, spans: &[tvfs::Span], work: &mut Work) -> Result<Entry> {
        let mut path = String::new();
        path.try_reserve_exact(name.len()).map_err(|_| Error::Limit("catalogue path allocation"))?;
        path.push_str(name);
        path.make_ascii_lowercase();
        // The lookup form of the name (as `config::original_path` makes it), in place where it already is.
        if path.contains('\\') || path.starts_with("data:") {
            path = config::original_path(&path, self.limits.path_bytes)?;
        } else {
            config::check_original(&path, self.limits.path_bytes)?;
        }
        let (content_key, size, available) = self.describe(spans, work)?;
        Ok(Entry { path, size, content_key, available, spans: spans.len() })
    }

    fn visit_catalogue(
        &self,
        key: Key,
        prefix: &str,
        stack: &mut BTreeSet<Key>,
        work: &mut Work,
        found: &mut Found,
    ) -> Result<()> {
        if stack.len() >= self.limits.depth || !stack.insert(key) {
            return Err(corrupt("recursive TVFS mount"));
        }
        let root = self.roots.get(&key).ok_or_else(|| corrupt("missing TVFS manifest"))?;
        root.visit_files(self.limits, work, |name, spans, work| {
            let name = name.trim_end_matches('/');
            let sep = if prefix.is_empty() {
                ""
            } else if prefix == "data" {
                ":"
            } else {
                "/"
            };
            let len = prefix.len() + sep.len() + name.len();
            if len > self.limits.path_bytes {
                return Err(Error::Limit("TVFS mounted path length"));
            }
            work.add(len)?;
            let path = &mut found.path;
            path.clear();
            path.push_str(prefix);
            path.push_str(sep);
            path.push_str(name);
            const FILES: &str = "data:data/";
            let file = path.get(..FILES.len()).is_some_and(|p| p.eq_ignore_ascii_case(FILES));
            if !(file || path.eq_ignore_ascii_case("data")) {
                return Ok(());
            }
            if let [span] = spans {
                work.add(self.roots.len())?;
                let mut mounts = self.roots.iter().filter(|(k, _)| k.starts_with(&span.ekey));
                if let Some((&mount, target)) = mounts.next() {
                    if mounts.next().is_some() || span.offset != 0 || span.length != target.decoded_len() {
                        return Err(corrupt("ambiguous or inexact TVFS mount"));
                    }
                    let mut path = std::mem::take(path);
                    path.make_ascii_lowercase();
                    let visited = self.visit_catalogue(mount, &path, stack, work, found);
                    found.path = path;
                    return visited;
                }
            }
            if file {
                // The name without its `data:` prefix; it is put in lookup form when the file is described.
                let start = found.text.len();
                found.text.push_str(&path["data:".len()..]);
                let at = found.spans.len();
                found.spans.extend_from_slice(spans);
                found.files.push((start..found.text.len(), at..found.spans.len()));
            }
            Ok(())
        })?;
        stack.remove(&key);
        Ok(())
    }
}

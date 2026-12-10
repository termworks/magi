//! Path candidates for `@` completion, gitignore-aware. Walked here rather than by the `ignore`
//! crate: that crate reaches `globset` and `regex-automata`, eight hundred kilobytes of binary to
//! rank filenames in a popup eight rows tall. `ignoring::Rule` covers the patterns people write.

mod ignoring;

use ignoring::Ignores;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CACHE_TTL: Duration = Duration::from_secs(5);

/// How deep to walk. The popup shows eight rows; a deep tree costs a keystroke's latency for
/// candidates nobody scrolls to.
const MAX_DEPTH: usize = 6;

/// How many entries to collect before giving up on the walk.
const MAX_ENTRIES: usize = 4000;

/// List paths under `root` matching the directory part of `query`.
///
/// The query's final segment is left to the fuzzy ranker; only its directory prefix narrows
/// the walk, so `src/ma` scans `src/` rather than the whole tree.
#[must_use]
pub fn list(root: &Path, query: &str) -> Vec<String> {
    let prefix = query.rfind('/').map_or("", |i| &query[..=i]);
    let base = root.join(prefix);
    if !base.is_dir() {
        return Vec::new();
    }
    // From the root, not from `base`: a `.gitignore` at the top of the tree is what says
    // `target/` is uninteresting, and starting the search inside `src/` would never read it.
    let mut ignores = Ignores::from(root);
    let mut out = Vec::new();
    walk(root, &base, 0, &mut ignores, &mut out);
    out.sort();
    out
}

type CachedEntries = HashMap<String, (Instant, Vec<String>)>;

/// Cached directory listings for `@` completion.
#[derive(Clone)]
pub struct Cache {
    root: PathBuf,
    entries: Arc<Mutex<CachedEntries>>,
}

impl Cache {
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Populates the root listing in the cache.
    pub fn warm(&self) {
        let found = list(&self.root, "");
        if let Ok(mut map) = self.entries.lock() {
            map.insert(String::new(), (Instant::now(), found));
        }
    }

    /// Returns candidates for `query`, serving cached results within `CACHE_TTL`.
    #[must_use]
    pub fn list(&self, query: &str) -> Vec<String> {
        let prefix = query.rfind('/').map_or("", |i| &query[..=i]);
        let now = Instant::now();
        if let Ok(map) = self.entries.lock() {
            if let Some((at, items)) = map.get(prefix)
                && now.duration_since(*at) < CACHE_TTL
            {
                return items.clone();
            }
            if !prefix.is_empty()
                && let Some((at, root_items)) = map.get("")
                && now.duration_since(*at) < CACHE_TTL
                && root_items.len() < MAX_ENTRIES
            {
                return root_items
                    .iter()
                    .filter(|p| p.starts_with(prefix))
                    .cloned()
                    .collect();
            }
        }
        let found = list(&self.root, query);
        if let Ok(mut map) = self.entries.lock() {
            if map.len() >= 16 {
                map.clear();
            }
            map.insert(prefix.to_owned(), (now, found.clone()));
        }
        found
    }

    /// Returns cached path candidates annotated with rough token counts (`path\t~N tok`).
    #[must_use]
    pub fn list_annotated(&self, query: &str) -> Vec<String> {
        self.list(query)
            .into_iter()
            .map(|entry| {
                if entry.ends_with('/') {
                    return entry;
                }
                let hint = std::fs::metadata(self.root.join(&entry))
                    .ok()
                    .map(|meta| format_token_hint(meta.len()))
                    .unwrap_or_default();
                if hint.is_empty() {
                    entry
                } else {
                    format!("{entry}\t{hint}")
                }
            })
            .collect()
    }
}

/// Format a byte length into a rough token-count hint (`~420 tok`, `~3.2k tok`).
#[must_use]
pub fn format_token_hint(bytes: u64) -> String {
    let tokens = bytes.saturating_add(3) / 4;
    if tokens == 0 {
        return String::new();
    }
    if tokens < 1_000 {
        format!("~{tokens} tok")
    } else {
        let tenths = (tokens * 10) / 1_000;
        format!("~{}.{}k tok", tenths / 10, tenths % 10)
    }
}

/// Walk one directory, and its children while there is room and depth left.
fn walk(root: &Path, here: &Path, depth: usize, ignores: &mut Ignores, out: &mut Vec<String>) {
    if depth >= MAX_DEPTH || out.len() >= MAX_ENTRIES {
        return;
    }
    ignores.read(here);
    let Ok(entries) = std::fs::read_dir(here) else {
        return;
    };
    // Sorted, because `read_dir` order is arbitrary: this sort decides which entries survive
    // `MAX_ENTRIES`, which has to be the same set every time or the list flickers.
    let mut found: Vec<std::fs::DirEntry> = entries.flatten().collect();
    found.sort_by_key(std::fs::DirEntry::file_name);

    for entry in found {
        if out.len() >= MAX_ENTRIES {
            return;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Hidden entries are not offered, and `.git` least of all.
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let folder = path.is_dir();
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let mut shown = relative.to_string_lossy().into_owned();
        if ignores.hides(&shown, folder) {
            continue;
        }
        if folder {
            shown.push('/');
        }
        out.push(shown);
        if folder {
            walk(root, &path, depth + 1, ignores, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use magi_model::scratch::Scratch;

    /// A fixture tree of its own, because these tests run on parallel threads and a shared
    /// directory means one test deleting another's files mid-walk.
    fn fixture(name: &str) -> Scratch {
        let dir = Scratch::new("magi-paths", name);
        std::fs::create_dir_all(dir.join("src")).expect("mkdir src");
        std::fs::create_dir_all(dir.join("target")).expect("mkdir target");
        std::fs::write(dir.join(".gitignore"), "target/\nvendored/\n").expect("write ignore");
        std::fs::create_dir_all(dir.join("vendored")).expect("mkdir vendored");
        std::fs::write(dir.join("src/main.rs"), "").expect("write");
        std::fs::write(dir.join("src/lib.rs"), "").expect("write");
        std::fs::write(dir.join("Cargo.toml"), "").expect("write");
        std::fs::write(dir.join("target/debris"), "").expect("write");
        std::fs::write(dir.join("vendored/huge.rs"), "").expect("write");
        dir
    }

    #[test]
    fn files_and_directories_are_listed_relative_to_the_root() {
        let dir = fixture("listing");
        let found = list(&dir, "");
        assert!(found.contains(&"Cargo.toml".to_owned()), "{found:?}");
        assert!(found.contains(&"src/".to_owned()), "{found:?}");
        assert!(found.contains(&"src/main.rs".to_owned()), "{found:?}");
    }

    #[test]
    fn gitignored_paths_are_not_offered() {
        let dir = fixture("ignored");
        let found = list(&dir, "");
        assert!(!found.iter().any(|p| p.starts_with("target")), "{found:?}");
        assert!(
            !found.iter().any(|p| p.starts_with("vendored")),
            "{found:?}"
        );
    }

    #[test]
    fn an_ignored_directory_is_not_walked_into() {
        // Not just hidden from the list: descending into `target/` on every keystroke is the
        // latency this whole walk is bounded to avoid.
        let dir = fixture("descent");
        let found = list(&dir, "");
        assert!(
            !found.iter().any(|p| p.contains("debris")),
            "it walked in anyway: {found:?}"
        );
    }

    #[test]
    fn dotfiles_are_not_offered() {
        let dir = fixture("dotfiles");
        let found = list(&dir, "");
        assert!(!found.iter().any(|p| p.starts_with('.')), "{found:?}");
    }

    #[test]
    fn a_directory_prefix_narrows_the_walk() {
        let dir = fixture("prefix");
        let found = list(&dir, "src/ma");
        assert!(!found.is_empty(), "the prefix directory is scanned");
        assert!(found.iter().all(|p| p.starts_with("src/")), "{found:?}");
    }

    #[test]
    fn a_missing_directory_yields_nothing_rather_than_failing() {
        let dir = fixture("missing");
        assert!(list(&dir, "nope/").is_empty());
    }

    #[test]
    fn the_walk_is_bounded_however_deep_the_tree_goes() {
        // A recursive walk with no floor is a stack overflow waiting for a symlinked loop or a
        // node_modules nobody ignored.
        let dir = Scratch::new("magi-paths", "deep");
        let mut at = dir.to_path_buf();
        for level in 0..20 {
            at = at.join(format!("level{level}"));
        }
        std::fs::create_dir_all(&at).expect("mkdir deep");
        let found = list(&dir, "");
        assert!(
            found.iter().all(|p| p.matches('/').count() <= MAX_DEPTH),
            "it went deeper than {MAX_DEPTH}"
        );
    }
}

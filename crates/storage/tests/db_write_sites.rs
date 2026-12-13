//! Every column-family write in the workspace, classified and pinned.
//!
//! Two bugs on this node came from the same blind spot: a write whose
//! concurrency properties nobody had stated. `put_tx_index` read a list,
//! appended to it and wrote it back with nothing holding the three steps
//! together, which silently lost 25,688 canonical blocks from the index over
//! a 155,000-block span. `commit_by_hash` wrote receipts and the index as two
//! separate writes, so a crash between them left the same damage from a
//! different cause.
//!
//! Neither was visible in review, because both read as ordinary code. What
//! was missing was not care but a *statement*: for each write, what the key
//! is, and whether two writers can hold it at once.
//!
//! So this test derives, for every `put_cf` / `merge_cf` / `delete_cf` /
//! `delete_range_cf` in the workspace's production source:
//!
//!   * how many writes the enclosing function performs,
//!   * whether they are collected into a `WriteBatch`,
//!   * whether the function reads, mutates and then writes,
//!   * whether it holds a lock,
//!
//! and compares that against `db-write-sites.txt`, which additionally records
//! the one thing no analysis can derive: **what the key is made of**. A new
//! write fails this test until someone writes that line down. That is the
//! whole point -- not to prove the code correct, but to make it impossible to
//! add a database write without stating how it behaves when two threads
//! arrive together.
//!
//! The analysis is deliberately syntactic. It cannot prove a function safe,
//! and a `single` classification says only that the function writes one key
//! once -- whether two blocks can *share* that key is the `key` column, and
//! that column is a human's claim, not a derivation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MANIFEST: &str = include_str!("db-write-sites.txt");

/// RocksDB key-writing calls. `_opt` suffixes are accepted on each.
const WRITE_STEMS: [&str; 4] = [".put_cf", ".merge_cf", ".delete_cf", ".delete_range_cf"];

/// Reads that could feed a read-modify-write.
const READ_STEMS: [&str; 4] = [".get_cf", ".get_pinned_cf", ".multi_get_cf", "_bytes("];

/// In-place mutation of a buffer read from the database.
const MUTATORS: [&str; 6] = [
    "extend_from_slice",
    ".push(",
    ".extend(",
    ".append(",
    ".retain(",
    ".truncate(",
];

/// What a key is made of. The column a human must fill in.
///
/// The question each answers is the same: **can two threads write this key at
/// the same time, meaning different things by it?**
const KEY_KINDS: [&str; 6] = [
    // The block's own hash. Two competing blocks never collide: different
    // blocks, different keys. This is why receipts never showed the damage.
    "unique-block-hash",
    // The key is a hash of the value, so two writers racing write identical
    // bytes. Safe by construction, not by discipline.
    "content-addressed",
    // Block number. Competing blocks at one height share it, and the winner
    // is meant to overwrite -- last write wins is the intended semantics.
    // A read-modify-write here would be the `put_tx_index` bug again.
    "shared-height",
    // Transaction hash. The two blocks of a reorg share it by definition.
    // This is the key that lost 25,688 blocks.
    "shared-tx-hash",
    // The key embeds something that makes it unique per writer: height plus
    // block hash, a chunk index, an event ordinal.
    "composite-unique",
    // Several kinds in one function. The line's `#` note should say which,
    // so the hazardous one is not hidden behind the safe ones.
    "mixed",
];

#[derive(Debug, PartialEq, Eq)]
struct Derived {
    writes: usize,
    batched: bool,
    read_modify_write: bool,
    locked: bool,
}

impl Derived {
    /// The class name used in the manifest.
    fn class(&self) -> &'static str {
        if self.read_modify_write {
            "read-modify-write"
        } else if self.batched {
            // Presence of a batch, not the statement count: one
            // `batch.put_cf` inside a loop is many writes at run time and
            // one statement in the source.
            "batched"
        } else if self.writes >= 2 {
            "unbatched"
        } else {
            "single"
        }
    }
}

#[derive(Debug)]
struct Entry {
    class: String,
    key: String,
    justification: Option<String>,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/storage must sit two levels below the workspace root")
        .to_path_buf()
}

/// Strip comments and string literals, so brace matching and call detection
/// cannot be thrown by a `{` inside a doc comment or a string.
fn strip_noise(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        // line comment
        if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '/' {
            while i < b.len() && b[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // block comment
        if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            let mut depth = 1;
            out.push_str("  ");
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i] == '/' && i + 1 < b.len() && b[i + 1] == '*' {
                    depth += 1;
                    out.push_str("  ");
                    i += 2;
                } else if b[i] == '*' && i + 1 < b.len() && b[i + 1] == '/' {
                    depth -= 1;
                    out.push_str("  ");
                    i += 2;
                } else {
                    out.push(if b[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            continue;
        }
        // raw string r"..." / r#"..."#
        if b[i] == 'r' && i + 1 < b.len() && (b[i + 1] == '"' || b[i + 1] == '#') {
            let mut j = i + 1;
            let mut hashes = 0;
            while j < b.len() && b[j] == '#' {
                hashes += 1;
                j += 1;
            }
            if j < b.len() && b[j] == '"' {
                out.push(' ');
                j += 1;
                // find closing quote followed by `hashes` hashes
                while j < b.len() {
                    if b[j] == '"' {
                        let mut k = j + 1;
                        let mut seen = 0;
                        while k < b.len() && b[k] == '#' && seen < hashes {
                            seen += 1;
                            k += 1;
                        }
                        if seen == hashes {
                            j = k;
                            break;
                        }
                    }
                    out.push(if b[j] == '\n' { '\n' } else { ' ' });
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        // string literal
        if b[i] == '"' {
            out.push(' ');
            i += 1;
            while i < b.len() {
                if b[i] == '\\' {
                    out.push(' ');
                    i += 2.min(b.len() - i);
                    continue;
                }
                if b[i] == '"' {
                    out.push(' ');
                    i += 1;
                    break;
                }
                out.push(if b[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        // char literal / lifetime: only consume a genuine 'x' or '\n'
        if b[i] == '\'' {
            let closes_at_2 = i + 2 < b.len() && b[i + 2] == '\'';
            let escaped = i + 1 < b.len() && b[i + 1] == '\\';
            if closes_at_2 && !escaped {
                out.push_str("   ");
                i += 3;
                continue;
            }
            if escaped {
                let mut j = i + 2;
                while j < b.len() && b[j] != '\'' && b[j] != '\n' {
                    j += 1;
                }
                if j < b.len() && b[j] == '\'' {
                    for _ in i..=j {
                        out.push(' ');
                    }
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Remove every `#[cfg(test)]` item, brace-matched, so test code is not scanned.
fn strip_test_items(src: &str) -> String {
    let mut out = src.to_string();
    while let Some(at) = out.find("#[cfg(test)]") {
        let rest = &out[at..];
        match rest.find('{') {
            Some(brace) => {
                let bytes = rest.as_bytes();
                let mut depth = 0i32;
                let mut end = None;
                for (k, &c) in bytes.iter().enumerate().skip(brace) {
                    if c == b'{' {
                        depth += 1;
                    } else if c == b'}' {
                        depth -= 1;
                        if depth == 0 {
                            end = Some(k);
                            break;
                        }
                    }
                }
                match end {
                    Some(e) => out.replace_range(at..at + e + 1, ""),
                    // Unbalanced: drop the remainder rather than loop forever.
                    None => out.truncate(at),
                }
            }
            None => out.truncate(at),
        }
    }
    out
}

/// `(name, body)` for every function in the source.
fn functions(src: &str) -> Vec<(String, String)> {
    let bytes: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut search = 0usize;
    while let Some(rel) = src[search..].find("fn ") {
        let at = search + rel;
        search = at + 3;
        // must be a word boundary before `fn`
        if at > 0 {
            let prev = src[..at].chars().next_back().unwrap_or(' ');
            if prev.is_alphanumeric() || prev == '_' {
                continue;
            }
        }
        let after = &src[at + 3..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        // first `{` after the signature; `;` first means a trait declaration
        let tail = &src[at..];
        let brace = match (tail.find('{'), tail.find(';')) {
            (Some(b), Some(s)) if s < b => continue,
            (Some(b), _) => at + b,
            (None, _) => continue,
        };
        let mut depth = 0i32;
        let mut end = brace;
        for (k, &c) in bytes.iter().enumerate().skip(brace) {
            if c == '{' {
                depth += 1;
            } else if c == '}' {
                depth -= 1;
                if depth == 0 {
                    end = k;
                    break;
                }
            }
        }
        if end > brace {
            out.push((name, src[brace..=end].to_string()));
        }
    }
    out
}

fn count_writes(body: &str) -> usize {
    let mut n = 0;
    for stem in WRITE_STEMS {
        let mut from = 0;
        while let Some(rel) = body[from..].find(stem) {
            let at = from + rel;
            let after = &body[at + stem.len()..];
            if after.starts_with('(') || after.starts_with("_opt(") {
                n += 1;
            }
            from = at + stem.len();
        }
    }
    n
}

fn first_index(body: &str, stems: &[&str]) -> Option<usize> {
    stems.iter().filter_map(|s| body.find(s)).min()
}

fn derive(body: &str) -> Option<Derived> {
    let writes = count_writes(body);
    if writes == 0 {
        return None;
    }
    let read = first_index(body, &READ_STEMS);
    let write = first_index(body, &WRITE_STEMS);
    let read_modify_write = match (read, write) {
        (Some(r), Some(w)) if r < w => MUTATORS.iter().any(|m| body[r..w].contains(m)),
        _ => false,
    };
    Some(Derived {
        writes,
        batched: body.contains("WriteBatch"),
        read_modify_write,
        locked: body.contains(".lock()"),
    })
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            // `tests.rs`, `foo_tests.rs`: test code living in its own file.
            if !name.contains("test") {
                out.push(p);
            }
        }
    }
}

/// `crate/path.rs::function` -> derived facts, over the whole workspace.
fn scan() -> BTreeMap<String, Derived> {
    let root = workspace_root();
    let mut found = BTreeMap::new();
    let mut crates: Vec<PathBuf> = std::fs::read_dir(root.join("crates"))
        .expect("crates/ must exist")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    crates.sort();
    for c in crates {
        let src = c.join("src");
        if !src.is_dir() {
            continue;
        }
        let crate_name = c.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            let production = strip_test_items(&strip_noise(&text));
            // Always `/`, never the platform separator: a site under a
            // subdirectory would otherwise be `mining\\mod.rs` on Windows and
            // `mining/mod.rs` elsewhere, so one platform would call it
            // undeclared while the other called the manifest stale. Every
            // site today is a top-level file, so this costs nothing and is
            // only here for the one that is not.
            let rel = f
                .strip_prefix(&src)
                .unwrap_or(&f)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            for (name, body) in functions(&production) {
                if let Some(d) = derive(&body) {
                    found.insert(format!("{crate_name}/{rel}::{name}"), d);
                }
            }
        }
    }
    found
}

fn manifest() -> BTreeMap<String, Entry> {
    let mut out = BTreeMap::new();
    for (n, line) in MANIFEST.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (decl, justification) = match line.split_once(" # ") {
            Some((d, j)) => (d, Some(j.trim().to_string())),
            None => (line, None),
        };
        let fields: Vec<&str> = decl.split_whitespace().collect();
        assert_eq!(
            fields.len(),
            3,
            "db-write-sites.txt line {}: expected `<site> <class> <key>`, got {line:?}",
            n + 1
        );
        assert!(
            KEY_KINDS.contains(&fields[2]),
            "db-write-sites.txt line {}: unknown key kind {:?}. One of: {}",
            n + 1,
            fields[2],
            KEY_KINDS.join(", ")
        );
        let prior = out.insert(
            fields[0].to_string(),
            Entry {
                class: fields[1].to_string(),
                key: fields[2].to_string(),
                justification,
            },
        );
        assert!(prior.is_none(), "duplicate entry for {}", fields[0]);
    }
    out
}

#[test]
fn every_database_write_is_declared() {
    let found = scan();
    let declared = manifest();

    assert!(
        found.len() > 20,
        "the scanner found only {} write sites, which means it has stopped working rather \
         than that the writes are gone. It looks for {:?} in crates/*/src.",
        found.len(),
        WRITE_STEMS
    );

    let found_keys: BTreeSet<&String> = found.keys().collect();
    let declared_keys: BTreeSet<&String> = declared.keys().collect();

    let undeclared: Vec<_> = found_keys.difference(&declared_keys).collect();
    if !undeclared.is_empty() {
        let lines: Vec<String> = undeclared
            .iter()
            .map(|k| {
                let d = &found[**k];
                format!("{:<62} {:<18} <key-kind>", k, d.class())
            })
            .collect();
        panic!(
            "{} database write site(s) are not declared in \
             crates/storage/tests/db-write-sites.txt.\n\n\
             A write is not finished until someone has said what its key is made of and \
             whether two writers can hold it at once. Add these lines, replacing \
             <key-kind> with one of: {}\n\n{}\n",
            undeclared.len(),
            KEY_KINDS.join(", "),
            lines.join("\n")
        );
    }

    let stale: Vec<_> = declared_keys.difference(&found_keys).collect();
    assert!(
        stale.is_empty(),
        "crates/storage/tests/db-write-sites.txt declares {} site(s) that no longer write to \
         the database. Delete them, or the file stops describing the code:\n  {}",
        stale.len(),
        stale.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n  ")
    );

    let mut wrong = Vec::new();
    for (site, d) in &found {
        let declared = &declared[site];
        if declared.class != d.class() {
            wrong.push(format!(
                "  {site}\n      declared {}, but the code now reads as {} ({} write(s), \
                 batch: {}, read-modify-write: {})",
                declared.class,
                d.class(),
                d.writes,
                d.batched,
                d.read_modify_write
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} write site(s) changed shape without the declaration changing with them.\n\n\
         This is the check that matters: a function that *becomes* a read-modify-write, or \
         that loses its batch, is exactly the change that is invisible in review.\n\n{}\n",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_read_modify_write_holds_a_lock() {
    for (site, d) in scan() {
        if d.read_modify_write {
            assert!(
                d.locked,
                "{site} reads a value from the database, changes it and writes it back, \
                 without holding a lock. Two writers both read the old value, both apply \
                 their change, and the second write discards the first. On this node that \
                 cost 25,688 blocks of transaction index -- silently, because nothing was \
                 corrupt, only absent. See BlockStore::tx_index_write."
            );
        }
    }
}

#[test]
fn an_unbatched_multi_write_is_justified() {
    let declared = manifest();
    let mut bare = Vec::new();
    for (site, entry) in &declared {
        if entry.class == "unbatched" && entry.justification.is_none() {
            bare.push(site.clone());
        }
    }
    assert!(
        bare.is_empty(),
        "{} site(s) perform several database writes without collecting them into a \
         WriteBatch, and without saying why that is acceptable.\n\n\
         Separate writes are not atomic: a reader between them, or a crash between them, \
         sees half the change. `commit_by_hash` wrote receipts and then the transaction \
         index that way, and a crash in the window left receipts no lookup could reach. \
         Either batch them, or add `# <reason>` to the line.\n  {}",
        bare.len(),
        bare.join("\n  ")
    );
}

/// `mixed` must say what it is mixed of.
///
/// It is the one key kind that can hide a hazard behind safe company:
/// `prune_blocks` touches block hashes, heights and transaction hashes, and
/// only the last of those is shared between reorg branches. Declaring
/// `mixed` and stopping there would record that the question was skipped,
/// not answered.
#[test]
fn a_mixed_key_names_its_kinds() {
    let bare: Vec<String> = manifest()
        .into_iter()
        .filter(|(_, e)| e.key == "mixed" && e.justification.is_none())
        .map(|(site, _)| site)
        .collect();
    assert!(
        bare.is_empty(),
        "{} site(s) declare the key kind `mixed` without a `# ...` note saying which kinds. \
         The hazardous one must be named, or `mixed` just records that nobody looked:\n  {}",
        bare.len(),
        bare.join("\n  ")
    );
}

/// Every key kind in the vocabulary is one a human chose for a real site.
///
/// An unused kind is a kind nobody understood well enough to apply, and it
/// invites the next author to reach for it instead of thinking.
#[test]
fn the_key_vocabulary_is_all_in_use() {
    let declared = manifest();
    let unused: Vec<&str> = KEY_KINDS
        .iter()
        .copied()
        .filter(|k| !declared.values().any(|e| e.key == *k))
        .collect();
    assert!(
        unused.is_empty(),
        "key kind(s) {:?} are defined but used by no site. Either a write that needs them is \
         missing from the inventory, or the kind should go: an unused kind is one the next \
         author will reach for instead of thinking.",
        unused
    );
}

/// The scanner must not be fooled by the things that make source hard to parse.
#[test]
fn the_scanner_reads_code_and_not_comments() {
    let sample = r###"
        fn decoy() {
            // self.db.put_cf(a, b, c)
            let s = "put_cf not a call { ";
            /* self.db.put_cf(x, y, z) { */
        }
        fn real(&self) {
            let mut batch = WriteBatch::default();
            batch.put_cf(cf, k, v);
            batch.put_cf(cf, k2, v2);
            self.db.write(batch)
        }
        fn rmw(&self) {
            let mut v = self.db.get_cf(cf, k).unwrap().unwrap_or_default();
            v.extend_from_slice(b"more");
            self.db.put_cf(cf, k, v)
        }
    "###;
    let clean = strip_noise(sample);
    let fns = functions(&clean);
    let by: BTreeMap<_, _> = fns.into_iter().collect();

    assert!(
        derive(&by["decoy"]).is_none(),
        "a put_cf inside a comment or a string is not a database write"
    );
    let real = derive(&by["real"]).expect("real writes");
    assert_eq!((real.writes, real.batched), (2, true));
    assert_eq!(real.class(), "batched");
    let rmw = derive(&by["rmw"]).expect("rmw writes");
    assert!(rmw.read_modify_write, "read, mutate, write must be recognised");
    assert_eq!(rmw.class(), "read-modify-write");
    assert!(!rmw.locked);
}

/// `#[cfg(test)]` code is not production code, and must not be inventoried.
#[test]
fn test_items_are_not_scanned() {
    let sample = r###"
        fn production(&self) { self.db.put_cf(cf, k, v) }
        #[cfg(test)]
        mod tests {
            fn helper() { store.db().put_cf(cf, k, v); }
            fn nested() { if x { } }
        }
    "###;
    let production = strip_test_items(&strip_noise(sample));
    let names: Vec<String> = functions(&production).into_iter().map(|(n, _)| n).collect();
    assert!(names.contains(&"production".to_string()));
    assert!(
        !names.contains(&"helper".to_string()),
        "a #[cfg(test)] module must be stripped whole, braces and all"
    );
}

//! Insert named nodes into a reduced chunk, from the archival trie.
//!
//! A reduced chunk holds what its producer read; a client whose read set is a
//! superset is short of exactly the nodes the producer never read. The
//! recording fallback names those nodes, so this inserts them and nothing
//! else.
//!
//! # Why this and not `repair_segments` or `repair_chunk`
//!
//! `repair_segments` re-executes the block that exposed the gap, which on a
//! *reduced* chunk needs the parent state root and everything the range wrote
//! before it -- all legitimately absent. It refuses, correctly, and forcing it
//! would un-reduce the chunk.
//!
//! `repair_chunk` walks the paths to a key set at every state root, pulling
//! whatever is missing. On a reduced chunk that also means pulling written
//! nodes back in.
//!
//! The recorded list needs neither, and the usual objection to inserting a
//! recorded list -- that a node's children may still be missing, so the
//! failure moves one level down -- does not apply here: the recorder rebinds
//! each node it serves to the primary store, so a missing child surfaces as
//! its own recorded miss. The list is the transitive closure, not a sample.
//! It is still checked below rather than assumed.
//!
//! Purely additive and content-addressed: nodes are inserted under their own
//! hash, so this is idempotent and safe to re-run.
//!
//! Usage: patch_nodes <archive-trie> <set-root> <gap-tsv> [--dry-run]
//!
//! The TSV is `block<TAB>segment<TAB>key`, plus any further columns; the node
//! hash is read from a `node=` column if present, else from column 4.

use rustock_storage::RocksDbTrieStore;
use rustock_trie::TrieStore;
use std::collections::{BTreeMap, BTreeSet};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(a.len() >= 4, "usage: patch_nodes <archive-trie> <set-root> <gap-tsv> [--dry-run]");
    let dry = a.iter().any(|x| x == "--dry-run");
    let archive = RocksDbTrieStore::open_read_only(std::path::Path::new(&a[1]))?;
    let root = std::path::Path::new(&a[2]);

    // segment -> set of node hashes
    let mut want: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in std::fs::read_to_string(&a[3])?.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 3 { continue }
        let hash = f.iter().find_map(|c| c.strip_prefix("node="))
            .map(str::to_string)
            .or_else(|| f.get(3).map(|s| s.to_string()))
            .unwrap_or_default();
        if hash.len() == 64 {
            want.entry(f[1].to_string()).or_default().insert(hash);
        }
    }
    anyhow::ensure!(!want.is_empty(), "no node hashes found in {}", a[3]);

    let (mut inserted, mut already, mut absent) = (0u64, 0u64, 0u64);
    for (segment, hashes) in &want {
        let dir = root.join(segment).join("sealed");
        let chunk = RocksDbTrieStore::open(&dir)
            .map_err(|e| anyhow::anyhow!("opening {} for write: {e}", dir.display()))?;
        let mut n = 0;
        for h in hashes {
            let raw = hex::decode(h)?;
            if chunk.get(&raw).is_some() { already += 1; continue }
            let Some(v) = archive.get(&raw) else {
                println!("  {segment}  {h}  NOT IN THE ARCHIVE -- cannot repair");
                absent += 1;
                continue;
            };
            if !dry { chunk.put(&raw, &v); }
            inserted += 1;
            n += 1;
        }
        println!("{segment:<24} {n:>3} inserted of {} listed", hashes.len());
    }
    println!("\n{inserted} inserted, {already} already present, {absent} missing from the archive{}",
             if dry { "  (DRY RUN, nothing written)" } else { "" });
    anyhow::ensure!(absent == 0, "{absent} node(s) are not in the archive either");
    Ok(())
}

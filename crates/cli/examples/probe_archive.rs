//! Which block heights a trie store can still serve the state root of.
//!
//! A store addressed by node hash cannot be asked "what do you cover". It can
//! be asked whether it holds one specific node, so this asks it for the state
//! root of a block, which is the node every read at that height starts from.
//! Absent means nothing at that height can be read, whatever else the store
//! holds.
//!
//! Usage: probe_archive <block-dir> <trie-dir> [height ...]
//! With no heights, binary-searches for the lowest height it can serve.

use rustock_storage::{BlockStore, RocksDbTrieStore, RskjTrieStore};
use rustock_trie::TrieStore;
use std::sync::Arc;

fn has_root(blocks: &BlockStore, trie: &Arc<dyn TrieStore>, n: u64) -> anyhow::Result<bool> {
    let Some(hash) = blocks.canonical_hash(n)? else {
        anyhow::bail!("no canonical hash for #{n}");
    };
    let Some(header) = blocks.header(hash)? else {
        anyhow::bail!("no header for #{n}");
    };
    Ok(trie.get(header.state_root.as_slice()).is_some())
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (block_dir, trie_dir) = (a[1].clone(), a[2].clone());
    let blocks = BlockStore::open_read_only(&block_dir)?;
    // An rskj `unitrie` keeps its nodes in the default column family; this
    // project's own stores use a named one, so which reader applies is a
    // property of the database, not of the question being asked.
    let rskj = a.iter().any(|x| x == "--rskj");
    let trie: Arc<dyn TrieStore> = if rskj {
        Arc::new(RskjTrieStore::open_read_only(&trie_dir)?)
    } else {
        Arc::new(RocksDbTrieStore::open_read_only(&trie_dir)?)
    };

    // rskj carries two hashes for the same state below RSKIP126: the header
    // holds the Orchid one, the trie store is keyed by the unitrie one, and
    // `stateRoots` maps between them (`StateRootHandler.translate`). Asking
    // the store for a header's root therefore misses everything below the
    // activation unless the mapping is applied first.
    if let Some(i) = a.iter().position(|x| x == "--translate") {
        let roots = RskjTrieStore::open_read_only(a[i + 1].clone())?;
        let store = RskjTrieStore::open_read_only(&trie_dir)?;
        for n in a[3..].iter().filter_map(|s| s.parse::<u64>().ok()) {
            let hash = blocks.canonical_hash(n)?.expect("canonical hash");
            let header = blocks.header(hash)?.expect("header");
            let header_root = header.state_root;
            let direct = store.get(header_root.as_slice()).is_some();
            match roots.get(header_root.as_slice()) {
                Some(translated) => {
                    let present = store.get(&translated).is_some();
                    println!(
                        "#{n}: header root {} -> unitrie root {} : {}{}",
                        alloy_primitives::hex::encode(&header_root.as_slice()[..6]),
                        alloy_primitives::hex::encode(&translated[..6.min(translated.len())]),
                        if present { "PRESENT" } else { "absent" },
                        if direct { "  (also present directly)" } else { "" }
                    );
                }
                None => println!(
                    "#{n}: header root {} has no translation{}",
                    alloy_primitives::hex::encode(&header_root.as_slice()[..6]),
                    if direct { "  (but present directly)" } else { "" }
                ),
            }
        }
        return Ok(());
    }

    if a.iter().any(|x| x == "--sample") {
        let store = RskjTrieStore::open_read_only(&trie_dir)?;
        println!("entries (capped at 1e6): {}", store.count(1_000_000));
        for (k, vlen) in store.sample(8) {
            println!("  key {} bytes: {}  -> value {vlen} bytes",
                     k.len(), alloy_primitives::hex::encode(&k));
        }
        return Ok(());
    }

    let explicit: Vec<u64> = a[3..].iter().filter_map(|s| s.parse().ok()).collect();
    if !explicit.is_empty() {
        for n in explicit {
            match has_root(&blocks, &trie, n) {
                Ok(present) => println!("#{n}: {}", if present { "PRESENT" } else { "absent" }),
                Err(e) => println!("#{n}: {e}"),
            }
        }
        return Ok(());
    }

    // Lowest height the store can serve, by bisection. Assumes coverage is a
    // suffix -- true of a store that has been collected from the bottom, which
    // is the shape worth measuring.
    let mut high = 9_420_000u64;
    while !has_root(&blocks, &trie, high)? {
        high -= 100_000;
        if high == 0 {
            println!("serves nothing, even at the top");
            return Ok(());
        }
    }
    let mut low = 1u64;
    while low < high {
        let mid = low + (high - low) / 2;
        match has_root(&blocks, &trie, mid) {
            Ok(true) => high = mid,
            Ok(false) | Err(_) => low = mid + 1,
        }
    }
    println!("lowest height whose state root this store holds: #{low}");
    Ok(())
}

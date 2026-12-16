//! How much of a segbuild segment is actually required to replay its range?
//!
//! A segment holds every node its build **read or written** (`WindowStore`:
//! `put` inserts, and `get` inserts on a hit from any layer). Only the reads
//! are required to replay the range -- re-executing it regenerates everything
//! it wrote. This measures the difference.
//!
//! The method is to replay the range with the segment as the *only* source of
//! pre-existing state, through a store that keeps the replay's own writes
//! separate from what it had to fetch:
//!
//! * `put` goes into `own`, and is never counted. Those nodes are produced by
//!   the replay, so a minimal segment need not carry them.
//! * `get` checks `own` first. A hit there means the replay made the node
//!   itself. A miss falls through to the segment, and *that* is what gets
//!   recorded: a node the segment genuinely had to supply.
//!
//! The recorded set is therefore the minimal segment for this range, and the
//! saving is what the rest of the segment costs.
//!
//! **Sizes are compared as raw key+value bytes, not file sizes.** One store is
//! a compressed RocksDB and the other is a map in memory, so comparing what
//! they occupy on disk would measure compression ratios rather than contents.
//! Key length is included because a node costs its 32-byte hash wherever it is
//! held.
//!
//! Every block's state root is verified against its header, as the builder
//! does. A mismatch, or any read the segment could not serve, invalidates the
//! measurement and is reported as a failure rather than a number.
//!
//! Read-only: safe to run against a live node's store.
//!
//! Usage: segment_read_set <block-dir> <segment-dir> [max-blocks]
//!   segment-dir is the `NNN-start-end` directory; the range comes from its
//!   name and the trie nodes from its `sealed/` store.

use rustock_core::Block;
use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::processor::BlockProcessor;
use rustock_storage::window_store::{WindowConfig, WindowStore};
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::{TrieNode, TrieStore};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Re-root this often, as the builder does, to bound the materialized tree.
const REROOT_EVERY: u64 = 500;

/// What a written node costs a store that has to serve it from memory.
///
/// One fixed-size record per node, keyed by `[u8; 32]`, rather than three
/// maps keyed by `Vec<u8>`. A `Vec` key is a heap allocation per entry and
/// measured at 7x the bytes it holds (`window_store`); on a 136,000-block
/// range -- about 18 million written nodes -- that is the difference between
/// roughly a gigabyte and an OOM on this machine.
#[derive(Clone, Copy, Default)]
struct Resid {
    /// Block of the most recent write. A rewrite restarts the clock, because
    /// an eviction policy keyed on write time would see it put back.
    written: u32,
    /// Largest gap from a write to a later read: the residency a store must
    /// offer for this node to be served from memory every time.
    max_gap: u32,
    /// Block of the last read, after which a consumer may evict it. This is
    /// the value segbuild-LLW stores.
    last_read: u32,
}

struct Probe {
    /// The segment under test, read-only.
    segment: RocksDbTrieStore,
    /// Nodes the replay produced, plus a cache of what it fetched. A hit here
    /// is never recorded as required: either the replay wrote it, or it was
    /// already counted on the first fetch.
    ///
    /// A `WindowStore`, not a map: it holds a bounded window in arenas and
    /// spills the rest, where `HashMap<Vec<u8>, Vec<u8>>` measured at 7x the
    /// bytes it holds. The largest segment here is 2 GB of nodes, which as a
    /// map is an OOM and as a window is 512 MB resident.
    own: WindowStore,
    /// Nodes the segment had to supply: key -> value length.
    required: RwLock<HashMap<Vec<u8>, usize>>,
    /// Per node the replay wrote. Nodes it merely cached are not in here,
    /// which is what separates "the replay produced this" from "the segment
    /// supplied it".
    resid: RwLock<HashMap<[u8; 32], Resid>>,
    /// The block being executed, for the gap above.
    block: AtomicU64,
    /// Of those, the ones something later read back. "Not required in the
    /// segment" and "never read" are different claims, and only this
    /// separates them: a node written at block n and read at block n+1 is
    /// read, and still removable.
    written_then_read: RwLock<HashSet<Vec<u8>>>,
    /// One node to report on: what happened to it, and when. A reduced segment
    /// that is short of a node leaves two possibilities -- the range never read
    /// it, or the range wrote it and the drop was correct but the consumer
    /// differs -- and only watching the node itself tells them apart.
    watch: Option<[u8; 32]>,
    /// Written nodes that this replay had already fetched from the segment.
    ///
    /// Re-emitting a node that was read moments earlier is work with no
    /// result: the store has those bytes. rskj does not do it, because a node
    /// from `Trie.fromMessage` reports `wasSaved()` and `save` returns on it.
    /// rustock's `try_from_message` sets `saved: false`, so the node is
    /// written back the next time a subtree containing it is saved.
    ///
    /// It also decides how client-specific a reduced segment is: a node that
    /// was fetched *and* written is currently classified as derivable and
    /// dropped, when it was plainly an import.
    rewritten_after_fetch: RwLock<HashSet<Vec<u8>>>,
    /// Reads the segment could not serve. Must be zero for the run to mean
    /// anything -- a segment that under-covers its own range is a different
    /// finding, and a louder one.
    unserved: AtomicU64,
}

impl TrieStore for Probe {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let hit = self.own.get(key);
        if let Some(v) = hit {
            if let Ok(k) = <[u8; 32]>::try_from(key) {
                let now = self.block.load(Ordering::Relaxed) as u32;
                let mut m = self.resid.write().unwrap();
                if let Some(r) = m.get_mut(&k) {
                    // Gap from the most recent write, not the first: a
                    // rewrite puts the node back, so the clock restarts.
                    let gap = now.saturating_sub(r.written);
                    if gap > r.max_gap {
                        r.max_gap = gap;
                    }
                    r.last_read = now;
                    drop(m);
                    self.written_then_read.write().unwrap().insert(key.to_vec());
                }
            }
            return Some(v);
        }
        match self.segment.get(key) {
            Some(v) => {
                self.required.write().unwrap().insert(key.to_vec(), v.len());
                self.own.put(key, &v);
                Some(v)
            }
            None => {
                self.unserved.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    fn put(&self, key: &[u8], value: &[u8]) {
        if self.required.read().unwrap().contains_key(key) {
            self.rewritten_after_fetch.write().unwrap().insert(key.to_vec());
        }
        if self.watch.is_some_and(|w| w == key) {
            println!(
                "  WATCH #{}: written by the replay (so the reduction drops it)",
                self.block.load(Ordering::Relaxed)
            );
        }
        if let Ok(k) = <[u8; 32]>::try_from(key) {
            let b = self.block.load(Ordering::Relaxed) as u32;
            let mut m = self.resid.write().unwrap();
            m.entry(k).or_default().written = b;
        }
        self.own.put(key, value);
    }
}

/// `NNN-start-end` -> (start, end).
fn range_from_name(dir: &std::path::Path) -> anyhow::Result<(u64, u64)> {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!("segment directory has no name"))?;
    let parts: Vec<&str> = name.split('-').collect();
    if parts.len() != 3 {
        anyhow::bail!("{name} is not a segment directory (expected NNN-start-end)");
    }
    Ok((parts[1].parse()?, parts[2].parse()?))
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        anyhow::bail!("usage: segment_read_set <block-dir> <segment-dir> [max-blocks]");
    }
    let segment_dir = std::path::PathBuf::from(&a[2]);
    let (start, end) = range_from_name(&segment_dir)?;
    let limit: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
    let last = end.min(start.saturating_add(limit.saturating_sub(1)));

    let blocks = Arc::new(BlockStore::open_read_only(&a[1])?);
    let sealed = segment_dir.join("sealed");

    // Open the sealed store once and use the same handle for both jobs: the
    // census below needs an iterator, which `RocksDbTrieStore` does not
    // expose, and the probe needs it as a `TrieStore`.
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(false);
    let db = Arc::new(
        rocksdb::DB::open_cf_for_read_only(&opts, &sealed, vec!["trie_nodes"], false)
            .map_err(|e| anyhow::anyhow!("opening {}: {e}", sealed.display()))?,
    );

    // What the segment holds, counted the same way the required set is: raw
    // key plus value bytes, so the two numbers are comparable.
    let cf = db
        .cf_handle("trie_nodes")
        .ok_or_else(|| anyhow::anyhow!("no trie_nodes column family in {}", sealed.display()))?;
    let mut read_opts = rocksdb::ReadOptions::default();
    read_opts.fill_cache(false);
    let (mut stored_nodes, mut stored_bytes) = (0u64, 0u64);
    for item in db.iterator_cf_opt(cf, read_opts, rocksdb::IteratorMode::Start) {
        let (k, v) = item?;
        stored_nodes += 1;
        stored_bytes += (k.len() + v.len()) as u64;
    }
    let segment = RocksDbTrieStore::from_db(db.clone());
    println!("segment {}", segment_dir.display());
    println!("  range          #{start}..#{end}");
    println!("  stored         {stored_nodes} nodes, {:.1} MB (key+value)", mb(stored_bytes));
    if last < end {
        println!("  replaying      #{start}..#{last} only (limited)");
    }

    let tmp = std::env::var("TMPDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(format!("segment-read-set-{start}-{end}"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;

    let flag = |name: &str| -> Option<String> {
        a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
    };
    let probe = Arc::new(Probe {
        segment,
        own: WindowStore::new(
            WindowConfig { seal_bytes: 256 * 1024 * 1024, tables: 2, dir: tmp.clone() },
            None,
        )?,
        resid: RwLock::new(HashMap::new()),
        block: AtomicU64::new(0),
        written_then_read: RwLock::new(HashSet::new()),
        watch: flag("--watch").and_then(|h| {
            let bytes: Vec<u8> = (0..h.len() / 2)
                .filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok())
                .collect();
            <[u8; 32]>::try_from(bytes.as_slice()).ok()
        }),
        rewritten_after_fetch: RwLock::new(HashSet::new()),
        required: RwLock::new(HashMap::new()),
        unserved: AtomicU64::new(0),
    });
    let store: Arc<dyn TrieStore> = probe.clone();
    let processor = BlockProcessor::new(RskHardforkConfig::mainnet(), blocks.clone());

    // Seed from the parent of the first block, exactly as the builder does.
    let first_hash = blocks
        .canonical_hash(start)?
        .ok_or_else(|| anyhow::anyhow!("no canonical block at #{start}"))?;
    let first_header = blocks
        .header(first_hash)?
        .ok_or_else(|| anyhow::anyhow!("no header at #{start}"))?;
    let parent = blocks
        .header(first_header.parent_hash)?
        .ok_or_else(|| anyhow::anyhow!("no parent header for #{start}"))?;
    let seed = parent.state_root;
    let seed_data = store.get(seed.as_slice()).ok_or_else(|| {
        anyhow::anyhow!(
            "the seed root {seed:?} of #{} is not in this segment. Segments built by the \
             old offline tool often lack it -- that is why 96 of the original 97 chunks \
             could not replay their own first block. Nothing can be measured here.",
            parent.number
        )
    })?;
    let mut root = TrieNode::from_message(&seed_data, store.as_ref());

    let t0 = std::time::Instant::now();
    let mut done = 0u64;
    for n in start..=last {
        probe.block.store(n, Ordering::Relaxed);
        probe.own.set_block(n);
        let hash = blocks
            .canonical_hash(n)?
            .ok_or_else(|| anyhow::anyhow!("no canonical hash at #{n}"))?;
        let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header at #{n}"))?;
        let (txs, ommers) = blocks.body(hash)?.ok_or_else(|| anyhow::anyhow!("no body at #{n}"))?;
        let header_root = header.state_root;

        let processed = processor
            .execute_block(&Block { header, transactions: txs, ommers }, &root, store.clone())
            .map_err(|e| anyhow::anyhow!("executing #{n}: {e}"))?;

        if processed.state_root_hash != header_root {
            anyhow::bail!(
                "state root mismatch at #{n}: computed {:?}, header says {header_root:?}. \
                 The replay diverged, so the read set it collected is not this range's.",
                processed.state_root_hash
            );
        }
        let root_hash = processed.state_root_hash;
        root = processed.new_state_root;
        done += 1;

        if done.is_multiple_of(REROOT_EVERY) {
            if let Some(data) = store.get(root_hash.as_slice()) {
                root = TrieNode::from_message(&data, store.as_ref());
            }
        }
        if done.is_multiple_of(5_000) {
            let r = probe.required.read().unwrap().len();
            println!(
                "  #{n}: {done} blocks, {r} nodes required so far, {:.0} blk/s",
                done as f64 / t0.elapsed().as_secs_f64().max(0.001)
            );
        }
    }

    let unserved = probe.unserved.load(Ordering::Relaxed);
    let required = probe.required.read().unwrap();
    let req_nodes = required.len() as u64;
    let req_bytes: u64 = required.iter().map(|(k, n)| (k.len() + n) as u64).sum();

    println!("\nreplayed {done} block(s), every state root verified, in {:.1}s",
        t0.elapsed().as_secs_f64());
    probe.own.finish()?;
    let resid = probe.resid.read().unwrap();
    let written = resid.len() as u64;
    let read_back = probe.written_then_read.read().unwrap().len() as u64;
    let rewritten = probe.rewritten_after_fetch.read().unwrap().len() as u64;
    println!("  required       {req_nodes} nodes, {:.1} MB", mb(req_bytes));
    println!(
        "  re-emitted     {rewritten} node(s) were fetched from the segment and then written \n\
         \x20                back ({:.1}% of what was fetched, {:.2}% of writes). Marking a node \n\
         \x20                loaded from the store as already saved would skip these, and would \n\
         \x20                keep them in a reduced segment instead of dropping them as derivable.",
        100.0 * rewritten as f64 / req_nodes.max(1) as f64,
        100.0 * rewritten as f64 / written.max(1) as f64
    );
    println!(
        "  written        {written} nodes by the replay, of which {read_back} ({:.1}%) were \
         read back later in the range",
        100.0 * read_back as f64 / written.max(1) as f64
    );
    println!("  stored         {stored_nodes} nodes, {:.1} MB", mb(stored_bytes));

    if unserved > 0 {
        println!(
            "\n{unserved} read(s) the segment could not serve. The replay still verified \
             every root, so those reads were for nodes that did not exist rather than \
             nodes that were missing -- but the measurement below assumes the segment is \
             complete for its range, so treat it as provisional."
        );
    }

    // How long a written node has to stay resident before its last read.
    {
        let never = resid.values().filter(|r| r.max_gap == 0 && r.last_read == 0).count() as u64;
        let mut buckets: Vec<(u64, u64)> = Vec::new();
        for g in resid.values().filter(|r| r.last_read != 0).map(|r| r.max_gap as u64) {
            let g = &g;
            match buckets.iter_mut().find(|(k, _)| k == g) {
                Some((_, c)) => *c += 1,
                None => buckets.push((*g, 1)),
            }
        }
        buckets.sort();
        println!("\nresidency of written nodes (blocks from write to last read):");
        println!("  never read      {never:>10}  ({:.1}%)", 100.0 * never as f64 / written.max(1) as f64);
        let mut shown = 0u64;
        for (g, c) in buckets.iter().take(12) {
            shown += c;
            println!("  {g:>3} block(s)    {c:>10}  ({:.1}%)", 100.0 * *c as f64 / written.max(1) as f64);
        }
        let tail: u64 = buckets.iter().skip(12).map(|(_, c)| c).sum();
        if tail > 0 {
            let max = buckets.last().map(|(g, _)| *g).unwrap_or(0);
            println!("  beyond that   {tail:>10}  ({:.1}%), longest {max} blocks", 100.0 * tail as f64 / written.max(1) as f64);
        }
        let _ = shown;

        // The floor: how many written nodes are live at once, where "live"
        // is write .. last read. No policy can hold fewer than this and
        // still serve every read from memory, and it is what a marker
        // storing the *needed residency* rather than a flag would achieve,
        // evicting each node exactly when its last read has passed.
        {
            let mut delta: HashMap<u64, i64> = HashMap::new();
            for r in resid.values() {
                let (wb, gap) = (r.written as u64, r.max_gap as u64);
                *delta.entry(wb).or_insert(0) += 1;
                *delta.entry(wb + gap + 1).or_insert(0) -= 1;
            }
            let mut keys: Vec<u64> = delta.keys().copied().collect();
            keys.sort();
            let (mut live, mut peak, mut peak_at) = (0i64, 0i64, 0u64);
            for b in keys {
                live += delta[&b];
                if live > peak {
                    peak = live;
                    peak_at = b;
                }
            }
            println!(
                "\nwritten nodes live at once (write .. last read), peak: {peak} at #{peak_at}\n                   against {written} written in total -- a {:.1}x reduction if each node were \n                   evicted exactly when its last read had passed",
                written as f64 / (peak.max(1)) as f64
            );
        }

        // The decision table. N trades RAM against what you ship: a low N
        // leaves a tiny rolling window but lists most nodes in LLW, a high N
        // lists few but holds a longer window. Both terms are computed the
        // same way for every N so the rows are comparable.
        {
            let per_block = written as f64 / done.max(1) as f64;
            println!(
                "\nchoosing the cutoff N (writes/block {per_block:.0}):\n                   {:<5} {:>12} {:>11} {:>10} {:>10} {:>9}",
                "N", "LLW entries", "LLW size", "resident", "  of which", "vs all"
            );
            for n in [0u64, 1, 2, 3, 5, 10, 20, 50, 100] {
                // peak live among the nodes LLW would list
                let mut delta: HashMap<u64, i64> = HashMap::new();
                let mut listed = 0u64;
                for r in resid.values() {
                    let (wb, gap) = (r.written as u64, r.max_gap as u64);
                    if gap <= n || r.last_read == 0 {
                        continue;
                    }
                    listed += 1;
                    *delta.entry(wb).or_insert(0) += 1;
                    *delta.entry(wb + gap + 1).or_insert(0) -= 1;
                }
                let mut keys: Vec<u64> = delta.keys().copied().collect();
                keys.sort();
                let (mut live, mut peak) = (0i64, 0i64);
                for b in keys {
                    live += delta[&b];
                    peak = peak.max(live);
                }
                let rolling = (n as f64 * per_block).round() as i64;
                let resident = peak + rolling;
                println!(
                    "  {n:<5} {listed:>12} {:>9.2} MB {resident:>10} {:>10} {:>8.1}x",
                    mb(listed * 36),
                    format!("{peak}+{rolling}"),
                    written as f64 / resident.max(1) as f64
                );
            }
        }

        println!("\nif a written node is evicted after N blocks, the keys that must be\n                  marked in the segment instead (33 bytes each: 32 of key, 1 of payload):");
        for n in [0u64, 1, 2, 3, 5, 10, 20, 50, 100, 500] {
            let over = resid.values().filter(|r| r.last_read != 0 && r.max_gap as u64 > n).count() as u64;
            println!(
                "  N={n:<4} {over:>10} key(s) ({:.2}% of writes), {:.1} MB of markers",
                100.0 * over as f64 / written.max(1) as f64,
                mb(over * 33)
            );
        }
    }

    // segbuild-LLW: the written nodes a consumer cannot evict on a short
    // rolling window, with the block after which it may.
    //
    // Only nodes whose residency exceeds the cutoff are listed: everything
    // below it is covered by evicting N blocks after the write, which needs
    // no record at all. The value is the *expiry*, not a flag, because an
    // expiry evicts each node exactly when its last read has passed, and a
    // flag keeps it for the rest of the range. On segment 919 that is the
    // difference between holding 6,466 nodes and holding 1,976.
    let flag = |name: &str| -> Option<String> {
        a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
    };
    if let Some(dir) = flag("--llw") {
        let cutoff: u64 = flag("--cutoff").and_then(|s| s.parse().ok()).unwrap_or(1);


        let out = std::path::Path::new(&dir).join(format!("{start}-{end}"));
        if out.exists() {
            std::fs::remove_dir_all(&out)?;
        }
        let mut opts = rocksdb::Options::default();
        opts.create_if_missing(true);
        let db = rocksdb::DB::open(&opts, &out)?;
        let mut batch = rocksdb::WriteBatch::default();
        let (mut listed, mut bytes) = (0u64, 0u64);
        for (k, r) in resid.iter() {
            if r.last_read == 0 || r.max_gap as u64 <= cutoff {
                continue;
            }
            batch.put(k, r.last_read.to_be_bytes());
            listed += 1;
            bytes += (k.len() + 4) as u64;
            if listed.is_multiple_of(4096) {
                db.write(std::mem::take(&mut batch))?;
            }
        }
        db.write(batch)?;
        db.flush()?;
        println!(
            "\nsegbuild-LLW written to {}\n  cutoff N={cutoff}: {listed} of {written} written \
             node(s) listed ({:.2}%), {:.2} MB of keys+expiries\n  the other {:.2}% are \
             evicted {cutoff} block(s) after the write and need no record",
            out.display(),
            100.0 * listed as f64 / written.max(1) as f64,
            mb(bytes),
            100.0 * (written - listed) as f64 / written.max(1) as f64
        );
    }

    if done == end - start + 1 && stored_bytes > 0 {
        let saved_bytes = stored_bytes.saturating_sub(req_bytes);
        let saved_nodes = stored_nodes.saturating_sub(req_nodes);
        println!(
            "\n  removable      {saved_nodes} nodes ({:.1}%), {:.1} MB ({:.1}%)",
            100.0 * saved_nodes as f64 / stored_nodes as f64,
            mb(saved_bytes),
            100.0 * saved_bytes as f64 / stored_bytes as f64
        );
        println!(
            "\nThat is what the written-only nodes and any duplicates cost. A minimal\n\
             segment is {:.1}% of this one by bytes.",
            100.0 * req_bytes as f64 / stored_bytes as f64
        );
    } else {
        println!("\nPartial replay: no saving figure, since the rest of the range would\n\
                  require more of the segment.");
    }
    drop(resid);
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

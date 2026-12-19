//! Replay a range from segbuild-R plus segbuild-LLW, with no fallback.
//!
//! This is the test the whole reduction rests on. R carries only what a range
//! imports; LLW says which of its own writes a replay must keep and until
//! when. The claim is that those two are **sufficient** -- that a replay
//! holding the last `n` blocks of writes plus the listed ones needs nothing
//! else. Until something runs that way, it is reasoning.
//!
//! So there is deliberately **no fallback store**. A read nothing can serve
//! is counted and returned as absent, which makes the state root diverge at
//! that block and stops the run. Either the pair is complete or this says
//! where it is not.
//!
//! # What is held
//!
//! * **the rolling window** -- every node the replay writes, for `n` blocks.
//!   This is what the listing's `n` refers to, and a consumer running a
//!   different one misses nodes.
//! * **the pinned set** -- a written node that LLW lists, held until the
//!   expiry block recorded for it.
//!
//! A write goes into *both* when it is listed. The window alone is not
//! enough for a long-lived node, and the pin alone is not enough either: the
//! expiry recorded is the last read that fell *outside* the window during the
//! build, so a node rewritten later and read again soon after is covered by
//! the window rather than by its stale pin.
//!
//! Usage: replay_llw <block-dir> <r-set> <llw-set> <segment-name> [--n 500]
//!            [--reroot N] [--rskj-index FILE]
//!
//! With `--rskj-index`, `<block-dir>` is read as **rskj's** `blocks` database
//! rather than a rustock one, and that file is the height-to-hash index rskj
//! exported beside it. The point is to replay against a chain that is already
//! on disk instead of converting one: the blocks themselves are the same
//! bytes, and only the way a height finds its hash differs.

use rustock_core::Block;
use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::processor::BlockProcessor;
use rustock_storage::block_source::BlockSource;
use rustock_storage::rskj_block_source::RskjBlockSource;
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::{TrieNode, TrieStore};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// How often the replay drops its in-memory trie and re-seeds from the state
/// root in the store. This is not a performance knob: it decides *which reads
/// reach the store at all*. Carrying the graph hides every node already
/// materialised in it, so a large value makes this replay need less than a
/// consumer that re-seeds every block -- which is what rskj's ExecuteBlocksAuto
/// does. Pass `--reroot 1` to replay the way rskj reads.
const REROOT_DEFAULT: u64 = 500;

/// The replay's own writes: `n` blocks of everything, plus the listed ones
/// until they expire.
struct Resident {
    /// Key -> (block last written, value).
    window: HashMap<[u8; 32], (u64, Box<[u8]>)>,
    /// Keys written at each of the last `n` blocks, oldest first.
    by_block: VecDeque<(u64, Vec<[u8; 32]>)>,
    /// Key -> (expiry, value), for nodes LLW lists.
    pinned: HashMap<[u8; 32], (u32, Box<[u8]>)>,
    /// Expiry block -> keys expiring then, so retiring is not a scan.
    by_expiry: BTreeMap<u32, Vec<[u8; 32]>>,
    /// What LLW says to keep, and until when.
    listing: HashMap<[u8; 32], u32>,
    n: usize,
    peak: usize,
}

impl Resident {
    fn advance(&mut self, block: u64) {
        self.by_block.push_back((block, Vec::new()));
        while self.by_block.len() > self.n {
            let Some((retiring, keys)) = self.by_block.pop_front() else { break };
            for k in keys {
                // Only if the copy held is the one retiring: a node rewritten
                // inside the window is on two lists, and dropping the newer
                // copy would lose it.
                if self.window.get(&k).is_some_and(|(w, _)| *w == retiring) {
                    self.window.remove(&k);
                }
            }
        }
        // Everything whose last recorded read has passed.
        let still: BTreeMap<u32, Vec<[u8; 32]>> = self.by_expiry.split_off(&(block as u32));
        let expired = std::mem::replace(&mut self.by_expiry, still);
        for (e, keys) in expired {
            for k in keys {
                if self.pinned.get(&k).is_some_and(|(x, _)| *x == e) {
                    self.pinned.remove(&k);
                }
            }
        }
        self.peak = self.peak.max(self.window.len() + self.pinned.len());
    }

    fn put(&mut self, block: u64, key: &[u8], value: &[u8]) {
        let Ok(k) = <[u8; 32]>::try_from(key) else { return };
        if let Some(&expiry) = self.listing.get(&k) {
            if expiry as u64 >= block {
                self.pinned.insert(k, (expiry, value.to_vec().into_boxed_slice()));
                self.by_expiry.entry(expiry).or_default().push(k);
            }
        }
        // Creation-based, matching the producer. A rewrite stores identical
        // bytes, so letting it extend the window would make this replay more
        // forgiving than the listing assumes -- and a test more forgiving
        // than reality proves nothing. Pinning above still runs on every
        // write, because a listed node must be re-pinned when rewritten.
        if self.window.contains_key(&k) {
            return;
        }
        self.window.insert(k, (block, value.to_vec().into_boxed_slice()));
        if let Some((_, back)) = self.by_block.back_mut() {
            back.push(k);
        }
    }

    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let k = <[u8; 32]>::try_from(key).ok()?;
        if let Some((_, v)) = self.window.get(&k) {
            return Some(v.to_vec());
        }
        self.pinned.get(&k).map(|(_, v)| v.to_vec())
    }
}

struct Store {
    resident: Mutex<Resident>,
    r: RocksDbTrieStore,
    block: AtomicU64,
    misses: AtomicU64,
    first_miss: Mutex<Option<(u64, String)>>,
}

impl TrieStore for Store {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(v) = self.resident.lock().unwrap().get(key) {
            return Some(v);
        }
        if let Some(v) = self.r.get(key) {
            return Some(v);
        }
        // Nothing else exists. Either R and LLW are sufficient or they are
        // not, and this is where that is decided.
        self.misses.fetch_add(1, Ordering::Relaxed);
        let mut f = self.first_miss.lock().unwrap();
        if f.is_none() {
            *f = Some((self.block.load(Ordering::Relaxed), hex::encode(key)));
        }
        None
    }

    fn put(&self, key: &[u8], value: &[u8]) {
        let b = self.block.load(Ordering::Relaxed);
        self.resident.lock().unwrap().put(b, key, value);
    }
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        anyhow::bail!(
            "usage: replay_llw <block-dir> <r-set> <llw-set> <segment-name> [--n 500]"
        );
    }
    let name = a[4].clone();
    let n: usize = a
        .iter()
        .position(|x| x == "--n")
        .and_then(|i| a.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(500);
    let reroot: u64 = a
        .iter()
        .position(|x| x == "--reroot")
        .and_then(|i| a.get(i + 1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(REROOT_DEFAULT);
    let parts: Vec<&str> = name.split('-').collect();
    anyhow::ensure!(parts.len() == 3, "{name} is not a NNN-start-end segment name");
    let (start, end): (u64, u64) = (parts[1].parse()?, parts[2].parse()?);

    let rskj_index = a
        .iter()
        .position(|x| x == "--rskj-index")
        .and_then(|i| a.get(i + 1))
        .cloned();
    let blocks: Arc<dyn BlockSource> = match &rskj_index {
        Some(index) => {
            println!("blocks    rskj at {} with index {index}", a[1]);
            Arc::new(RskjBlockSource::open(
                std::path::Path::new(&a[1]),
                std::path::Path::new(index),
            )?)
        }
        None => Arc::new(BlockStore::open_read_only(&a[1])?),
    };
    let r = RocksDbTrieStore::open_read_only(std::path::Path::new(&a[2]).join(&name).join("sealed"))
        .map_err(|e| anyhow::anyhow!("opening the reduced segment: {e}"))?;

    // The listing, whole, into memory: it is read once per write.
    let t_load = Instant::now();
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(false);
    let llw_dir = std::path::Path::new(&a[3]).join(&name).join("llw");
    let db = rocksdb::DB::open_for_read_only(&opts, &llw_dir, false)
        .map_err(|e| anyhow::anyhow!("opening {}: {e}", llw_dir.display()))?;
    let mut listing: HashMap<[u8; 32], u32> = HashMap::new();
    let mut ro = rocksdb::ReadOptions::default();
    ro.fill_cache(false);
    for item in db.iterator_opt(rocksdb::IteratorMode::Start, ro) {
        let (k, v) = item?;
        if let (Ok(k), Ok(v)) = (<[u8; 32]>::try_from(&k[..]), <[u8; 4]>::try_from(&v[..])) {
            listing.insert(k, u32::from_be_bytes(v));
        }
    }
    drop(db);
    let load_secs = t_load.elapsed().as_secs_f64();
    println!("segment   {name}  #{start}..#{end}  ({} blocks)", end - start + 1);
    println!("listing   {} entries, loaded in {load_secs:.1}s", listing.len());
    println!("window    n = {n} blocks, no fallback store");
    println!("reroot    every {reroot} block(s)");

    let store = Arc::new(Store {
        resident: Mutex::new(Resident {
            window: HashMap::new(),
            by_block: VecDeque::new(),
            pinned: HashMap::new(),
            by_expiry: BTreeMap::new(),
            listing,
            n,
            peak: 0,
        }),
        r,
        block: AtomicU64::new(start),
        misses: AtomicU64::new(0),
        first_miss: Mutex::new(None),
    });
    let trie: Arc<dyn TrieStore> = store.clone();
    let processor = BlockProcessor::new_read_only(RskHardforkConfig::mainnet(), blocks.clone());

    let first_hash = blocks.canonical_hash(start)?.context_msg("no canonical block at start")?;
    let header = blocks.header(first_hash)?.context_msg("no header at start")?;
    let parent = blocks.header(header.parent_hash)?.context_msg("no parent header")?;
    let seed = trie
        .get(parent.state_root.as_slice())
        .ok_or_else(|| anyhow::anyhow!("the seed root is not in the reduced segment"))?;
    let mut root = TrieNode::from_message(&seed, trie.as_ref());

    let t0 = Instant::now();
    let mut done = 0u64;
    for num in start..=end {
        store.block.store(num, Ordering::Relaxed);
        store.resident.lock().unwrap().advance(num);

        let hash = blocks.canonical_hash(num)?.context_msg("no canonical hash")?;
        let header = blocks.header(hash)?.context_msg("no header")?;
        let (txs, ommers) = blocks.body(hash)?.context_msg("no body")?;
        let expected = header.state_root;
        let p = processor
            .execute_block(&Block { header, transactions: txs, ommers }, &root, trie.clone())
            .map_err(|e| anyhow::anyhow!("executing #{num}: {e}"))?;
        if p.state_root_hash != expected {
            let f = store.first_miss.lock().unwrap();
            anyhow::bail!(
                "#{num}: state root mismatch, computed {:?} against header {expected:?}. \
                 {} read(s) could not be served; the first was at #{} for node 0x{}. \
                 R and LLW are not sufficient for this range at n={n}.",
                p.state_root_hash,
                store.misses.load(Ordering::Relaxed),
                f.as_ref().map(|(b, _)| *b).unwrap_or(0),
                f.as_ref().map(|(_, k)| k.clone()).unwrap_or_default()
            );
        }
        let root_hash = p.state_root_hash;
        root = p.new_state_root;
        done += 1;
        if done.is_multiple_of(reroot) {
            if let Some(d) = trie.get(root_hash.as_slice()) {
                root = TrieNode::from_message(&d, trie.as_ref());
            }
        }
    }

    let secs = t0.elapsed().as_secs_f64();
    let res = store.resident.lock().unwrap();
    let misses = store.misses.load(Ordering::Relaxed);
    println!("\nreplayed  {done} block(s), every state root verified, in {secs:.1}s");
    println!("rate      {:.0} blk/s", done as f64 / secs.max(0.001));
    println!(
        "resident  peak {} nodes ({} in the window, {} pinned at the end)",
        res.peak,
        res.window.len(),
        res.pinned.len()
    );
    println!(
        "misses    {misses}  {}",
        if misses == 0 {
            "-- R and LLW were sufficient: nothing else was consulted"
        } else {
            "-- SOMETHING WAS MISSING, see above"
        }
    );
    anyhow::ensure!(misses == 0, "{misses} read(s) could not be served");
    Ok(())
}

/// `Option::context` without pulling in the whole trait for one use.
trait ContextMsg<T> {
    fn context_msg(self, m: &str) -> anyhow::Result<T>;
}
impl<T> ContextMsg<T> for Option<T> {
    fn context_msg(self, m: &str) -> anyhow::Result<T> {
        self.ok_or_else(|| anyhow::anyhow!("{m}"))
    }
}

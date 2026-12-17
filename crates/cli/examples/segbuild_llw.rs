//! Build segbuild-LLW: the written nodes a replay must keep, and until when.
//!
//! segbuild-R carries only the nodes a range imports, because everything it
//! writes is derivable by re-executing it (`docs/segment-derivability.md`).
//! That took this node's set from 150 GB to 16 GB, and made it unusable by
//! every current replayer: they discard their writes (`fn put(..) {}`) and
//! rely on the segment to hand them back. A reduced segment cannot, so the
//! replay fails partway through a long range with a missing node.
//!
//! LLW closes that. A replay keeps the last `N` blocks of its own writes in
//! memory; anything read after falling out of that window is listed here with
//! the block after which it may finally be dropped.
//!
//! # The build discovers its own answer
//!
//! Replay the range against R with an `N`-block window of writes. A read the
//! window cannot serve *is* a long-lived node, by definition -- there is no
//! separate analysis pass. Its value comes from the original RW segment,
//! which exists precisely because it kept every write.
//!
//! The fallback is therefore a **build-time device**. A consumer running the
//! same `N` has no misses by construction and needs R and LLW alone.
//!
//! # Why N is per segment
//!
//! Measured on `094-9017692-9133347`, 115,656 blocks and 20.1 million written
//! nodes: 41.7% are needed for exactly one block, and the peak live set is
//! 73,128 -- a 275x reduction against holding them all. Resident size barely
//! moves with `N` while the listing shrinks steeply, so `N` is a storage knob
//! rather than a memory one, and the useful values are in the low hundreds
//! rather than the 1 the histogram's peak suggests.
//!
//! The best value differs by range, so it is recorded per segment in
//! `MANIFEST` as `R+LLW:<n>` and each can be re-optimised later without
//! rebuilding the rest.
//!
//! Usage:
//!   segbuild_llw <block-dir> <r-set> <rw-set> <out> [options]
//!     --n N          blocks of writes held in memory (default 200)
//!     --jobs N       parallel segments (default 2)
//!     --only NAME    one segment, for checking
//!     --stop PATH    touch to stop after the segments in flight
//!     --state PATH   completed segments, skipped on resume

use rustock_core::Block;
use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::processor::BlockProcessor;
use rustock_storage::segbuild_manifest::{self, SegmentKind};
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::{TrieNode, TrieStore};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const REROOT_EVERY: u64 = 500;

/// The replay's own writes for the last `n` blocks.
///
/// At 174 writes a block and `n` = 200 this holds about 34,800 nodes, so the
/// arena machinery in `window_store` -- fixed-stride keys, `u32` offsets,
/// binary search -- would buy a few megabytes for real complexity. That store
/// needs it because it holds gigabytes. What is worth taking from it is the
/// reason it exists: a `Vec<u8>` key is a heap allocation per entry and
/// measured at 7x the bytes it holds, so keys here are `[u8; 32]`.
///
/// Eviction needs no heap or priority queue. Blocks retire in order, so a
/// ring of per-block key lists *is* the eviction order, and retiring one
/// costs the writes of a single block.
struct WriteWindow {
    /// Key -> (block it was last written at, value).
    live: HashMap<[u8; 32], (u64, Box<[u8]>)>,
    /// (block, keys written at it), oldest at the front.
    by_block: VecDeque<(u64, Vec<[u8; 32]>)>,
    n: usize,
    peak: usize,
}

impl WriteWindow {
    fn new(n: usize) -> Self {
        Self { live: HashMap::new(), by_block: VecDeque::new(), n, peak: 0 }
    }

    /// Begin `block`, retiring whatever has fallen out of the window.
    fn advance(&mut self, block: u64) {
        self.by_block.push_back((block, Vec::new()));
        while self.by_block.len() > self.n {
            let Some((retiring, keys)) = self.by_block.pop_front() else { break };
            for k in keys {
                // A node rewritten inside the window sits on two block lists.
                // Drop it only if the copy held is the one being retired;
                // otherwise the rewrite is lost and the next read of it is a
                // missing node, which is indistinguishable from a genuine
                // absence (trie-segments-design 6.9d).
                if self.live.get(&k).is_some_and(|(w, _)| *w == retiring) {
                    self.live.remove(&k);
                }
            }
        }
        self.peak = self.peak.max(self.live.len());
    }

    fn put(&mut self, block: u64, key: &[u8], value: &[u8]) {
        let Ok(k) = <[u8; 32]>::try_from(key) else { return };
        // Residency is measured from **creation**, not from the last write.
        //
        // A node's key is the hash of its content, so rewriting one stores
        // identical bytes and carries no new information. Refreshing its
        // block number anyway was the bug: it measured how long the node had
        // to survive *for a client that rewrites it*, and rustock rewrites a
        // loaded node on every save of a subtree containing it. A client that
        // does not -- rskj, or rustock once loaded nodes are marked saved --
        // must carry the node all the way from when it was first written, and
        // that span is longer. Keeping the first block measures the longer
        // span, so the listing covers both.
        //
        // After eviction the node is genuinely absent, so a later write is a
        // new creation and starts a new span. That is what the early return
        // below does *not* suppress.
        if self.live.contains_key(&k) {
            return;
        }
        self.live.insert(k, (block, value.to_vec().into_boxed_slice()));
        if let Some((_, back)) = self.by_block.back_mut() {
            back.push(k);
        }
    }

    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let k = <[u8; 32]>::try_from(key).ok()?;
        self.live.get(&k).map(|(_, v)| v.to_vec())
    }
}

/// Serves the replay and records what the window could not hold.
struct Probe {
    window: Mutex<WriteWindow>,
    /// The reduced segment: everything this range imports.
    r: RocksDbTrieStore,
    /// The original segment, for writes that fell out of the window. Not
    /// resident -- it is read from disk and only on a miss.
    fallback: RocksDbTrieStore,
    /// Key -> block of its last miss, which is when a consumer may drop it.
    /// Cannot be streamed: the last read is not final until the replay ends,
    /// which is also why it is not an I/O stall.
    llw: Mutex<HashMap<[u8; 32], u32>>,
    block: AtomicU64,
    misses: AtomicU64,
    /// Time spent waiting on the fallback, to measure rather than guess the
    /// fraction of a worker that is blocked on I/O.
    stall_nanos: AtomicU64,
    /// Reads nothing could serve. The replay still verifies every root, so a
    /// non-zero count here is a read for a node that does not exist.
    unserved: AtomicU64,
}

impl TrieStore for Probe {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(v) = self.window.lock().unwrap().get(key) {
            return Some(v);
        }
        if let Some(v) = self.r.get(key) {
            return Some(v);
        }
        // Not in the window and not imported, so the range wrote it and the
        // window has let it go: a long-lived node, which is exactly what this
        // build is looking for.
        let t = Instant::now();
        let got = self.fallback.get(key);
        self.stall_nanos.fetch_add(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
        match got {
            Some(v) => {
                self.misses.fetch_add(1, Ordering::Relaxed);
                if let Ok(k) = <[u8; 32]>::try_from(key) {
                    let now = self.block.load(Ordering::Relaxed) as u32;
                    self.llw.lock().unwrap().insert(k, now);
                }
                Some(v)
            }
            None => {
                self.unserved.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    fn put(&self, key: &[u8], value: &[u8]) {
        let b = self.block.load(Ordering::Relaxed);
        self.window.lock().unwrap().put(b, key, value);
    }
}

struct Outcome {
    blocks: u64,
    entries: u64,
    bytes: u64,
    misses: u64,
    peak_window: usize,
    stall_secs: f64,
    unserved: u64,
    secs: f64,
}

fn mb(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn build_one(
    name: &str,
    start: u64,
    end: u64,
    r_set: &Path,
    rw_set: &Path,
    out: &Path,
    n: usize,
    blocks: &Arc<BlockStore>,
    processor: &BlockProcessor,
) -> anyhow::Result<Outcome> {
    let t0 = Instant::now();
    let r = RocksDbTrieStore::open_read_only(r_set.join(name).join("sealed"))
        .map_err(|e| anyhow::anyhow!("opening the reduced segment {name}: {e}"))?;
    let fallback = RocksDbTrieStore::open_read_only(rw_set.join(name).join("sealed"))
        .map_err(|e| anyhow::anyhow!("opening the original segment {name} as fallback: {e}"))?;

    let probe = Arc::new(Probe {
        window: Mutex::new(WriteWindow::new(n)),
        r,
        fallback,
        llw: Mutex::new(HashMap::new()),
        block: AtomicU64::new(start),
        misses: AtomicU64::new(0),
        stall_nanos: AtomicU64::new(0),
        unserved: AtomicU64::new(0),
    });
    let store: Arc<dyn TrieStore> = probe.clone();

    let first_hash = blocks
        .canonical_hash(start)?
        .ok_or_else(|| anyhow::anyhow!("no canonical block at #{start}"))?;
    let header = blocks
        .header(first_hash)?
        .ok_or_else(|| anyhow::anyhow!("no header at #{start}"))?;
    let parent = blocks
        .header(header.parent_hash)?
        .ok_or_else(|| anyhow::anyhow!("no parent header for #{start}"))?;
    let seed = parent.state_root;
    let seed_data = store
        .get(seed.as_slice())
        .ok_or_else(|| anyhow::anyhow!("the seed root {seed:?} of #{} is in neither the reduced segment nor the original", parent.number))?;
    let mut root = TrieNode::from_message(&seed_data, store.as_ref());

    let mut done = 0u64;
    for num in start..=end {
        probe.block.store(num, Ordering::Relaxed);
        probe.window.lock().unwrap().advance(num);

        let hash = blocks
            .canonical_hash(num)?
            .ok_or_else(|| anyhow::anyhow!("no canonical hash at #{num}"))?;
        let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header at #{num}"))?;
        let (txs, ommers) =
            blocks.body(hash)?.ok_or_else(|| anyhow::anyhow!("no body at #{num}"))?;
        let expected = header.state_root;

        let p = processor
            .execute_block(&Block { header, transactions: txs, ommers }, &root, store.clone())
            .map_err(|e| anyhow::anyhow!("executing #{num}: {e}"))?;
        anyhow::ensure!(
            p.state_root_hash == expected,
            "#{num}: state root mismatch, computed {:?} against header {expected:?}",
            p.state_root_hash
        );
        let root_hash = p.state_root_hash;
        root = p.new_state_root;
        done += 1;
        if done.is_multiple_of(REROOT_EVERY) {
            if let Some(d) = store.get(root_hash.as_slice()) {
                root = TrieNode::from_message(&d, store.as_ref());
            }
        }
    }

    // Written under a name no reader accepts, renamed only once the replay
    // reached the end, so an interrupted build leaves nothing usable.
    let building = out.join(format!(".building-{name}"));
    if building.exists() {
        std::fs::remove_dir_all(&building)?;
    }
    std::fs::create_dir_all(&building)?;
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(true);
    let db = rocksdb::DB::open(&opts, building.join("llw"))?;
    let llw = probe.llw.lock().unwrap();
    let mut batch = rocksdb::WriteBatch::default();
    let (mut entries, mut bytes) = (0u64, 0u64);
    for (k, expiry) in llw.iter() {
        batch.put(k, expiry.to_be_bytes());
        entries += 1;
        bytes += 36;
        if entries.is_multiple_of(4096) {
            db.write(std::mem::take(&mut batch))?;
        }
    }
    db.write(batch)?;
    db.flush()?;
    drop(llw);
    drop(db);

    let final_dir = out.join(name);
    if final_dir.exists() {
        std::fs::remove_dir_all(&final_dir)?;
    }
    std::fs::rename(&building, &final_dir)?;

    let w = probe.window.lock().unwrap();
    Ok(Outcome {
        blocks: done,
        entries,
        bytes,
        misses: probe.misses.load(Ordering::Relaxed),
        peak_window: w.peak,
        stall_secs: probe.stall_nanos.load(Ordering::Relaxed) as f64 / 1e9,
        unserved: probe.unserved.load(Ordering::Relaxed),
        secs: t0.elapsed().as_secs_f64(),
    })
}

fn flag(a: &[String], name: &str) -> Option<String> {
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        anyhow::bail!(
            "usage: segbuild_llw <block-dir> <r-set> <rw-set> <out> \
             [--n N] [--jobs N] [--only NAME] [--stop PATH] [--state PATH]"
        );
    }
    let block_dir = PathBuf::from(&a[1]);
    let r_set = PathBuf::from(&a[2]);
    let rw_set = PathBuf::from(&a[3]);
    let out = PathBuf::from(&a[4]);
    let n: usize = flag(&a, "--n").and_then(|s| s.parse().ok()).unwrap_or(200);
    let jobs: usize = flag(&a, "--jobs").and_then(|s| s.parse().ok()).unwrap_or(2);
    let only = flag(&a, "--only");
    let stop_file = flag(&a, "--stop").map(PathBuf::from);
    let state_file = flag(&a, "--state").map(PathBuf::from);
    std::fs::create_dir_all(&out)?;

    let set = segbuild_manifest::read(&r_set)?;
    println!("{}", set.summary());

    let already: std::collections::HashSet<String> = state_file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.lines().map(|l| l.trim().to_string()).collect())
        .unwrap_or_default();

    let mut queue: Vec<(String, u64, u64)> = set
        .segments
        .iter()
        // The pre-Unitrie ranges were never reduced -- Orchid roots name no
        // node in a Unitrie store -- so they carry every write already and
        // have nothing to list.
        .filter(|s| s.kind != SegmentKind::ReadWrite)
        .filter(|s| only.as_ref().is_none_or(|o| &s.name() == o))
        .filter(|s| !already.contains(&s.name()) && !out.join(s.name()).exists())
        .map(|s| (s.name(), s.start, s.end))
        .collect();
    queue.sort_by_key(|(_, s, e)| e - s);

    let total = queue.len();
    let total_blocks: u64 = queue.iter().map(|(_, s, e)| e - s + 1).sum();
    println!(
        "{total} segment(s) to list, {total_blocks} blocks, N={n}, {jobs} worker(s)\n  \
         reduced  {}\n  fallback {}\n  out      {}",
        r_set.display(),
        rw_set.display(),
        out.display()
    );

    let queue = Arc::new(Mutex::new(queue));
    let stop = Arc::new(AtomicBool::new(false));
    let done_segments = Arc::new(AtomicU64::new(0));
    let done_blocks = Arc::new(AtomicU64::new(0));
    let failed = Arc::new(Mutex::new(Vec::<String>::new()));
    let tot_entries = Arc::new(AtomicU64::new(0));
    let tot_bytes = Arc::new(AtomicU64::new(0));
    let t0 = Instant::now();

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let (queue, stop, done_segments, done_blocks, failed) =
                (queue.clone(), stop.clone(), done_segments.clone(), done_blocks.clone(), failed.clone());
            let (tot_entries, tot_bytes) = (tot_entries.clone(), tot_bytes.clone());
            let (block_dir, r_set, rw_set, out) =
                (block_dir.clone(), r_set.clone(), rw_set.clone(), out.clone());
            let (stop_file, state_file) = (stop_file.clone(), state_file.clone());
            scope.spawn(move || {
                let blocks = match BlockStore::open_read_only(&block_dir) {
                    Ok(b) => Arc::new(b),
                    Err(e) => {
                        eprintln!("worker could not open the block store: {e}");
                        stop.store(true, Ordering::Relaxed);
                        return;
                    }
                };
                let processor = BlockProcessor::new(RskHardforkConfig::mainnet(), blocks.clone());
                loop {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if stop_file.as_ref().is_some_and(|f| f.exists()) {
                        stop.store(true, Ordering::Relaxed);
                        println!("stop file seen; taking no further segments");
                        return;
                    }
                    let job = { queue.lock().unwrap().pop() };
                    let Some((name, start, end)) = job else { return };
                    match build_one(
                        &name, start, end, &r_set, &rw_set, &out, n, &blocks, &processor,
                    ) {
                        Ok(o) => {
                            tot_entries.fetch_add(o.entries, Ordering::Relaxed);
                            tot_bytes.fetch_add(o.bytes, Ordering::Relaxed);
                            done_blocks.fetch_add(o.blocks, Ordering::Relaxed);
                            let k = done_segments.fetch_add(1, Ordering::Relaxed) + 1;
                            let pct = 100.0 * done_blocks.load(Ordering::Relaxed) as f64
                                / total_blocks.max(1) as f64;
                            println!(
                                "[{k}/{total} {pct:.1}%] {name}: {} blocks, {} entries \
                                 ({:.1} MB), {} miss(es), window peak {} nodes, \
                                 {:.0}s of {:.0}s blocked on the fallback ({:.1}%), \
                                 {:.0} blk/s",
                                o.blocks,
                                o.entries,
                                mb(o.bytes),
                                o.misses,
                                o.peak_window,
                                o.stall_secs,
                                o.secs,
                                100.0 * o.stall_secs / o.secs.max(0.001),
                                o.blocks as f64 / o.secs.max(0.001)
                            );
                            if o.unserved > 0 {
                                println!("    note: {} read(s) nothing could serve", o.unserved);
                            }
                            if let Some(p) = &state_file {
                                use std::io::Write;
                                if let Ok(mut f) =
                                    std::fs::OpenOptions::new().create(true).append(true).open(p)
                                {
                                    let _ = writeln!(f, "{name}");
                                }
                            }
                        }
                        Err(e) => {
                            println!("[FAILED] {name}: {e}");
                            failed.lock().unwrap().push(format!("{name}: {e}"));
                        }
                    }
                }
            });
        }
    });

    let f = failed.lock().unwrap();
    println!(
        "\n{} segment(s) listed in {:.1} min, {} failed\n  {} entries, {:.2} GB of LLW at N={n}",
        done_segments.load(Ordering::Relaxed),
        t0.elapsed().as_secs_f64() / 60.0,
        f.len(),
        tot_entries.load(Ordering::Relaxed),
        tot_bytes.load(Ordering::Relaxed) as f64 / (1u64 << 30) as f64
    );
    for line in f.iter() {
        println!("  FAILED {line}");
    }
    anyhow::ensure!(f.is_empty(), "{} segment(s) failed", f.len());
    Ok(())
}

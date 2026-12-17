//! Build a reads-only copy of a segbuild set: the same ranges, carrying only
//! the nodes a replay must be given.
//!
//! A segment holds every node its build read **or wrote** (`WindowStore`: `put`
//! inserts, `get` inserts on a hit). Only the reads are required to replay the
//! range; re-executing it produces everything it wrote. Measured on this
//! node's own segments the difference is large and grows with range length --
//! 79% of a 392-block segment is removable, 94% of a 9,493-block one
//! (`docs/segbuild-continuous-design.md` §2.1a).
//!
//! # How a segment is reduced
//!
//! Replay the range with the existing segment as the only source of
//! pre-existing state, through a store that keeps the replay's own writes
//! apart from what it has to fetch:
//!
//! * `put` goes to a window store, and is never emitted. Those nodes are
//!   produced by the replay.
//! * `get` checks the window first. A hit means the replay made it. A miss
//!   falls through to the source segment, and *that* node is emitted: the
//!   segment genuinely had to supply it.
//!
//! Every block's state root is checked against its header, so a reduced
//! segment is only produced from a replay that verified end to end.
//!
//! # The seed
//!
//! A range's replay starts from the state root of the block before it, and
//! that node is not always in its own segment: segments built by the old
//! offline tool usually lack it, which is why 96 of the original 97 chunks
//! could not replay their own first block (`docs/trie-segments-design.md`
//! §11.3a). It is, however, a node the *previous* range wrote, and writes are
//! captured -- so the previous segment is opened as a second source. A node
//! taken from there is emitted too, because the reduced segment has to carry
//! it.
//!
//! # What this set is and is not sound for
//!
//! It is sound for replaying a range with this client, which is what it was
//! measured against. It is **not** a smaller general-purpose state source: by
//! §6.9d a segment is sound for the code that sealed it, and dropping the
//! written nodes removes the margin that covers a consumer which seeds from
//! inside a range, replays only part of one, or reads the end state without
//! replaying. The input set is never modified, so this is reversible by
//! deleting the output.
//!
//! # Running it
//!
//! Hours, so: a stop file for a graceful halt, a state file to resume, each
//! segment's result in the log as it lands, and a progress percentage.
//! Segments are independent, so they run in parallel; a segment is written
//! under `.building-<name>` and renamed only after its replay verified, so an
//! interrupted run leaves nothing that parses as a segment.
//!
//! Usage:
//!   segbuild_reads_only <block-dir> <in-set> <out-set> [options]
//!     --jobs N       parallel segments (default 3, leaving a core for the node)
//!     --stop PATH    touch to stop gracefully after the segments in flight
//!     --state PATH   record completed segments here, and skip them on resume
//!     --only NAME    just this segment, for checking one
//!     --tmp PATH     where each worker's window spills (default: TMPDIR)
//!     --check-seeds  report, for every segment, whether its replay can start
//!                    at all, and exit. Seconds rather than hours, and the
//!                    only cheap way to know a long run will not fail late.

use rustock_core::Block;
use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::processor::BlockProcessor;
use rustock_storage::window_store::{WindowConfig, WindowStore};
use rustock_storage::{BlockStore, RocksDbTrieStore};
#[path = "support/foreign_reads.rs"]
mod foreign_reads;

use rustock_trie::{TrieNode, TrieStore, TrieKeySlice};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const CF_TRIE: &str = "trie_nodes";
/// As the builder does, to bound the materialized tree.
const REROOT_EVERY: u64 = 500;
/// Emitted nodes per write batch.
const BATCH_NODES: usize = 4096;

/// How often to walk the *foreign* read set during the build.
///
/// The reduction keeps what this replay reads, and rskj reads Bridge storage
/// cells and precompile accounts that rustock never consults. Left alone, the
/// reduction therefore deletes exactly the nodes `repair_chunk` had added for
/// those clients -- which is the bug this sweep exists to prevent, measured
/// as 17 of 117 chunks failing an rskj replay over nodes the producer never
/// touched.
///
/// Sampling is sound because the sweep is only ever after *imports*. A node
/// the range writes is not wanted here -- the consumer rebuilds it -- and an
/// import, by definition, is not written by the range, so it is reachable at
/// every root in the range until something replaces it. Any one sweep while
/// it is reachable captures it. Dense sweeping buys only the short-lived
/// case: an import that becomes reachable and is replaced inside one stride.
///
/// Zero disables it, which reproduces the old, broken behaviour.
const FOREIGN_STRIDE: u64 = 256;

struct Segment {
    name: String,
    dir: PathBuf,
    start: u64,
    end: u64,
}

/// Reads are emitted, writes are not.
struct Probe {
    /// What the replay produced. A window rather than a map: a 4 GB segment's
    /// nodes in a `HashMap<Vec<u8>, Vec<u8>>` measured at 7x the bytes they
    /// hold, which on this machine is an OOM rather than a slowdown.
    own: WindowStore,
    /// The segment being reduced.
    source: RocksDbTrieStore,
    /// The previous segment, for the seed the source may lack (§11.3a).
    prev: Option<RocksDbTrieStore>,
    /// Nodes the replay had to be given.
    out: Mutex<(rocksdb::WriteBatch, usize)>,
    out_db: Arc<rocksdb::DB>,
    emitted: AtomicU64,
    emitted_bytes: AtomicU64,
    from_prev: AtomicU64,
    unserved: AtomicU64,
}

impl Probe {
    fn emit(&self, key: &[u8], value: &[u8]) {
        let cf = self.out_db.cf_handle(CF_TRIE).expect("out cf");
        let mut guard = self.out.lock().unwrap_or_else(|e| e.into_inner());
        guard.0.put_cf(cf, key, value);
        guard.1 += 1;
        if guard.1 >= BATCH_NODES {
            let batch = std::mem::take(&mut guard.0);
            guard.1 = 0;
            drop(guard);
            let _ = self.out_db.write(batch);
        }
        self.emitted.fetch_add(1, Ordering::Relaxed);
        self.emitted_bytes.fetch_add((key.len() + value.len()) as u64, Ordering::Relaxed);
    }

    fn flush(&self) -> anyhow::Result<()> {
        let mut guard = self.out.lock().unwrap_or_else(|e| e.into_inner());
        let batch = std::mem::take(&mut guard.0);
        guard.1 = 0;
        drop(guard);
        self.out_db.write(batch)?;
        self.out_db.flush()?;
        Ok(())
    }
}

impl TrieStore for Probe {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(v) = self.own.get(key) {
            return Some(v);
        }
        if let Some(v) = self.source.get(key) {
            self.emit(key, &v);
            self.own.put(key, &v);
            return Some(v);
        }
        if let Some(prev) = &self.prev {
            if let Some(v) = prev.get(key) {
                self.from_prev.fetch_add(1, Ordering::Relaxed);
                self.emit(key, &v);
                self.own.put(key, &v);
                return Some(v);
            }
        }
        self.unserved.fetch_add(1, Ordering::Relaxed);
        None
    }

    fn put(&self, key: &[u8], value: &[u8]) {
        self.own.put(key, value);
    }
}

fn parse_segment(dir: &Path) -> Option<Segment> {
    let name = dir.file_name()?.to_str()?.to_string();
    let parts: Vec<&str> = name.split('-').collect();
    if parts.len() != 3 || !parts[0].chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(Segment {
        start: parts[1].parse().ok()?,
        end: parts[2].parse().ok()?,
        name,
        dir: dir.to_path_buf(),
    })
}

fn open_ro(dir: &Path) -> anyhow::Result<RocksDbTrieStore> {
    RocksDbTrieStore::open_read_only(dir.join("sealed"))
        .map_err(|e| anyhow::anyhow!("opening {}/sealed: {e}", dir.display()))
}

fn mb(b: u64) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

struct Outcome {
    blocks: u64,
    stored_bytes: u64,
    emitted: u64,
    emitted_bytes: u64,
    from_prev: u64,
    unserved: u64,
    secs: f64,
}

#[allow(clippy::too_many_arguments)]
fn reduce(
    seg: &Segment,
    prev_dir: Option<&PathBuf>,
    blocks: &Arc<BlockStore>,
    processor: &BlockProcessor,
    out_set: &Path,
    tmp_root: &Path,
    foreign_stride: u64,
) -> anyhow::Result<Outcome> {
    let t0 = std::time::Instant::now();
    // Built once per segment: sorted so consecutive descents share their
    // prefix in the block cache, and shared with repair_chunk so the set a
    // reduction preserves and the set a repair restores cannot diverge.
    let foreign_keys = foreign_reads::keys_to_walk_with(&[]);
    let foreign_slices: Vec<TrieKeySlice> =
        foreign_keys.iter().map(|k| TrieKeySlice::from_key(k)).collect();
    // One handle for the whole segment: the census needs an iterator and the
    // replay needs a `TrieStore`, and opening the sealed store twice means two
    // read-only handles replaying the same write-ahead logs. Under three
    // workers that failed with a bare ENOENT on exactly the segments carrying
    // two WAL files, while the same segment reduced cleanly on its own.
    let mut opts = rocksdb::Options::default();
    opts.create_if_missing(false);
    let src_db = Arc::new(
        rocksdb::DB::open_cf_for_read_only(&opts, seg.dir.join("sealed"), vec![CF_TRIE], false)
            .map_err(|e| {
                anyhow::anyhow!("opening {}/sealed read-only: {e}", seg.dir.display())
            })?,
    );

    // Census the input the same way the output is counted: raw key+value.
    let cf = src_db
        .cf_handle(CF_TRIE)
        .ok_or_else(|| anyhow::anyhow!("no {CF_TRIE} cf in {}/sealed", seg.dir.display()))?;
    let mut ro = rocksdb::ReadOptions::default();
    ro.fill_cache(false);
    let mut stored_bytes = 0u64;
    for item in src_db.iterator_cf_opt(cf, ro, rocksdb::IteratorMode::Start) {
        let (k, v) = item?;
        stored_bytes += (k.len() + v.len()) as u64;
    }
    let source = RocksDbTrieStore::from_db(src_db.clone());
    let prev = match prev_dir {
        Some(p) => open_ro(p).ok(),
        None => None,
    };

    // Under a name no reader accepts until the replay has verified.
    let building = out_set.join(format!(".building-{}", seg.name));
    if building.exists() {
        std::fs::remove_dir_all(&building)?;
    }
    std::fs::create_dir_all(building.join("sealed"))?;
    let mut out_opts = rocksdb::Options::default();
    out_opts.create_if_missing(true);
    out_opts.create_missing_column_families(true);
    let out_db = Arc::new(rocksdb::DB::open_cf(
        &out_opts,
        building.join("sealed"),
        vec![CF_TRIE],
    )?);

    // Removed on the way out of this function whatever happens: a failed
    // segment used to leave its window behind, and over a long run those
    // accumulate at gigabytes apiece.
    struct Scrub(PathBuf);
    impl Drop for Scrub {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let tmp = tmp_root.join(format!("window-{}", seg.name));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)?;
    }
    std::fs::create_dir_all(&tmp)?;
    let _scrub = Scrub(tmp.clone());
    let own = WindowStore::new(
        WindowConfig { seal_bytes: 256 * 1024 * 1024, tables: 2, dir: tmp.clone() },
        None,
    )?;

    let probe = Arc::new(Probe {
        own,
        source,
        prev,
        out: Mutex::new((rocksdb::WriteBatch::default(), 0)),
        out_db: out_db.clone(),
        emitted: AtomicU64::new(0),
        emitted_bytes: AtomicU64::new(0),
        from_prev: AtomicU64::new(0),
        unserved: AtomicU64::new(0),
    });
    let store: Arc<dyn TrieStore> = probe.clone();

    let first_hash = blocks
        .canonical_hash(seg.start)?
        .ok_or_else(|| anyhow::anyhow!("no canonical block at #{}", seg.start))?;
    let first_header = blocks
        .header(first_hash)?
        .ok_or_else(|| anyhow::anyhow!("no header at #{}", seg.start))?;
    let parent = blocks
        .header(first_header.parent_hash)?
        .ok_or_else(|| anyhow::anyhow!("no parent header for #{}", seg.start))?;
    let seed = parent.state_root;
    let seed_data = store.get(seed.as_slice()).ok_or_else(|| {
        anyhow::anyhow!(
            "the seed root {seed:?} of #{} is in neither this segment nor the previous \
             one, so the range cannot be replayed from the set alone",
            parent.number
        )
    })?;
    let mut root = TrieNode::from_message(&seed_data, store.as_ref());

    let mut done = 0u64;
    for n in seg.start..=seg.end {
        probe.own.set_block(n);
        let hash = blocks
            .canonical_hash(n)?
            .ok_or_else(|| anyhow::anyhow!("no canonical hash at #{n}"))?;
        let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header at #{n}"))?;
        let (txs, ommers) =
            blocks.body(hash)?.ok_or_else(|| anyhow::anyhow!("no body at #{n}"))?;
        let header_root = header.state_root;

        let processed = processor
            .execute_block(&Block { header, transactions: txs, ommers }, &root, store.clone())
            .map_err(|e| anyhow::anyhow!("executing #{n}: {e}"))?;
        if processed.state_root_hash != header_root {
            anyhow::bail!(
                "state root mismatch at #{n}: computed {:?}, header {header_root:?}",
                processed.state_root_hash
            );
        }
        let root_hash = processed.state_root_hash;
        root = processed.new_state_root;
        done += 1;

        // Walk the paths a foreign client reads, so the nodes on them are
        // emitted as imports rather than silently dropped. First and last
        // block always, because a consumer seeds at the range's edges.
        if foreign_stride > 0
            && (n == seg.start || n == seg.end || (n - seg.start).is_multiple_of(foreign_stride))
        {
            foreign_reads::walk_all(&root, &foreign_slices, store.as_ref());
        }
        if done.is_multiple_of(REROOT_EVERY) {
            if let Some(data) = store.get(root_hash.as_slice()) {
                root = TrieNode::from_message(&data, store.as_ref());
            }
        }
    }

    probe.flush()?;
    probe.own.finish()?;
    drop(store);
    let probe = Arc::try_unwrap(probe).map_err(|_| anyhow::anyhow!("probe still shared"))?;
    let out = Outcome {
        blocks: done,
        stored_bytes,
        emitted: probe.emitted.load(Ordering::Relaxed),
        emitted_bytes: probe.emitted_bytes.load(Ordering::Relaxed),
        from_prev: probe.from_prev.load(Ordering::Relaxed),
        unserved: probe.unserved.load(Ordering::Relaxed),
        secs: t0.elapsed().as_secs_f64(),
    };
    drop(probe);
    drop(out_db);

    // Only now does it become a segment.
    let final_dir = out_set.join(&seg.name);
    if final_dir.exists() {
        std::fs::remove_dir_all(&final_dir)?;
    }
    std::fs::rename(&building, &final_dir)?;
    Ok(out)
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        anyhow::bail!(
            "usage: segbuild_reads_only <block-dir> <in-set> <out-set> \
             [--jobs N] [--stop PATH] [--state PATH] [--only NAME] [--tmp PATH] [--foreign-stride N]"
        );
    }
    let block_dir = PathBuf::from(&args[1]);
    let in_set = PathBuf::from(&args[2]);
    let out_set = PathBuf::from(&args[3]);
    let jobs: usize = flag(&args, "--jobs").and_then(|s| s.parse().ok()).unwrap_or(3);
    let stop_file = flag(&args, "--stop").map(PathBuf::from);
    let state_file = flag(&args, "--state").map(PathBuf::from);
    let only = flag(&args, "--only");
    let foreign_stride: u64 = flag(&args, "--foreign-stride")
        .and_then(|s| s.parse().ok())
        .unwrap_or(FOREIGN_STRIDE);
    let tmp_root = flag(&args, "--tmp")
        .map(PathBuf::from)
        .or_else(|| std::env::var("TMPDIR").ok().map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);

    std::fs::create_dir_all(&out_set)?;
    std::fs::create_dir_all(&tmp_root)?;

    let mut segments: Vec<Segment> = std::fs::read_dir(&in_set)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter_map(|p| parse_segment(&p))
        .collect();
    segments.sort_by_key(|s| s.start);
    if segments.is_empty() {
        anyhow::bail!("no segments found in {}", in_set.display());
    }

    // The previous segment by range, for the seed.
    let prev_of: Vec<Option<PathBuf>> = (0..segments.len())
        .map(|i| if i == 0 { None } else { Some(segments[i - 1].dir.clone()) })
        .collect();

    // A replay that cannot find its seed fails at block one, and on a run of
    // this length that is worth knowing in seconds rather than in hours.
    if args.iter().any(|a| a == "--check-seeds") {
        let blocks = BlockStore::open_read_only(&block_dir)?;
        let (mut own, mut from_prev, mut missing) = (0u32, 0u32, 0u32);
        for (i, seg) in segments.iter().enumerate() {
            let Some(hash) = blocks.canonical_hash(seg.start)? else {
                println!("{}: no canonical block at #{}", seg.name, seg.start);
                missing += 1;
                continue;
            };
            let Some(header) = blocks.header(hash)? else { continue };
            let Some(parent) = blocks.header(header.parent_hash)? else { continue };
            let seed = parent.state_root;
            let here = open_ro(&seg.dir).ok().and_then(|s| s.get(seed.as_slice())).is_some();
            let there = match (here, prev_of[i].as_ref()) {
                (false, Some(p)) => {
                    open_ro(p).ok().and_then(|s| s.get(seed.as_slice())).is_some()
                }
                _ => false,
            };
            match (here, there) {
                (true, _) => own += 1,
                (false, true) => {
                    from_prev += 1;
                    println!("{}: seed comes from the previous segment", seg.name);
                }
                (false, false) => {
                    missing += 1;
                    println!(
                        "{}: seed {seed:?} of #{} is in NEITHER segment -- this range \
                         cannot be reduced from the set alone",
                        seg.name, parent.number
                    );
                }
            }
        }
        println!(
            "\n{} segment(s): {own} carry their own seed, {from_prev} need the previous \
             segment, {missing} cannot start",
            segments.len()
        );
        return Ok(());
    }

    let already: std::collections::HashSet<String> = state_file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.lines().map(|l| l.trim().to_string()).collect())
        .unwrap_or_default();

    let mut queue: Vec<(Segment, Option<PathBuf>)> = segments
        .into_iter()
        .zip(prev_of)
        .filter(|(s, _)| only.as_ref().is_none_or(|o| &s.name == o))
        .filter(|(s, _)| !already.contains(&s.name) && !out_set.join(&s.name).exists())
        .collect();
    // Largest first, and workers `pop()` from the end, so sort *ascending*.
    // Sorting descending here would hand out the smallest first and leave the
    // run ending on one multi-gigabyte segment with the other workers idle --
    // which is what this line originally did, comment and all.
    queue.sort_by_key(|(s, _)| s.end - s.start);

    // The pre-Unitrie ranges cannot be replayed at all: their headers carry an
    // Orchid root, which names no node in a Unitrie store, so they can neither
    // be seeded nor verified (`segment_build::UNITRIE_FROM`). Leave them out
    // rather than have each one iterate a multi-gigabyte store before failing
    // at its seed; they have to be copied across unreduced.
    let (skipped, kept): (Vec<_>, Vec<_>) =
        queue.into_iter().partition(|(s, _)| s.start < 1_591_000);
    let mut queue = kept;
    if !skipped.is_empty() {
        println!(
            "  skipping {} pre-Unitrie segment(s), to be copied unreduced: {}",
            skipped.len(),
            skipped.iter().map(|(s, _)| s.name.as_str()).collect::<Vec<_>>().join(" ")
        );
    }
    let _ = &mut queue;

    let total_blocks: u64 = queue.iter().map(|(s, _)| s.end - s.start + 1).sum();
    let total_segments = queue.len();
    println!(
        "{total_segments} segment(s), {total_blocks} blocks, {jobs} worker(s)\n  in   {}\n  out  {}\n  tmp  {}",
        in_set.display(),
        out_set.display(),
        tmp_root.display()
    );
    if already.len() + (total_segments) > 0 && !already.is_empty() {
        println!("  resuming: {} already done", already.len());
    }

    let queue = Arc::new(Mutex::new(queue));
    let stop = Arc::new(AtomicBool::new(false));
    let done_blocks = Arc::new(AtomicU64::new(0));
    let done_segments = Arc::new(AtomicU64::new(0));
    let failed = Arc::new(Mutex::new(Vec::<String>::new()));
    let in_bytes = Arc::new(AtomicU64::new(0));
    let out_bytes = Arc::new(AtomicU64::new(0));
    let t0 = std::time::Instant::now();

    std::thread::scope(|scope| {
        for _ in 0..jobs {
            let queue = queue.clone();
            let stop = stop.clone();
            let done_blocks = done_blocks.clone();
            let done_segments = done_segments.clone();
            let failed = failed.clone();
            let in_bytes = in_bytes.clone();
            let out_bytes = out_bytes.clone();
            let (block_dir, out_set, tmp_root) =
                (block_dir.clone(), out_set.clone(), tmp_root.clone());
            let stop_file = stop_file.clone();
            let state_file = state_file.clone();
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
                    if let Some(f) = &stop_file {
                        if f.exists() {
                            stop.store(true, Ordering::Relaxed);
                            println!("stop file seen; finishing nothing further");
                            return;
                        }
                    }
                    let job = { queue.lock().unwrap_or_else(|e| e.into_inner()).pop() };
                    let Some((seg, prev)) = job else { return };
                    let span = seg.end - seg.start + 1;
                    match reduce(
                        &seg,
                        prev.as_ref(),
                        &blocks,
                        &processor,
                        &out_set,
                        &tmp_root,
                        foreign_stride,
                    ) {
                        Ok(o) => {
                            in_bytes.fetch_add(o.stored_bytes, Ordering::Relaxed);
                            out_bytes.fetch_add(o.emitted_bytes, Ordering::Relaxed);
                            done_blocks.fetch_add(o.blocks, Ordering::Relaxed);
                            let n = done_segments.fetch_add(1, Ordering::Relaxed) + 1;
                            let pct = 100.0
                                * done_blocks.load(Ordering::Relaxed) as f64
                                / total_blocks.max(1) as f64;
                            println!(
                                "[{n}/{total_segments} {pct:.1}%] {}: {} blocks, {:.1} MB -> \
                                 {:.1} MB ({:.1}% removed), {} node(s), {} from the previous \
                                 segment, {:.0} blk/s",
                                seg.name,
                                o.blocks,
                                mb(o.stored_bytes),
                                mb(o.emitted_bytes),
                                100.0
                                    * (o.stored_bytes.saturating_sub(o.emitted_bytes)) as f64
                                    / o.stored_bytes.max(1) as f64,
                                o.emitted,
                                o.from_prev,
                                o.blocks as f64 / o.secs.max(0.001)
                            );
                            if o.unserved > 0 {
                                println!(
                                    "    note: {} read(s) served by neither segment; the \
                                     replay still verified every root",
                                    o.unserved
                                );
                            }
                            if let Some(p) = &state_file {
                                use std::io::Write;
                                if let Ok(mut f) =
                                    std::fs::OpenOptions::new().create(true).append(true).open(p)
                                {
                                    let _ = writeln!(f, "{}", seg.name);
                                }
                            }
                        }
                        Err(e) => {
                            println!("[FAILED] {}: {e}", seg.name);
                            failed
                                .lock()
                                .unwrap_or_else(|x| x.into_inner())
                                .push(format!("{}: {e}", seg.name));
                            done_blocks.fetch_add(span, Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });

    let f = failed.lock().unwrap_or_else(|e| e.into_inner());
    let (i, o) = (in_bytes.load(Ordering::Relaxed), out_bytes.load(Ordering::Relaxed));
    println!(
        "\n{} segment(s) reduced in {:.1} min, {} failed",
        done_segments.load(Ordering::Relaxed),
        t0.elapsed().as_secs_f64() / 60.0,
        f.len()
    );
    if i > 0 {
        println!(
            "  {:.2} GB -> {:.2} GB  ({:.1}% removed)",
            i as f64 / (1u64 << 30) as f64,
            o as f64 / (1u64 << 30) as f64,
            100.0 * (i - o) as f64 / i as f64
        );
    }
    for line in f.iter() {
        println!("  FAILED {line}");
    }
    if !f.is_empty() {
        anyhow::bail!("{} segment(s) failed", f.len());
    }
    Ok(())
}

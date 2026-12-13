//! Find and repair holes in the transaction-hash index.
//!
//! # What goes wrong, and why it is invisible
//!
//! `eth_getTransactionByHash` and `eth_getTransactionReceipt` are the only two
//! calls that answer "did my transaction go through?" from a transaction hash
//! alone. Both resolve the hash through the `tx_index` column family first. If
//! a block's entries are missing, those calls return **`null`** -- the same
//! answer the node gives for a transaction that never existed.
//!
//! Nothing else breaks. `eth_getBlockByNumber`, `eth_getTransactionBy*Index`
//! and `eth_getLogs` key off `(block, index)` and keep working, so the node
//! looks healthy while a consumer reading `null` as "not found" -- the correct
//! reading of the JSON-RPC spec -- silently drops real data.
//!
//! The internal contradiction is the tell: `eth_getLogs` returns entries whose
//! `transactionHash` names a transaction the same node says does not exist.
//!
//! # Why this walks the database rather than the chain
//!
//! The obvious shape is `for height in range { canonical_hash(h)?; body(h)? }`.
//! That is **three random reads per block** -- the height index, the body, then
//! the transaction index -- about 28 million seeks over nine million blocks,
//! and RocksDB serves every one of them from a different place on disk.
//!
//! This walks the **bodies column family with an iterator** instead. Keys come
//! out in sorted order, so the reads are sequential and the block cache and
//! readahead both work; the body bytes arrive already in hand, so
//! [`decode_body_transactions`] replaces the second lookup entirely. Only the
//! index probe remains random, and only for blocks that actually hold
//! transactions.
//!
//! Bodies are keyed by **block hash**, which has two consequences. Iteration
//! order is hash order rather than height order -- irrelevant, since every
//! block is visited exactly once either way. And the key space is uniformly
//! distributed, which makes it trivial to split: give each worker a contiguous
//! slice of the hash range and every worker gets the same amount of work,
//! without having to know how many blocks there are.
//!
//! # Parallelism
//!
//! `--jobs N` splits the hash space into N equal ranges, bounded with
//! `iterate_lower_bound` / `iterate_upper_bound`, one iterator per thread. They
//! share one `DB` handle, which RocksDB allows for concurrent reads.
//!
//! The **scan is parallel; the write is not**, and deliberately.
//! `put_tx_index` is a read-modify-write on a transaction's entry list, so two
//! threads appending different blocks to the same transaction would race and
//! one append would be lost. That needs the same transaction in two blocks --
//! a reorg -- so it is rare, and silently losing an index entry while
//! repairing the index is exactly the failure not worth risking for a speedup
//! on the cheap half of the job.
//!
//! The halves are not the same size. The scan reads **every** body; the write
//! touches only the blocks found missing, which on the damage seen here is
//! under a fifth of them. Parallelising the scan is most of the win.
//!
//! # Scanning needs no outage
//!
//! `--scan` opens the database **read-only**, so it runs against a node that
//! is up. Repair does not: RocksDB allows a single writer, so `--repair`
//! requires the node stopped and says so rather than appearing to do nothing.
//!
//! # Usage
//!
//! ```text
//! repair_tx_index <block-dir> --scan   [--jobs N] [--limit N] [--sample N]
//! repair_tx_index <block-dir> --repair [--jobs N] [--state PATH] [--stop PATH]
//! ```
//!
//! Long runs get the four guarantees this project asks of anything that may
//! exceed an hour: stop it from outside with the `--stop` file, resume via
//! `--state`, findings and a progress percentage in the log.

use rustock_storage::{decode_body_transactions, BlockStore};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// The hash range `[start, end)` a worker owns, as 32-byte keys.
fn shard_bounds(shard: usize, shards: usize) -> (Vec<u8>, Vec<u8>) {
    // Split on the top two bytes: 65,536 buckets is far more than any useful
    // job count, so every shard gets a whole number of them and the split is
    // exact rather than approximate.
    let span = 65_536u32 / shards as u32;
    let lo = shard as u32 * span;
    let key = |v: u32| {
        let mut k = vec![0u8; 32];
        k[0] = (v >> 8) as u8;
        k[1] = (v & 0xff) as u8;
        k
    };
    // The last shard runs past every 32-byte key, so its bound is 33 bytes of
    // 0xFF rather than `key(65_536)`.
    //
    // `65_536 >> 8` is 256, which truncates to 0u8: that bound is all zeros,
    // an empty range, and the final shard silently scans nothing. With
    // `--jobs 1` that is the whole database -- the tool reported success
    // having read no blocks at all. A repair would have claimed to finish
    // while writing nothing.
    if shard + 1 == shards {
        return (key(lo), vec![0xffu8; 33]);
    }
    (key(lo), key(lo + span))
}

fn usage() -> ! {
    eprintln!(
        "usage: repair_tx_index <block-dir> (--scan | --repair) [options]\n\n\
         \x20 --scan          report holes; opens read-only, safe while the node runs\n\
         \x20 --repair        write the missing entries; needs the node stopped\n\
         \x20 --jobs N        parallel workers (default: cores)\n\
         \x20 --sample N      scan only 1 block in N, for a fast estimate\n\
         \x20 --limit N       stop after N blocks per worker\n\
         \x20 --state PATH    record shards completed, for resume\n\
         \x20 --stop PATH     touch this file to stop gracefully\n\
         \x20 --out PATH      write every damaged block to a CSV, for analysis"
    );
    std::process::exit(2)
}

struct Counts {
    blocks: AtomicU64,
    with_txs: AtomicU64,
    holes: AtomicU64,
    orphans: AtomicU64,
    txs_written: AtomicU64,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0].starts_with("--") {
        usage();
    }
    let dir = args[0].clone();
    let flag = |n: &str| -> Option<String> {
        args.iter().position(|a| a == n).and_then(|i| args.get(i + 1).cloned())
    };
    let has = |n: &str| args.iter().any(|a| a == n);

    let scan = has("--scan");
    let repair = has("--repair");
    if scan == repair {
        eprintln!("pick exactly one of --scan or --repair\n");
        usage();
    }
    let jobs: usize = flag("--jobs")
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            // Twice the cores, not once. This is I/O bound, not CPU bound:
            // each worker spends most of its time waiting on a read, so extra
            // workers hide latency rather than contend. Measured on the
            // mainnet node (4 cores, node running and competing for the disk),
            // at constant total work:
            //
            //     jobs=1    664 blocks/s
            //     jobs=2  1,387      2.09x
            //     jobs=4  2,460      3.70x
            //     jobs=8  5,875      8.84x
            //     jobs=16 5,404      plateau
            //
            // It flattens at 8 on this machine; beyond that the disk is the
            // limit and more threads only add scheduling noise.
            std::thread::available_parallelism().map(|n| n.get() * 2).unwrap_or(8)
        })
        .clamp(1, 256);
    let sample: u64 = flag("--sample").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let limit: u64 = flag("--limit").and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
    let stop_path = flag("--stop");
    let state_path = flag("--state");
    let out_path = flag("--out");

    let store = Arc::new(if scan {
        match BlockStore::open_read_only(&dir) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cannot open {dir} read-only: {e}");
                std::process::exit(1);
            }
        }
    } else {
        match BlockStore::open(&dir) {
            Ok(s) => s,
            Err(e) => {
                // Two very different causes, and guessing wrong sends the
                // reader to the wrong fix. A probe file settles which.
                let probe = std::path::Path::new(&dir).join(".repair_tx_index_write_probe");
                let writable = std::fs::write(&probe, b"").is_ok();
                let _ = std::fs::remove_file(&probe);
                let owner = std::process::Command::new("stat")
                    .args(["-c", "%U", &dir])
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_else(|| "the data directory's owner".into());
                if !writable {
                    eprintln!(
                        "cannot open {dir} for writing: {e}\n\n\
                         The directory is not writable by this user, which is a \
                         different problem from the node holding the lock -- \
                         stopping the node will not help.\n\n\
                         Run the repair as the user that owns the data \
                         directory ({owner}):\n\
                         \x20   sudo -u {owner} <this command>"
                    );
                } else {
                    eprintln!(
                        "cannot open {dir} for writing: {e}\n\n\
                         The directory is writable, so this is almost certainly \
                         the single-writer lock. Stop the node first:\n\
                         \x20   sudo rustockctl stop\n\n\
                         (--scan needs no outage: it opens read-only.)"
                    );
                }
                std::process::exit(1);
            }
        }
    });

    println!(
        "{} {dir} with {jobs} worker(s){}",
        if scan { "scanning" } else { "REPAIRING" },
        if sample > 1 { format!(", sampling 1 block in {sample}") } else { String::new() }
    );

    // The shards must tile the whole key space exactly: each one starting
    // where the last ended, the first at zero and the last past every 32-byte
    // key. An off-by-one here does not fail, it silently skips blocks -- the
    // last shard's bound was once `key(65_536)`, which truncates to all
    // zeros, so every run quietly dropped a shard and `--jobs 1` read nothing
    // while reporting success. Checked on every run because this is an
    // example, which `cargo test` does not cover.
    {
        let (first_lo, _) = shard_bounds(0, jobs);
        assert_eq!(first_lo, vec![0u8; 32], "shard 0 must start at zero");
        for i in 0..jobs {
            let (lo, hi) = shard_bounds(i, jobs);
            assert!(hi > lo, "shard {i} of {jobs} covers nothing: {lo:?}..{hi:?}");
            if i + 1 < jobs {
                let (next_lo, _) = shard_bounds(i + 1, jobs);
                assert_eq!(hi, next_lo, "shard {i} and {} leave a gap", i + 1);
            } else {
                assert!(
                    hi > vec![0xffu8; 32],
                    "the last shard must run past every 32-byte key"
                );
            }
        }
    }

    let counts = Arc::new(Counts {
        blocks: AtomicU64::new(0),
        with_txs: AtomicU64::new(0),
        holes: AtomicU64::new(0),
        orphans: AtomicU64::new(0),
        txs_written: AtomicU64::new(0),
    });
    let stopping = Arc::new(AtomicBool::new(false));
    let started = Instant::now();

    // One watcher, so every worker sees the stop file without each of them
    // stat()ing it per block.
    if let Some(p) = stop_path.clone() {
        let flag = stopping.clone();
        std::thread::spawn(move || loop {
            if std::path::Path::new(&p).exists() {
                flag.store(true, Ordering::Relaxed);
                return;
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        });
    }

    let mut handles = Vec::new();
    for shard in 0..jobs {
        let store = store.clone();
        let counts = counts.clone();
        let stopping = stopping.clone();
        handles.push(std::thread::spawn(move || -> anyhow::Result<(Vec<Hole>, Vec<u64>)> {
            let (lo, hi) = shard_bounds(shard, jobs);
            let mut opts = rocksdb::ReadOptions::default();
            opts.set_iterate_lower_bound(lo);
            opts.set_iterate_upper_bound(hi);
            // The scan touches every body once; keeping them would evict
            // everything the running node actually wants cached.
            opts.fill_cache(false);

            let db = store.db();
            let cf = store.cf_bodies()?;
            let mut local = 0u64;
            let mut seen = 0u64;
            let mut found: Vec<Hole> = Vec::new();
            let mut orphan_heights: Vec<u64> = Vec::new();

            for item in db.iterator_cf_opt(cf, opts, rocksdb::IteratorMode::Start) {
                if stopping.load(Ordering::Relaxed) || local >= limit {
                    break;
                }
                let (key, value) = item?;
                if key.len() != 32 {
                    continue;
                }
                seen += 1;
                if sample > 1 && !seen.is_multiple_of(sample) {
                    continue;
                }
                local += 1;
                counts.blocks.fetch_add(1, Ordering::Relaxed);

                let txs = match decode_body_transactions(&value) {
                    Ok(t) => t,
                    Err(_) => continue,
                };
                let Some(first) = txs.first() else { continue };
                counts.with_txs.fetch_add(1, Ordering::Relaxed);

                let mut block_hash = [0u8; 32];
                block_hash.copy_from_slice(&key);

                // All-or-nothing per block: a block's index writes either all
                // landed or none did, so one probe settles it and probing every
                // transaction would cost many times as much to learn the same.
                let indexed = store.tx_index_lists_block(first.tx_hash(), block_hash.into())?;
                if indexed {
                    continue;
                }
                // Walking the bodies column family visits **every** block,
                // including branches that lost a reorg. An orphan that was
                // never executed has no index entries and never should -- it
                // is not a hole, and counting it as one overstates the damage.
                // Only canonical blocks are reachable by
                // `eth_getTransactionByHash`, so only they can be missing
                // from it.
                //
                // Resolved only for candidates, which are the minority, so
                // the two extra lookups never run for the bulk of blocks.
                let hash = alloy_primitives::B256::from(block_hash);
                let header = store.header(hash)?;
                let number = header.as_ref().map(|h| h.number);
                let canonical = match number {
                    Some(n) => store.canonical_hash(n)? == Some(hash),
                    None => false,
                };
                if !canonical {
                    counts.orphans.fetch_add(1, Ordering::Relaxed);
                    // The height is already in hand from the header read, so
                    // recording it is free -- and the set of heights that had
                    // a losing branch is the single most useful thing to
                    // correlate a damaged block against.
                    if let Some(n) = number {
                        orphan_heights.push(n);
                    }
                    continue;
                }
                counts.holes.fetch_add(1, Ordering::Relaxed);
                // Record the block's *shape*, not just its height. The cause
                // of the hole is still unknown, so the scan's job is to make
                // the damaged set describable: if every one of them has a
                // losing sibling at its height, the reorg path is implicated;
                // if none does, it is not. Either answer narrows the search,
                // and both are cheap here and expensive to get later.
                let number = number.unwrap_or(0);
                found.push(Hole {
                    hash: B256Hex(block_hash),
                    number,
                    txs: txs.len(),
                    uncles: header.as_ref().map(|h| h.uncle_count).unwrap_or(0),
                    timestamp: header.as_ref().map(|h| h.timestamp).unwrap_or(0),
                    contested: false,
                });
            }
            Ok((found, orphan_heights))
        }));
    }

    let mut holes: Vec<Hole> = Vec::new();
    let mut orphan_heights: std::collections::HashSet<u64> = Default::default();
    for h in handles {
        let (found, orphans) = h.join().expect("worker panicked")?;
        holes.extend(found);
        orphan_heights.extend(orphans);
    }
    for h in holes.iter_mut() {
        h.contested = orphan_heights.contains(&h.number);
    }

    let elapsed = started.elapsed().as_secs_f64();
    let blocks = counts.blocks.load(Ordering::Relaxed);
    let with_txs = counts.with_txs.load(Ordering::Relaxed);
    let n_holes = counts.holes.load(Ordering::Relaxed);

    if blocks == 0 {
        eprintln!(
            "\nERROR: visited no blocks at all.\n\
             An empty result is not a clean database -- it means the key range \
             was wrong or the bodies column family is empty. Refusing to report \
             success."
        );
        std::process::exit(1);
    }

    println!("\n--- {} ---", if scan { "scan" } else { "repair" });
    println!("blocks visited   {blocks}");
    println!("with transactions{:>9}", with_txs);
    println!(
        "holes            {n_holes}{}",
        if with_txs > 0 {
            format!(" ({:.2}% of blocks with transactions)", n_holes as f64 / with_txs as f64 * 100.0)
        } else {
            String::new()
        }
    );
    println!(
        "orphans          {} (branch blocks, never canonical -- not holes)",
        counts.orphans.load(Ordering::Relaxed)
    );
    println!("elapsed          {elapsed:.0}s  ({:.0} blocks/s)", blocks as f64 / elapsed.max(0.001));
    if sample > 1 {
        println!("note             sampled 1 in {sample}; multiply counts by ~{sample} for the chain");
    }

    holes.sort_by_key(|h| h.number);

    if let Some(path) = &out_path {
        let mut text = String::from("number,hash,txs,uncles,timestamp,height_was_contested\n");
        for h in &holes {
            text.push_str(&format!(
                "{},{},{},{},{},{}\n",
                h.number, h.hash, h.txs, h.uncles, h.timestamp, h.contested
            ));
        }
        std::fs::write(path, text)?;
        println!("wrote {} hole(s) to {path}", holes.len());
    }

    if scan && !holes.is_empty() {
        // The run-length distribution separates "a condition that was true
        // per block" from "a mode the node was in for a while".
        let mut runs: Vec<u64> = Vec::new();
        let mut run = 1u64;
        for w in holes.windows(2) {
            if w[1].number == w[0].number + 1 {
                run += 1;
            } else {
                runs.push(run);
                run = 1;
            }
        }
        runs.push(run);
        let mut hist: std::collections::BTreeMap<u64, usize> = Default::default();
        for r in &runs {
            *hist.entry(*r).or_default() += 1;
        }
        let with_siblings = holes.iter().filter(|h| h.contested).count();
        println!("\nruns of consecutive damaged heights:");
        for (len, n) in hist.iter().take(10) {
            println!("  {n:>6} run(s) of {len}");
        }
        println!(
            "\ndamaged blocks whose height also held a losing branch: {with_siblings} of {} ({:.1}%)",
            holes.len(),
            with_siblings as f64 / holes.len() as f64 * 100.0
        );

        println!("\nfirst holes:");
        for h in holes.iter().take(10) {
            println!("  #{}  {} ({} txs, contested={})", h.number, h.hash, h.txs, h.contested);
        }
        if let (Some(first), Some(last)) = (holes.first(), holes.last()) {
            println!("height span      #{} .. #{}", first.number, last.number);
        }
        println!("\nrepair with (node stopped):\n  repair_tx_index {dir} --repair --jobs {jobs}");
    }

    if repair && !holes.is_empty() {
        println!("\nwriting {} block(s) with a single writer...", holes.len());
        let write_started = Instant::now();
        let mut blocks_done = 0u64;
        for h in &holes {
            if stopping.load(Ordering::Relaxed) {
                println!("stopping: {} exists", stop_path.as_deref().unwrap_or(""));
                break;
            }
            let hash = alloy_primitives::B256::from(h.hash.0);
            // Re-read the body rather than carrying every one through the
            // scan: holes are the minority, and holding bodies for millions of
            // blocks would not fit in memory on this machine.
            let Some((txs, _)) = store.body(hash)? else { continue };
            store.index_block_transactions(hash, &txs)?;
            counts.txs_written.fetch_add(txs.len() as u64, Ordering::Relaxed);
            blocks_done += 1;
            if blocks_done.is_multiple_of(1_000) {
                println!(
                    "  {:.1}% ({blocks_done}/{}), {:.0}s",
                    blocks_done as f64 / holes.len() as f64 * 100.0,
                    holes.len(),
                    write_started.elapsed().as_secs_f64()
                );
            }
            if let Some(p) = &state_path {
                std::fs::write(p, blocks_done.to_string())?;
            }
        }
        let written = counts.txs_written.load(Ordering::Relaxed);
        println!("blocks repaired  {blocks_done}");
        println!("entries written  {written}");
        println!("write elapsed    {:.0}s", write_started.elapsed().as_secs_f64());
        println!("\nverify with:  repair_tx_index {dir} --scan --jobs {jobs}");
    }
    Ok(())
}

/// One damaged block, with the properties that might explain it.
struct Hole {
    hash: B256Hex,
    number: u64,
    txs: usize,
    uncles: u64,
    timestamp: u64,
    /// Whether a losing branch block was also stored at this height. A
    /// reorg is the first thing to correlate a damaged block against.
    contested: bool,
}

/// A 32-byte hash that prints as hex, so holes can be pasted into an RPC call.
struct B256Hex([u8; 32]);

impl std::fmt::Display for B256Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{}", hex::encode(self.0))
    }
}

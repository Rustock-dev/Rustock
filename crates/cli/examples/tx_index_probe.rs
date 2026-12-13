//! Look at the transaction index itself, to tell apart "never written" from
//! "written and then rejected".
//!
//! A damaged block can have reached its state two ways, and they point at
//! different code:
//!
//! * **never written** -- the index write never ran for that block, so its
//!   transactions have no key at all;
//! * **written and refused** -- a key exists but `put_tx_index` could not
//!   extend it. `tx_index_bytes` returns an error for a value that is empty or
//!   whose length is not a multiple of `TX_INDEX_ENTRY` (36 bytes: 32 of
//!   block hash, 4 of index). One such entry fails the whole block's indexing,
//!   because `index_block_transactions` stops at the first error -- which
//!   would explain the all-or-nothing-per-block shape exactly.
//!
//! So this reports the length distribution of every value in the column
//! family, and for a sample of damaged blocks whether their transactions have
//! an entry and what it points at.
//!
//! Read-only. Usage: `tx_index_probe <block-dir> [holes.csv] [sample]`

use rustock_storage::BlockStore;
use std::collections::BTreeMap;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: tx_index_probe <block-dir> [holes.csv] [sample]");
        std::process::exit(2);
    }
    let store = BlockStore::open_read_only(&args[0])?;

    // 1. Is any stored value the wrong shape?
    let db = store.db();
    let cf = store.cf_tx_index()?;
    let mut opts = rocksdb::ReadOptions::default();
    opts.fill_cache(false);
    let mut lengths: BTreeMap<usize, u64> = BTreeMap::new();
    let mut total = 0u64;
    for item in db.iterator_cf_opt(cf, opts, rocksdb::IteratorMode::Start) {
        let (_, v) = item?;
        *lengths.entry(v.len()).or_default() += 1;
        total += 1;
        if total >= 40_000_000 {
            break;
        }
    }
    println!("tx_index values: {total}");
    println!("length distribution (36 = one entry, 72 = two, ...):");
    let mut malformed = 0u64;
    for (len, n) in &lengths {
        let ok = *len > 0 && len % 36 == 0;
        if !ok {
            malformed += n;
        }
        if lengths.len() <= 12 || !ok || *len <= 108 {
            println!("  {len:>5} bytes  {n:>12}{}", if ok { "" } else { "   <-- MALFORMED" });
        }
    }
    println!(
        "malformed values: {malformed}  ({})",
        if malformed == 0 {
            "none -- 'written and refused' is ruled out"
        } else {
            "these fail index_block_transactions for the whole block"
        }
    );

    // 2. For damaged blocks, do their transactions have an entry at all?
    let Some(csv) = args.get(1) else { return Ok(()) };
    let sample: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(200);
    let text = std::fs::read_to_string(csv)?;
    let mut lines = text.lines();
    lines.next();
    let numbers: Vec<u64> = lines
        .filter_map(|l| l.split(',').next().and_then(|s| s.parse().ok()))
        .collect();
    let step = (numbers.len() / sample.max(1)).max(1);

    let (mut no_key, mut other_block, mut checked) = (0u64, 0u64, 0u64);
    let (mut with_receipts, mut without_receipts, mut blocks) = (0u64, 0u64, 0u64);
    let (mut same_height, mut other_height, mut unknown_block) = (0u64, 0u64, 0u64);
    for number in numbers.iter().step_by(step).take(sample) {
        let Some(hash) = store.canonical_hash(*number)? else { continue };
        let Some((txs, _)) = store.body(hash)? else { continue };
        blocks += 1;
        // Does the canonical block have receipts? `commit_by_hash` writes
        // receipts and then the index in one function, so receipts present
        // with the index absent would mean it ran half way -- which it cannot.
        // Receipts absent means it never ran for this block at all.
        if store.receipts(hash)?.is_some() {
            with_receipts += 1;
        } else {
            without_receipts += 1;
        }
        for tx in &txs {
            checked += 1;
            match store.tx_location(tx.tx_hash())? {
                None => no_key += 1,
                Some((b, _)) if b != hash => {
                    other_block += 1;
                    // Where does the entry point? A sibling at the same
                    // height is reorg displacement; anywhere else is not.
                    match store.header(b)? {
                        Some(h) if h.number == *number => same_height += 1,
                        Some(_) => other_height += 1,
                        None => unknown_block += 1,
                    }
                }
                Some(_) => {}
            }
        }
    }
    println!("\ncanonical blocks sampled: {blocks}");
    println!("  with receipts    {with_receipts}");
    println!("  without receipts {without_receipts}");
    println!("\nwhere the existing entry points:");
    println!("  a sibling at the same height {same_height}");
    println!("  a block at another height    {other_height}");
    println!("  a block with no header       {unknown_block}");
    println!("\ntransactions of damaged blocks ({checked} checked):");
    println!("  no index entry at all        {no_key}");
    println!("  entry naming a *different* block {other_block}");
    println!(
        "\n{}",
        if other_block == 0 {
            "Every one is simply absent: the write never ran for these blocks."
        } else {
            "Some transactions are indexed under another block -- reorg displacement."
        }
    );
    Ok(())
}

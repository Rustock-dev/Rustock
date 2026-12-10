//! Build a single segment over an explicit block range.
//!
//! The continuous builder cuts ranges by bytes written, which is right for
//! producing a set and wrong for answering a question about particular blocks.
//! This builds exactly the range it is given, so a range known to exercise a
//! particular read can be rebuilt and handed to another client.
//!
//! That is the only test that shows a read-set fix works. A count taken from
//! this client cannot: the reads that were missing are reads the *reference*
//! issues, and nothing measured here can see them. Rebuilding a range and
//! replaying it with the reference, no fallback, can.
//!
//! Usage: build_one_range <block-dir> <trie-dir> <out-root> <start> <end>

use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::processor::BlockProcessor;
use rustock_execution::segment_build::{build_range, BuildConfig};
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::TrieStore;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 {
        anyhow::bail!("usage: build_one_range <block-dir> <trie-dir> <out-root> <start> <end>");
    }
    let (block_dir, trie_dir, out_root) = (a[1].clone(), a[2].clone(), a[3].clone());
    let start: u64 = a[4].parse()?;
    let end: u64 = a[5].parse()?;

    let blocks = Arc::new(BlockStore::open_read_only(&block_dir)?);
    let trie: Arc<dyn TrieStore> = Arc::new(RocksDbTrieStore::open_read_only(&trie_dir)?);
    let processor = BlockProcessor::new(RskHardforkConfig::mainnet(), blocks.clone());
    let config = BuildConfig {
        out_root: std::path::PathBuf::from(&out_root),
        seal_bytes: 8 * 1024 * 1024,
        tables: 2,
    };

    let t = std::time::Instant::now();
    let outcome = build_range(blocks, trie, &processor, &config, start, end, &|| false)?
        .ok_or_else(|| anyhow::anyhow!("the build produced no segment"))?;

    println!(
        "built {} : {} blocks, {} verified, in {:.1}s",
        outcome.name,
        outcome.blocks,
        outcome.verified,
        t.elapsed().as_secs_f64()
    );
    if outcome.verified != outcome.blocks {
        anyhow::bail!(
            "{} of {} blocks were verified -- an unverified block in a segment is state \
             nothing has checked",
            outcome.verified,
            outcome.blocks
        );
    }
    println!("segment at {}/{}", out_root, outcome.name);
    Ok(())
}

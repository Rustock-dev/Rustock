//! Fill the holes in segbuild segments by re-executing the blocks that
//! exposed them, writing every node the segment could not serve.
//!
//! A segment holds the trie nodes its *build* touched, not the whole state at
//! its heights, so newer code that reads state the builder never read gets
//! `None` where the chain has a value. That is unsound and silently so: it
//! produced a false consensus-divergence report against #374
//! (`docs/trie-segments-design.md` 6.9d, issues #397/#398).
//!
//! Why re-execute rather than copy the recorded keys. Nodes are
//! content-addressed, so the gap list could in principle be copied straight
//! across -- but a recorded list is capped and therefore partial, and
//! inserting a node whose children are still missing only moves the failure
//! one level down. Re-execution discovers exactly the nodes the walk needs,
//! transitively and in dependency order.
//!
//! Operates on a WRITABLE COPY. The sealed segments are a 135 GB asset built
//! over days; repairing a copy means a mistake costs a re-copy, and leaves the
//! originals sealed until someone has read the diff.
//!
//! Usage:
//!   repair_segments <block-dir> <segments-rw-root> <fallback-trie> <gap-file> [--verify-only]
//!
//! `<gap-file>` is the `block<TAB>segment<TAB>key` file the full re-execution
//! writes; only its block and segment columns are used, so a capped file is
//! still a complete work list as long as every affected block appears once.
use anyhow::Context;
use rustock_core::Block;
use rustock_execution::{BlockProcessor, RskHardforkConfig};
use rustock_storage::{BlockStore, RocksDbTrieStore, RskjTrieStore};
use rustock_trie::{TrieNode, TrieStore};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::sync::Arc;

/// The Bridge's address, whose storage holds the federation cells.
const BRIDGE: [u8; 20] = [0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,6];

/// The federation format cells rustock derived instead of reading, before the
/// fix in `active_federation_stored_format`. A repaired node whose walk was
/// for one of these is explained.
const FORMAT_CELLS: &[&str] = &[
    "newFederationFormatVersion",
    "oldFederationFormatVersion",
    "pendingFederationFormatVersion",
    "proposedFederationFormatVersion",
];

/// Why a node had to be filled, or that nothing explains it.
#[derive(Debug, PartialEq)]
enum Why {
    /// BR-120: a Bridge federation format cell the build never read.
    FederationFormatCell,
    /// EVM-043: an account's storage-prefix node, which rskj reads to answer
    /// `isContract` and the build read only on the legacy EXTCODEHASH arm.
    StoragePrefixNode,
    /// Neither. A third flaw, or a damaged segment.
    Unexplained,
}

/// Attributes a fill to one of the two known read-set flaws, by the shape of
/// the key being walked when the node was missing.
///
/// This is the run's tripwire. The premise of repairing rather than rebuilding
/// is that every node the segments lack is lacked for a reason we have found
/// and fixed; a fill that matches neither shape falsifies that premise, and
/// the right response is to stop and look rather than to write it and carry
/// on. Filling an unexplained node would hide the third flaw inside a repaired
/// artifact, which is the one outcome worse than an unrepaired one.
///
/// Key shapes are BP-051's: an account key is `0x00 ‖ KEC(addr)[0..10] ‖ addr`
/// (31 octets for a 20-octet address), its storage prefix that with `0x00`
/// appended, and a storage cell that with the secure prefix and trimmed slot
/// of the cell's name.
fn classify(key: &[u8]) -> Why {
    // An account's storage-prefix node: account key plus the prefix octet.
    if key.len() == 32 && key[0] == 0x00 && key[31] == 0x00 {
        return Why::StoragePrefixNode;
    }

    // A Bridge storage cell named by one of the format cells. The cell name
    // is carried in the clear at the end of the key, after its secure prefix.
    let bridge_account = key.len() > 31 && key[0] == 0x00 && key[11..31] == BRIDGE;
    if bridge_account {
        for name in FORMAT_CELLS {
            if key.ends_with(name.as_bytes()) {
                return Why::FederationFormatCell;
            }
        }
    }

    Why::Unexplained
}

/// Reads the segment, falls back to the complete trie, and writes what it had
/// to fall back for straight into the segment.
///
/// `put` deliberately discards: execution's own new nodes are not part of the
/// segment's job here, and persisting them would grow it with state no build
/// ever captured. Only the explicit repair write happens.
struct RepairStore {
    segment: RocksDbTrieStore,
    /// Shared across every segment, and opened once.
    ///
    /// The archival trie is 131 GB and read-only, and opening it costs 15-21
    /// seconds. Opening it inside the per-segment loop spent about twenty
    /// minutes of a thirty-minute run reopening the same database 77 times.
    full: Arc<dyn TrieStore>,
    inserted: AtomicU64,
    served: AtomicU64,
    /// Fills attributed to each known flaw, and the first one attributed to
    /// neither.
    format_cells: AtomicU64,
    storage_prefixes: AtomicU64,
    unexplained: Mutex<Vec<String>>,
}

impl RepairStore {
    /// Whether anything has been filled that neither known flaw explains.
    fn is_unexplained(&self) -> bool {
        !self.unexplained.lock().unwrap().is_empty()
    }

    fn unexplained_report(&self) -> Vec<String> {
        self.unexplained.lock().unwrap().clone()
    }
}

impl TrieStore for RepairStore {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(v) = self.segment.get(key) {
            self.served.fetch_add(1, Ordering::Relaxed);
            return Some(v);
        }
        let v = self.full.get(key)?;

        // Attribute before writing. `key` here is the node's hash; the trie
        // key being walked when it was missed is what names the gap, and the
        // read context carries it up from `RskDatabase::trie_get`.
        let walked = rustock_trie::read_context::current_key();
        match walked.as_deref().map(classify) {
            Some(Why::FederationFormatCell) => {
                self.format_cells.fetch_add(1, Ordering::Relaxed);
            }
            Some(Why::StoragePrefixNode) => {
                self.storage_prefixes.fetch_add(1, Ordering::Relaxed);
            }
            other => {
                let shape = match walked {
                    Some(k) => format!("key={}", alloy_primitives::hex::encode(&k)),
                    None => "no key context -- fetched outside a keyed walk, such as a \
                             state root load"
                        .to_string(),
                };
                let mut seen = self.unexplained.lock().unwrap();
                if seen.len() < 32 {
                    seen.push(format!(
                        "node={} {shape} ({:?})",
                        alloy_primitives::hex::encode(key),
                        other.unwrap_or(Why::Unexplained)
                    ));
                }
            }
        }

        self.segment.put(key, &v);
        self.inserted.fetch_add(1, Ordering::Relaxed);
        Some(v)
    }
    fn put(&self, _key: &[u8], _value: &[u8]) {}
    fn flush(&self) {
        self.segment.flush();
    }
}

/// Segment-only, for the verification pass: a miss must be visible, not
/// papered over, so this returns `None` and the replay fails loudly.
struct SegmentOnly {
    segment: RocksDbTrieStore,
    misses: AtomicU64,
}

impl TrieStore for SegmentOnly {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let v = self.segment.get(key);
        if v.is_none() {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        v
    }
    fn put(&self, _key: &[u8], _value: &[u8]) {}
    fn flush(&self) {}
}

/// Below RSKIP126 a header carries the **Orchid** hash of its state while the
/// trie is keyed by the unitrie hash of the same state, and rskj keeps the
/// mapping in its `stateRoots` database (`StateRootHandler.translate`). A
/// client that looks a header's root up directly finds nothing at those
/// heights -- not because the state is missing, but because that is not what
/// the store is keyed by.
///
/// Translation belongs here, at the one place a root enters, rather than
/// inside a store: every hash below the root is an ordinary unitrie hash
/// carried in a node's own encoding, and a store that second-guessed those
/// would be translating hashes that need no translation.
fn translate(roots: &Option<RskjTrieStore>, header_root: &[u8]) -> Vec<u8> {
    roots
        .as_ref()
        .and_then(|r| r.get(header_root))
        .unwrap_or_else(|| header_root.to_vec())
}

fn exec_block(
    store: &Arc<BlockStore>,
    trie: Arc<dyn TrieStore>,
    number: u64,
    roots: &Option<RskjTrieStore>,
) -> anyhow::Result<bool> {
    let parent_hash = store
        .canonical_hash(number - 1)?
        .context("no canonical hash for parent")?;
    let parent = store.header(parent_hash)?.context("no parent header")?;
    let parent_root = translate(roots, parent.state_root.as_slice());
    let root_data = trie
        .get(&parent_root)
        .with_context(|| format!("no pre-state for #{}", number - 1))?;
    let root = TrieNode::from_message(&root_data, trie.as_ref());

    let hash = store.canonical_hash(number)?.context("no canonical hash")?;
    let header = store.header(hash)?.context("no header")?;
    let (transactions, ommers) = store.body(hash)?.context("no body")?;
    // Compared against the translated root for the same reason: what this
    // client computes is a unitrie hash, and below RSKIP126 the header's is
    // not one. Comparing the two directly would report every pre-activation
    // block as a mismatch.
    let expected = translate(roots, header.state_root.as_slice());
    let block = Block { header, transactions, ommers };
    let processor = BlockProcessor::new(RskHardforkConfig::mainnet(), store.clone());
    let p = processor.execute_block(&block, &root, trie.clone())?;
    Ok(p.state_root_hash.as_slice() == expected.as_slice())
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 5 {
        eprintln!(
            "usage: repair_segments <block-dir> <segments-rw-root> <fallback-trie> <gap-file> [--verify-only]"
        );
        std::process::exit(2);
    }
    let (block_dir, seg_root, full_dir, gap_file) =
        (a[1].clone(), a[2].clone(), a[3].clone(), a[4].clone());
    let verify_only = a.iter().any(|x| x == "--verify-only");

    rustock_execution::supply::set_per_transaction(false);
    rustock_execution::supply::set_per_block(false);

    // segment -> the blocks that needed a fallback in it
    let mut work: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for line in std::fs::read_to_string(&gap_file)?.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut f = line.split('\t');
        let (Some(b), Some(seg)) = (f.next(), f.next()) else { continue };
        if let Ok(n) = b.trim().parse::<u64>() {
            work.entry(seg.trim().to_string()).or_default().insert(n);
        }
    }
    let blocks: usize = work.values().map(|s| s.len()).sum();
    println!("work: {} segments, {blocks} blocks", work.len());

    let store = Arc::new(BlockStore::open_read_only(&block_dir)?);
    // Opened once, before the loop: see `RepairStore::full`. Skipped entirely
    // under --verify-only, which never reads it.
    // An rskj database rather than one of this project's: a different column
    // family, and -- with --rskj-state-roots -- a header root that has to be
    // translated before anything can be looked up. Both are properties of the
    // database being read, not of the repair.
    let rskj = std::env::args().any(|a| a == "--rskj");
    let state_roots: Option<RskjTrieStore> = std::env::args()
        .position(|a| a == "--rskj-state-roots")
        .and_then(|i| std::env::args().nth(i + 1))
        .map(|dir| RskjTrieStore::open_read_only(dir))
        .transpose()?;
    if state_roots.is_some() {
        println!("translating header state roots through rskj's stateRoots database");
    }

    let full: Arc<dyn TrieStore> = {
        let t = std::time::Instant::now();
        let f: Arc<dyn TrieStore> = if rskj {
            Arc::new(RskjTrieStore::open_read_only(&full_dir)?)
        } else {
            Arc::new(RocksDbTrieStore::open_read_only(&full_dir)?)
        };
        if !verify_only {
            println!("fallback trie opened in {:.1}s (once, shared by every segment)", t.elapsed().as_secs_f64());
        }
        f
    };
    let mut total_inserted = 0u64;
    let mut failures = 0usize;

    for (seg, nums) in &work {
        let dir = format!("{seg_root}/{seg}/sealed");
        if !std::path::Path::new(&dir).join("CURRENT").exists() {
            println!("  {seg}: MISSING at {dir} -- skipped");
            failures += 1;
            continue;
        }

        if !verify_only {
            let rs = Arc::new(RepairStore {
                segment: RocksDbTrieStore::open(&dir)?,
                full: Arc::clone(&full),
                inserted: AtomicU64::new(0),
                served: AtomicU64::new(0),
                format_cells: AtomicU64::new(0),
                storage_prefixes: AtomicU64::new(0),
                unexplained: Mutex::new(Vec::new()),
            });
            let trie: Arc<dyn TrieStore> = rs.clone();
            let mut ok = true;
            for n in nums {
                match exec_block(&store, trie.clone(), *n, &state_roots) {
                    Ok(true) => {}
                    Ok(false) => {
                        println!("  {seg} #{n}: STATE ROOT MISMATCH even with the fallback");
                        ok = false;
                    }
                    Err(e) => {
                        println!("  {seg} #{n}: {e:#}");
                        ok = false;
                    }
                }
            }
            trie.flush();
            let ins = rs.inserted.load(Ordering::Relaxed);
            total_inserted += ins;
            println!(
                "  {seg}: {} block(s), {ins} nodes inserted ({} federation format cells, \
                 {} storage-prefix nodes), {} served by the segment{}",
                nums.len(),
                rs.format_cells.load(Ordering::Relaxed),
                rs.storage_prefixes.load(Ordering::Relaxed),
                rs.served.load(Ordering::Relaxed),
                if ok { "" } else { "  [EXECUTION PROBLEM]" }
            );
            if !ok {
                failures += 1;
            }

            // The tripwire. Repairing rather than rebuilding assumes every
            // gap has a cause we have found; a fill that matches neither known
            // shape says that assumption is wrong, and carrying on would seal
            // a third flaw inside a repaired artifact. Stop while the evidence
            // is still on the screen.
            if rs.is_unexplained() {
                println!();
                println!("STOPPING: {seg} needed node(s) that neither known flaw explains.");
                println!("  Known shapes: a Bridge *FederationFormatVersion cell (BR-120), or an");
                println!("  account's storage-prefix node (EVM-043). These are neither:");
                for line in rs.unexplained_report() {
                    println!("    {line}");
                }
                println!();
                println!("  {total_inserted} node(s) were inserted before this point. The segment");
                println!("  set being written is a copy, so the originals are untouched and this");
                println!("  run can be discarded once the cause is understood.");
                anyhow::bail!("unexplained repair in {seg}");
            }
        }

        // Verification: segment only, no fallback. Every root must match and
        // nothing may miss -- that is the whole point of the repair.
        let so = Arc::new(SegmentOnly {
            segment: RocksDbTrieStore::open_read_only(&dir)?,
            misses: AtomicU64::new(0),
        });
        let trie: Arc<dyn TrieStore> = so.clone();
        let mut verified = true;
        for n in nums {
            match exec_block(&store, trie.clone(), *n, &state_roots) {
                Ok(true) => {}
                Ok(false) => {
                    println!("  {seg} #{n}: VERIFY FAILED (root differs, segment only)");
                    verified = false;
                }
                Err(e) => {
                    println!("  {seg} #{n}: VERIFY FAILED ({e:#})");
                    verified = false;
                }
            }
        }
        let misses = so.misses.load(Ordering::Relaxed);
        println!(
            "  {seg}: verify {} ({misses} reads still missing)",
            if verified && misses == 0 { "OK" } else { "FAILED" }
        );
        if !verified {
            failures += 1;
        }
    }

    println!("\n{total_inserted} nodes inserted across {} segments", work.len());
    if failures > 0 {
        println!("{failures} segment(s) did not come clean -- do NOT swap these in");
        std::process::exit(1);
    }
    println!("all repaired segments verify with no fallback: safe to swap in");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::{Address, B256};
    use rustock_execution::bridge::storage::bridge_storage_key;
    use rustock_trie::{account_key, code_key, storage_key, storage_prefix_key};

    fn bridge_cell(name: &str) -> Vec<u8> {
        storage_key(
            &Address::from(BRIDGE),
            &B256::from(bridge_storage_key(name).to_be_bytes::<32>()),
        )
    }

    /// The two shapes the run expects, which it must let through.
    #[test]
    fn the_two_known_flaws_are_recognised() {
        let contract = Address::repeat_byte(0x11);
        assert_eq!(classify(&storage_prefix_key(&contract)), Why::StoragePrefixNode);

        for name in FORMAT_CELLS {
            assert_eq!(
                classify(&bridge_cell(name)),
                Why::FederationFormatCell,
                "{name} is one of the cells the build derived instead of reading"
            );
        }
    }

    /// And everything else, which must stop the run. A gate that lets an
    /// unknown shape through is worse than no gate: it seals a third flaw
    /// inside an artifact that now looks repaired.
    #[test]
    fn anything_else_stops_the_run() {
        let account = Address::repeat_byte(0x22);

        assert_eq!(classify(&account_key(&account)), Why::Unexplained, "an account node");
        assert_eq!(classify(&code_key(&account)), Why::Unexplained, "a code node");
        assert_eq!(
            classify(&storage_key(&account, &B256::ZERO)),
            Why::Unexplained,
            "an ordinary storage slot"
        );
        assert_eq!(classify(&[]), Why::Unexplained, "an empty key");
        assert_eq!(classify(&[0u8; 32]), Why::StoragePrefixNode, "shape alone decides");
    }

    /// The Bridge's other cells are not covered by either fix, so a fill for
    /// one of them is a finding. This is the assertion that keeps the gate
    /// from degenerating into "anything the Bridge reads is fine".
    #[test]
    fn a_bridge_cell_that_is_not_a_format_version_is_unexplained() {
        for name in ["lockingCap", "newFederation", "oldFederationBtcUTXOs", "storageVersion"] {
            assert_eq!(
                classify(&bridge_cell(name)),
                Why::Unexplained,
                "{name} is a Bridge cell, but neither fix explains reading it"
            );
        }
    }

    /// `newFederation` and `newFederationFormatVersion` share a prefix, and the
    /// cell name sits at the end of the key. A suffix test is what keeps them
    /// apart; a `contains` test would not.
    #[test]
    fn a_cell_whose_name_is_a_prefix_of_a_format_cell_is_not_mistaken_for_one() {
        assert_eq!(classify(&bridge_cell("newFederation")), Why::Unexplained);
        assert_eq!(
            classify(&bridge_cell("newFederationFormatVersion")),
            Why::FederationFormatCell
        );
    }
}

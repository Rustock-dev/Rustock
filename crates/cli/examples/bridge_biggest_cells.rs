//! The Bridge's largest storage cells at a block, by value size.
//!
//! A one-off diagnostic: when a named cell reads smaller than it should, the
//! question is whether the data is somewhere else under a key this node
//! derives differently, or genuinely absent. Walking the Bridge's storage
//! subtree answers it without knowing any key's name.
//!
//! Usage: bridge_biggest_cells <data-dir> <trie-dir> [block|head-N] [top]

use rustock_storage::epoch_backend::FlatFactory;
use rustock_storage::epoch_store::{EpochConfig, EpochTrieStore};
use rustock_storage::BlockStore;
use rustock_trie::{account_key, NodeRef, TrieKeySlice, TrieNode, TrieStore};
use alloy_primitives::Address;
use std::collections::HashSet;
use std::sync::Arc;

const BRIDGE: Address = Address::new([0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,6]);
const STORAGE_PREFIX: u8 = 0x00;

fn find_prefix(node: &TrieNode, key: &TrieKeySlice, store: &dyn TrieStore) -> Option<TrieNode> {
    if key.length() == 0 {
        return Some(node.clone());
    }
    if node.shared_path.length() >= key.length() {
        let common = key.common_path(&node.shared_path);
        return if common.length() == key.length() { Some(node.clone()) } else { None };
    }
    let common = key.common_path(&node.shared_path);
    if common.length() < node.shared_path.length() {
        return None;
    }
    let bit = key.get(common.length());
    let child = if bit == 0 { node.left.resolve(store) } else { node.right.resolve(store) }?;
    let rest = key.slice(common.length() + 1, key.length());
    find_prefix(&child, &rest, store)
}

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let blocks = Arc::new(BlockStore::open_read_only(&a[0])?);
    let trie: Arc<dyn TrieStore> = Arc::new(EpochTrieStore::open_read_only_with(
        &a[1],
        EpochConfig::default(),
        Arc::new(FlatFactory::new(0)),
    )?);
    let head = blocks.head()?.and_then(|h| blocks.header(h).ok().flatten())
        .map(|h| h.number).ok_or_else(|| anyhow::anyhow!("no head"))?;
    let number = match a.get(2).map(String::as_str) {
        None => head,
        Some(s) if s.starts_with("head-") => head.saturating_sub(s[5..].parse::<u64>()?),
        Some(s) => s.parse::<u64>()?,
    };
    let top: usize = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(15);

    let hash = blocks.canonical_hash(number)?.ok_or_else(|| anyhow::anyhow!("not canonical"))?;
    let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header"))?;
    let root_bytes = trie.get(header.state_root.as_slice())
        .ok_or_else(|| anyhow::anyhow!("state for #{number} is not in this trie store"))?;
    let root = TrieNode::from_message(&root_bytes, trie.as_ref());
    println!("block #{number} stateRoot {:?}", header.state_root);

    let mut prefix = account_key(&BRIDGE);
    prefix.push(STORAGE_PREFIX);
    let slice = TrieKeySlice::from_key(&prefix);
    let sub = find_prefix(&root, &slice, trie.as_ref())
        .ok_or_else(|| anyhow::anyhow!("no Bridge storage subtree"))?;
    println!("subtree children_size = {:.3} MB", sub.children_size as f64 / 1e6);

    // The named cell itself: what the trie node declares, against what the
    // read returns. A gap between the two is a truncated read.
    for name in ["btcTxHashesAP","releaseRequestQueue","releaseTransactionSet","rskTxsWaitingFS","releaseRequestQueueWithTxHash","releaseTransactionSetWithTxHash","nextPegoutHeight","lockingCap","lockWhitelist","unlimitedLockWhitelist","blockStoreChainHead","feePerKb","newFederationBtcUTXOs","oldFederationBtcUTXOs","newFederation","oldFederation","pendingFederation","proposedFederation","federationElection","activeFedCreationBlockHeight","nextFedCreationBlockHeight"] {
        let slot = alloy_primitives::B256::from(
            rustock_execution::bridge::storage::bridge_storage_key(name),
        );
        let key = rustock_trie::storage_key(&BRIDGE, &slot);
        let found = find_prefix(&root, &TrieKeySlice::from_key(&key), trie.as_ref());
        match found {
            None => {}
            Some(n) => println!(
                "{name}: node declares {} bytes, long={}, read returns {} bytes",
                n.value_length(),
                n.has_long_value(),
                root.get(&TrieKeySlice::from_key(&key), trie.as_ref())
                    .map_or(0, |v| v.len())
            ),
        }
    }

    if std::env::var("WALK").is_err() {
        return Ok(());
    }

    // Every value under the subtree, by size.
    let mut sizes: Vec<usize> = Vec::new();
    let mut total = 0usize;
    let mut seen: HashSet<[u8; 32]> = HashSet::new();
    let mut stack = vec![Arc::new(sub)];
    while let Some(node) = stack.pop() {
        // `value_length` is the length the node declares, whether or not the
        // value blob itself is loaded -- so a long value missing from the
        // store still shows its real size here.
        let len = node.value_length();
        if len > 0 {
            sizes.push(len);
            total += len;
        }
        for r in [&node.left, &node.right] {
            if let NodeRef::Hash(h) = r {
                if !seen.insert(h.0) { continue; }
            }
            if let Some(c) = r.resolve(trie.as_ref()) { stack.push(c); }
        }
    }
    sizes.sort_unstable_by(|x, y| y.cmp(x));
    println!("{} cells, {total} bytes of values", sizes.len());
    println!("largest {top}: {:?}", &sizes[..top.min(sizes.len())]);
    Ok(())
}

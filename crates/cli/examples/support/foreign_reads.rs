//! The read set a *foreign* client issues, and how to walk it.
//!
//! A segbuild chunk holds what its producer read. rskj reads Bridge storage
//! cells, precompile accounts and storage-prefix nodes that rustock never
//! consults, so a chunk built from rustock's reads alone answers "absent"
//! where the chain has a value -- silently, because a trie walk that dies on
//! a missing node is indistinguishable from one that reaches a real dead end.
//!
//! This lives in one place on purpose. The list was first written for
//! `repair_chunk`, which patches a finished chunk; `segbuild_reads_only`
//! needs the identical list to avoid *creating* the gap in the first place.
//! Two copies would drift, and the failure mode of drift here is a set that
//! looks fine until some other client replays it.

#![allow(dead_code)]

use rustock_execution::bridge::storage::{bridge_storage_key, bridge_storage_key_long};
use rustock_execution::precompiles::all_rsk_precompile_addresses;
use rustock_trie::{account_key, code_key, storage_key, TrieKeySlice, TrieNode, TrieStore};
use alloy_primitives::{Address, B256};

/// The Bridge's address.
pub const BRIDGE: Address = Address::new([0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,6]);

/// Every Bridge storage cell rustock has a name for. rskj's
/// BridgeStorageProvider reads these; whether rustock did in a given era
/// depends on the hard fork, so the ones it skipped are exactly the gaps.
pub const BRIDGE_KEYS: &[&str] = &[
    "btcTxHashesAP", "releaseRequestQueue", "releaseTransactionSet",
    "releasesOutpointsValues", "rskTxsWaitingFS", "releaseRequestQueueWithTxHash",
    "releaseTransactionSetWithTxHash", "receiveHeadersLastTimestamp",
    "nextPegoutHeight", "lockingCap", "btcTxHashAP", "coinbaseInformation",
    "btcBlockHeight", "fastBridgeHashUsedInBtcTx", "fastBridgeFederationInformation",
    "pegoutTxSigHash", "svpFundTxHashUnsigned", "svpFundTxSigned",
    "svpSpendTxHashUnsigned", "svpSpendTxWaitingForSignatures", "lockWhitelist",
    "unlimitedLockWhitelist", "blockStoreChainHead", "feePerKb",
    "newFederationBtcUTXOs", "newFederationBtcUTXOsForTestnet",
    "newFedBtcUTXOsForTestnetPostHop", "oldFederationBtcUTXOs", "newFederation",
    "oldFederation", "pendingFederation", "proposedFederation", "federationElection",
    "activeFedCreationBlockHeight", "nextFedCreationBlockHeight",
    "lastRetiredFedP2SHScript", "newFederationFormatVersion",
    "oldFederationFormatVersion", "pendingFederationFormatVersion",
    "proposedFederationFormatVersion", "storageVersion",
    // Names rustock has no constant for, because it does not implement the
    // concept. They are exactly the reads a foreign client makes and this one
    // never did, so they are the likeliest gaps.
    "federationFormatVersion", "btcBlockchainBestChainHeight",
    "btcBlockchainBlockStore", "bridgeStorageVersion",
];

/// How many synthetic Bridge storage slots to walk alongside the named ones.
///
/// A storage key is `account || 0x00 || keccak(slot)[0:10] || slot`, so the
/// slot is spread uniformly by its hash. Walking N arbitrary slots therefore
/// descends the top ~log2(N) levels of the Bridge's storage subtree in every
/// direction, and that is what an absence proof for an *unenumerated* key
/// needs: the branch point where its path dies. It does not cover every key --
/// nothing short of the whole subtree would -- but it turns "this chunk cannot
/// answer" into "this chunk answers" for the great majority of them, at about
/// a tenth of the walk cost.
pub const SPREAD_SLOTS: u64 = 128;

/// Ordinary accounts whose storage-prefix node this chunk must be able to
/// serve, given on the command line.
///
/// The Bridge cells above are a fixed list because the Bridge's shape is
/// fixed. These are not: rskj reads an arbitrary account's storage-prefix node
/// to answer `isContract` on every code-hash (`MutableRepository
/// .getCodeHashStandard`), and which accounts those are depends on what the
/// blocks in range happened to do. They come from a replay that found them --
/// the key column of a survey -- rather than from anything that could be
/// enumerated here.
pub fn keys_to_walk_with(accounts: &[Address]) -> Vec<Vec<u8>> {
    let mut keys: Vec<Vec<u8>> = Vec::new();
    for addr in accounts {
        keys.push(account_key(addr));
        keys.push(rustock_trie::storage_prefix_key(addr));
    }
    for addr in all_rsk_precompile_addresses() {
        keys.push(account_key(&addr));
        keys.push(code_key(&addr));
        keys.push(storage_key(&addr, &B256::ZERO));
    }
    for n in BRIDGE_KEYS {
        keys.push(storage_key(&BRIDGE, &B256::from(bridge_storage_key(n))));
        keys.push(storage_key(&BRIDGE, &B256::from(bridge_storage_key_long(n))));
    }
    for i in 0..SPREAD_SLOTS {
        keys.push(storage_key(&BRIDGE, &B256::from(alloy_primitives::U256::from(i))));
    }
    // Sorted: consecutive walks then share their prefix in the block cache.
    keys.sort();
    keys.dedup();
    keys
}

/// Labels for `keys_to_walk`, in the same order after the same sort.
pub fn key_names() -> Vec<String> {
    let mut pairs: Vec<(Vec<u8>, String)> = Vec::new();
    for addr in all_rsk_precompile_addresses() {
        let a = format!("{addr:?}");
        let a = a[a.len() - 8..].to_string();
        pairs.push((account_key(&addr), format!("{a}/account")));
        pairs.push((code_key(&addr), format!("{a}/code")));
        pairs.push((storage_key(&addr, &B256::ZERO), format!("{a}/slot0")));
    }
    for n in BRIDGE_KEYS {
        pairs.push((storage_key(&BRIDGE, &B256::from(bridge_storage_key(n))), format!("bridge/{n}")));
        pairs.push((storage_key(&BRIDGE, &B256::from(bridge_storage_key_long(n))), format!("bridge/{n}#long")));
    }
    pairs.sort();
    pairs.dedup_by(|a, b| a.0 == b.0);
    pairs.into_iter().map(|(_, n)| n).collect()
}

/// Walk every path to `keys` from `node`, in one descent.
///
/// `TrieNode::get` restarts at the root for each key, so 103 keys that share
/// most of their prefix cost 103 full descents -- measured at 3,592 node reads
/// per root, against roughly 850 distinct nodes on the union of those paths.
/// This is the same logic as `TrieNode::find`, carrying the whole key set down
/// together and splitting it at each branch, so each node on the union is
/// visited once.
///
/// Nothing is returned: resolving a child is what pulls it through the patch
/// store, which is the entire point.
pub fn walk_all(node: &TrieNode, keys: &[TrieKeySlice], store: &dyn TrieStore) {
    let mut go_left: Vec<TrieKeySlice> = Vec::new();
    let mut go_right: Vec<TrieKeySlice> = Vec::new();
    for k in keys {
        if node.shared_path.length() > k.length() {
            continue;
        }
        let common = k.common_path(&node.shared_path);
        if common.length() < node.shared_path.length() {
            continue; // the key leaves the trie here; nothing below to fetch
        }
        if common.length() == k.length() {
            continue; // the key ends at this node
        }
        let rest = k.slice(common.length() + 1, k.length());
        if k.get(common.length()) == 0 { go_left.push(rest) } else { go_right.push(rest) }
    }
    if !go_left.is_empty() {
        if let Some(c) = node.left.resolve(store) { walk_all(&c, &go_left, store) }
    }
    if !go_right.is_empty() {
        if let Some(c) = node.right.resolve(store) { walk_all(&c, &go_right, store) }
    }
}

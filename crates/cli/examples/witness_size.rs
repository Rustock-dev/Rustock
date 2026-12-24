//! How big is the witness for a provable gas estimate?
//!
//! `rsk_estimateGasWithNodes` (RSKIP draft) answers an estimate together with
//! every unitrie node the estimating execution read, so a header-only client
//! can re-execute and check it. The design question that has to be settled
//! from the chain rather than argued is **how big that node set is**: a few
//! KB makes the method shippable, a few MB changes its shape.
//!
//! This measures it, by running the single-pass estimator through a store
//! that records every distinct node it is asked for. The estimator reads
//! exactly what the verifier will have to be given, so the recording *is* the
//! witness.
//!
//! What is counted is the node *messages* -- what would go on the wire -- plus
//! the long values (contract code, mostly) fetched by value hash, which are
//! stored outside their node and must travel too.
//!
//! Usage:
//!   witness_size <block-dir> <trie-dir> --block N [--from ADDR]
//!                [--to ADDR] [--value WEI] [--data HEX]
//!
//! With no `--to` and no `--data` it measures a plain rBTC transfer to a
//! fresh address, which is the floor.

use rustock_core::Transaction;
use rustock_execution::hardfork::RskHardforkConfig;
use rustock_execution::{GasEstimate, RskExecutor};
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::{TrieNode, TrieStore};
use alloy_primitives::{Address, Bytes, U256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Delegates every read and records it. `put` is discarded: the witness is
/// what the execution had to be *given*, and a node it writes it can
/// regenerate.
struct Recording {
    inner: Arc<dyn TrieStore>,
    seen: Mutex<HashMap<Vec<u8>, usize>>,
    lookups: Mutex<u64>,
    misses: Mutex<u64>,
}

impl TrieStore for Recording {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        *self.lookups.lock().unwrap() += 1;
        match self.inner.get(key) {
            Some(v) => {
                self.seen.lock().unwrap().insert(key.to_vec(), v.len());
                Some(v)
            }
            None => {
                // A lookup the store cannot answer. For a witness this is the
                // interesting case: the verifier must be able to tell absence
                // from a node it was not given, so it is counted separately.
                *self.misses.lock().unwrap() += 1;
                None
            }
        }
    }
    fn put(&self, _key: &[u8], _value: &[u8]) {}
}

fn flag(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1).cloned())
}

fn addr(s: &str) -> anyhow::Result<Address> {
    Ok(Address::from_slice(&alloy_primitives::hex::decode(s.trim_start_matches("0x"))?))
}

fn main() -> anyhow::Result<()> {
    let pos: Vec<String> =
        std::env::args().skip(1).take_while(|a| !a.starts_with("--")).collect();
    if pos.len() != 2 {
        eprintln!(
            "usage: witness_size <block-dir> <trie-dir> --block N [--from A] [--to A] \
             [--value WEI] [--data HEX]"
        );
        std::process::exit(64);
    }
    let block: u64 = flag("--block").and_then(|v| v.parse().ok()).unwrap_or(9238111);

    let blocks = Arc::new(BlockStore::open_read_only(&pos[0])?);
    let hash =
        blocks.canonical_hash(block)?.ok_or_else(|| anyhow::anyhow!("no block #{block}"))?;
    let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header"))?;

    let base: Arc<dyn TrieStore> = Arc::new(RocksDbTrieStore::open_read_only(&pos[1])?);
    let root_bytes = base
        .get(header.state_root.as_slice())
        .ok_or_else(|| anyhow::anyhow!("state for #{block} is not in this trie store"))?;

    let rec = Arc::new(Recording {
        inner: base.clone(),
        seen: Mutex::new(HashMap::new()),
        lookups: Mutex::new(0),
        misses: Mutex::new(0),
    });
    let store: Arc<dyn TrieStore> = rec.clone();
    // The root node itself is part of the witness.
    let root = TrieNode::from_message(&root_bytes, store.as_ref());
    rec.seen
        .lock()
        .unwrap()
        .insert(header.state_root.as_slice().to_vec(), root_bytes.len());

    let from = match flag("--from") {
        Some(s) => addr(&s)?,
        // An address with a balance, so the transfer is affordable: the
        // Bridge's own, which holds the premine.
        None => addr("0000000000000000000000000000000001000006")?,
    };
    let to = match flag("--to") {
        Some(s) => Some(addr(&s)?),
        None => Some(addr("1111111111111111111111111111111111111111")?),
    };
    let data = match flag("--data") {
        Some(s) => alloy_primitives::hex::decode(s.trim_start_matches("0x"))?,
        None => Vec::new(),
    };
    let value: U256 = flag("--value")
        .and_then(|v| U256::from_str_radix(v.trim_start_matches("0x"), 16).ok())
        .unwrap_or(U256::ZERO);

    let cap = 6_800_000u64;
    let tx = Transaction {
        nonce: 0,
        gas_price: U256::ZERO,
        gas_limit: U256::from(cap),
        to: to.map(|a| Bytes::copy_from_slice(a.as_slice())).unwrap_or_default(),
        value,
        input: Bytes::from(data.clone()),
        v: 0,
        r: U256::ZERO,
        s: U256::ZERO,
        cached_rlp: None,
    };

    let cfg = RskHardforkConfig::mainnet();
    let executor = RskExecutor::new(cfg, blocks.clone());
    let out = executor.estimate_gas_exact(&header, &tx, Some(from), &root, store.clone(), cap);

    let seen = rec.seen.lock().unwrap();
    let bytes: usize = seen.values().sum();
    println!("block      #{block}  stateRoot {:?}", header.state_root);
    println!("call       from {from:?}  to {:?}  data {} byte(s)  value {value}", to.unwrap(), data.len());
    match &out {
        Ok(GasEstimate::Gas(g)) => println!("estimate   {g} gas"),
        Ok(GasEstimate::Reverted(o)) => println!("estimate   REVERTED ({} bytes of output)", o.len()),
        Err(e) => println!("estimate   ERROR {e}"),
    }
    println!("witness    {} distinct node(s)/value(s), {bytes} bytes", seen.len());
    println!("           {:.1} KB on the wire before any encoding", bytes as f64 / 1024.0);
    println!("lookups    {} ({} unserved)", rec.lookups.lock().unwrap(), rec.misses.lock().unwrap());
    let mut sizes: Vec<usize> = seen.values().copied().collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    println!("largest    {:?}", &sizes[..sizes.len().min(6)]);
    Ok(())
}

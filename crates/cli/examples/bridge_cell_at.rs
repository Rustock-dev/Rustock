//! What value does a named Bridge storage cell hold at a given state root?
//!
//! Written to settle one question: when a reduced chunk makes rskj conclude
//! `lockingCap` is unset, rskj writes the network's initial cap. If the real
//! cap already equals that initial value, the wrong answer and the right
//! answer produce the same node and the same state root -- so the error is
//! invisible until something later needs the node that was never read.
//!
//! Usage: bridge_cell_at <archive-trie> <block-dir> <number> <cell-name>...

use rustock_execution::bridge::storage::bridge_storage_key;
use rustock_storage::{BlockStore, RocksDbTrieStore};
use rustock_trie::{storage_key, TrieKeySlice, TrieNode, TrieStore};
use alloy_primitives::{Address, B256};

const BRIDGE: Address = Address::new([0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,0,6]);

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(a.len() >= 5, "usage: bridge_cell_at <archive-trie> <block-dir> <number> <cell>...");
    let archive = RocksDbTrieStore::open_read_only(std::path::Path::new(&a[1]))?;
    let blocks = BlockStore::open_read_only(&a[2])?;
    let n: u64 = a[3].parse()?;
    let hash = blocks.canonical_hash(n)?.ok_or_else(|| anyhow::anyhow!("no block #{n}"))?;
    let header = blocks.header(hash)?.ok_or_else(|| anyhow::anyhow!("no header"))?;
    let root_bytes = archive.get(header.state_root.as_slice())
        .ok_or_else(|| anyhow::anyhow!("state root {:?} not in the archive", header.state_root))?;
    let root = TrieNode::from_message(&root_bytes, &archive);
    println!("block #{n}  state root {:?}", header.state_root);
    for name in &a[4..] {
        let slot = B256::from(bridge_storage_key(name));
        let key = storage_key(&BRIDGE, &slot);
        match root.get(&TrieKeySlice::from_key(&key), &archive) {
            Some(v) => {
                let hex = alloy_primitives::hex::encode(&v);
                // RLP of a short byte string: 0x80+len, then the big-endian value.
                let dec = if !v.is_empty() && v[0] > 0x80 && v[0] < 0xb8 && v.len() == (v[0] - 0x80) as usize + 1 {
                    let mut x: u128 = 0;
                    for b in &v[1..] { x = (x << 8) | *b as u128; }
                    format!("{x}")
                } else { "(not a short RLP uint)".into() };
                println!("  {name:<16} present  0x{hex}  = {dec}");
            }
            None => println!("  {name:<16} ABSENT"),
        }
    }
    println!("\n  initial_locking_cap (mainnet constant) = {}",
             rustock_execution::bridge::constants::BridgeConstants::mainnet().initial_locking_cap);
    Ok(())
}

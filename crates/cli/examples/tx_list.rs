//! What are the transactions in this block, and which precompile do they call?
//!
//! Usage: tx_list <block-dir> <number>

use rustock_storage::BlockStore;

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    anyhow::ensure!(a.len() >= 3, "usage: tx_list <block-dir> <number>");
    let n: u64 = a[2].parse()?;
    let blocks = BlockStore::open_read_only(&a[1])?;
    let hash = blocks.canonical_hash(n)?.ok_or_else(|| anyhow::anyhow!("no block"))?;
    let (txs, _) = blocks.body(hash)?.ok_or_else(|| anyhow::anyhow!("no body"))?;
    println!("block #{n}  {} transaction(s)", txs.len());
    for (i, t) in txs.iter().enumerate() {
        let to = if t.to.is_empty() { "(create)".to_string() } else { format!("0x{}", hex::encode(&t.to)) };
        let sel = if t.input.len() >= 4 { hex::encode(&t.input[..4]) } else { "-".into() };
        println!(
            "  tx[{i}] {:?}\n        to={to}  value={}  gas={}  selector=0x{sel}  input={}B",
            alloy_primitives::keccak256(t.rlp_for_trie()), t.value, t.gas_limit, t.input.len()
        );
    }
    Ok(())
}

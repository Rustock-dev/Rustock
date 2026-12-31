//! Check every block's MMR commitment against one rebuilt from scratch.
//!
//! The node agrees with itself by construction: the same code computes the
//! root it writes and the root it would check. This rebuilds the accumulator
//! independently -- from genesis, with no checkpoints, and with each leaf's
//! work taken from the block's own difficulty and its uncles' rather than
//! from the stored totals the node differenced -- and compares the result
//! against what each header carries.
//!
//! Disagreement is the interesting outcome. Agreement means the roots on the
//! chain are reproducible by something that shares no state with the miner.
//!
//! ```text
//! verify_mmr <data-dir> --network-id 99 --activation 10 [--to N]
//! ```

use anyhow::{bail, Context, Result};
use alloy_primitives::{B256, U256};
use rustock_core::types::mmr_chain::MmrChain;
use rustock_core::Header;
use rustock_storage::BlockStore;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn num(args: &[String], name: &str) -> Result<Option<u64>> {
    match arg(args, name) {
        None => Ok(None),
        Some(v) => Ok(Some(v.parse().with_context(|| format!("{name} = {v}"))?)),
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let dir = args
        .get(1)
        .filter(|a| !a.starts_with("--"))
        .context("usage: verify_mmr <data-dir> --activation N [--network-id N] [--to N]")?
        .clone();
    let activation = num(&args, "--activation")?.context("--activation is required")?;
    let network = num(&args, "--network-id")?.unwrap_or(99);

    // The stored layout reads a version-3 header only where the heights say
    // one belongs, so the activation must match the node's.
    let mut config = match network {
        30 => rustock_core::config::ChainConfig::mainnet(),
        31 => rustock_core::config::ChainConfig::testnet(),
        _ => rustock_core::config::ChainConfig::regtest(),
    };
    if args.iter().any(|a| a == "--tagged") {
        config.activation_heights.rskip_tagged_extension = Some(activation);
    } else {
        config.activation_heights.rskip_mmr = Some(activation);
    }
    config.activation_heights.clone().install();

    let store = BlockStore::open_read_only(&dir).context("opening the store read-only")?;
    let head = store
        .head()?
        .and_then(|h| store.header(h).ok().flatten())
        .context("the store has no head")?
        .number;
    let to = num(&args, "--to")?.unwrap_or(head).min(head);
    println!("store head #{head}, checking #{activation}..=#{to} (activation #{activation})");

    let at = |n: u64| -> Result<(B256, Header)> {
        let hash = store
            .canonical_hash(n)?
            .with_context(|| format!("#{n} has no canonical hash"))?;
        let header = store
            .header(hash)?
            .with_context(|| format!("#{n} ({hash}) has no header"))?;
        Ok((hash, header))
    };

    // A block's contribution to the chain's work, from its own body rather
    // than from any total the node stored.
    let work = |hash: B256, header: &Header| -> Result<U256> {
        let uncles = store.uncles(hash)?.unwrap_or_default();
        Ok(uncles
            .iter()
            .fold(header.difficulty, |sum, u| sum.saturating_add(u.difficulty)))
    };

    let mut chain = MmrChain::new(activation);
    let mut checked = 0u64;
    let mut carried = 0u64;
    // Which extension versions actually carried the roots. Reported because
    // a root read through `extension()` says nothing about the layout it was
    // read from, and the two layouts are the whole point of the distinction.
    let mut versions: std::collections::BTreeMap<u8, u64> = Default::default();

    for n in activation..=to {
        let (hash, header) = at(n)?;
        if n > activation {
            let (parent_hash, parent) = at(n - 1)?;
            chain
                .advance_to(&header, &parent, work(parent_hash, &parent)?)
                .with_context(|| format!("advancing to #{n}"))?;
        }

        let expected = chain
            .root_for(n)
            .with_context(|| format!("#{n} is below the activation"))?;
        let got = header.extension().and_then(|e| e.mmr_root());
        match got {
            None => bail!(
                "#{n} ({hash}) carries no MMR root, but its height calls for one \
                 (expected {expected})"
            ),
            Some(got) if got != expected => bail!(
                "#{n} ({hash}) commits to {got}, but its ancestors produce {expected}"
            ),
            Some(_) => {}
        }
        if let Some(ext) = header.extension() {
            *versions.entry(ext.version()).or_default() += 1;
        }

        // The ordering invariant, which no root comparison implies: the
        // newest leaf stands for this block's parent.
        if n > activation {
            let (tip_number, tip_hash) = chain.tip().context("the accumulator has no tip")?;
            if tip_number != n - 1 || tip_hash != header.parent_hash {
                bail!(
                    "#{n}: the newest leaf is #{tip_number} ({tip_hash}), not this block's \
                     parent #{} ({})",
                    n - 1,
                    header.parent_hash
                );
            }
        }

        carried += 1;
        checked = n;
    }

    println!(
        "ok: {carried} block(s) checked to #{checked}; every root reproduced, \
         every leaf in order"
    );
    println!("   accumulator holds {} leaf/leaves", chain.leaves());
    for (version, count) in &versions {
        println!("   extension version {version}: {count} block(s)");
    }
    if let Some(root) = chain.root_for(checked) {
        println!("   root at #{checked}: {root}");
    }
    Ok(())
}

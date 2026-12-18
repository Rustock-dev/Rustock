//! What execution reads from the chain, as a trait rather than a concrete store.
//!
//! `BlockStore` has 85 public methods. Execution uses about a dozen of them, all
//! reads: an executor needs ancestor headers for the uncle and fork-detection
//! rules, a hash by height for `BLOCKHASH`, and bodies and receipts for the
//! block it is working on. The other seventy-odd are node operation -- the
//! freezer, the canonical chain, the executed head, snap chunks, the transaction
//! index -- and have no business being reachable from a replay.
//!
//! Separating them buys two things.
//!
//! The first is that a different source can be plugged in. rskj's block database
//! is readable from Rust -- it stores `hash -> RLP[header, txs, ommers]` -- but
//! its height-to-hash index is a MapDB file that is not. With that mapping
//! exported to a flat file, an rskj database can back this trait directly, and a
//! replay can run against a database that is already on disk instead of a
//! converted copy of it.
//!
//! The second is that the narrower surface is the honest one. A type where
//! `put_body` and `snap_chunk` are callable but meaningless for the backend in
//! use is a trap for whoever writes the next tool against it. A read-only trait
//! cannot be misused that way, because the methods are not there.
//!
//! Writes are deliberately absent. Execution's only production write through the
//! store is the legacy-event index, which is a node concern and keeps its
//! concrete handle.

use crate::BlockStore;
use alloy_primitives::B256;
use anyhow::Result;
use rustock_core::{Header, Receipt, Transaction};

/// The chain, as execution reads it.
///
/// Every method returns `Result<Option<_>>` rather than `Option<_>` because a
/// backing store can fail to answer as distinct from answering "absent", and
/// collapsing those is how a damaged store comes to look like a short chain.
pub trait BlockSource: Send + Sync {
    /// The hash of the canonical block at `number`.
    fn canonical_hash(&self, number: u64) -> Result<Option<B256>>;

    /// A header by hash, canonical or not: the uncle rules walk branches.
    fn header(&self, hash: B256) -> Result<Option<Header>>;

    /// Transactions and ommers.
    fn body(&self, hash: B256) -> Result<Option<(Vec<Transaction>, Vec<Header>)>>;

    /// The ommer headers alone, when the transactions are not wanted.
    fn uncles(&self, hash: B256) -> Result<Option<Vec<Header>>>;

    /// Receipts for a block already executed.
    fn receipts(&self, hash: B256) -> Result<Option<Vec<Receipt>>>;

    /// Whether the block is held at all.
    fn has_block(&self, hash: B256) -> Result<bool>;

    /// Every hash at `number`, canonical and otherwise.
    fn hashes_at_height(&self, number: u64) -> Result<Vec<B256>>;

    /// A block's ommers (`Block.getUncleList`), given its header.
    ///
    /// Separate from [`Self::uncles`] because a store may keep ommers somewhere
    /// the body is not: a main-chain block whose body has been pruned still has
    /// its ommers in cold storage, and a block with no ommers may be kept
    /// without a body at all. Remasc needs the answer, not the place it came
    /// from, and this is consensus input -- getting `None` where the chain has
    /// ommers changes a reward.
    ///
    /// The default covers the two cases any source can answer; a store with
    /// cold storage overrides it.
    /// Cumulative work at a block, which `getTotalDifficultyForHash` returns.
    fn total_difficulty(&self, hash: B256) -> Result<Option<alloy_primitives::U256>>;

    fn uncles_of(&self, hash: B256, header: &Header) -> Result<Option<Vec<Header>>> {
        if let Some(uncles) = self.uncles(hash)? {
            return Ok(Some(uncles));
        }
        if header.uncle_count == 0 {
            return Ok(Some(Vec::new()));
        }
        Ok(None)
    }
}

impl BlockSource for BlockStore {
    fn canonical_hash(&self, number: u64) -> Result<Option<B256>> {
        BlockStore::canonical_hash(self, number)
    }

    fn header(&self, hash: B256) -> Result<Option<Header>> {
        BlockStore::header(self, hash)
    }

    fn body(&self, hash: B256) -> Result<Option<(Vec<Transaction>, Vec<Header>)>> {
        BlockStore::body(self, hash)
    }

    fn uncles(&self, hash: B256) -> Result<Option<Vec<Header>>> {
        BlockStore::uncles(self, hash)
    }

    fn receipts(&self, hash: B256) -> Result<Option<Vec<Receipt>>> {
        BlockStore::receipts(self, hash)
    }

    fn has_block(&self, hash: B256) -> Result<bool> {
        BlockStore::has_block(self, hash)
    }

    fn hashes_at_height(&self, number: u64) -> Result<Vec<B256>> {
        BlockStore::hashes_at_height(self, number)
    }

    fn total_difficulty(&self, hash: B256) -> Result<Option<alloy_primitives::U256>> {
        BlockStore::total_difficulty(self, hash)
    }

    /// The freezer step, which is this store's own business rather than its
    /// caller's. Logic unchanged from where it used to live in remasc.
    fn uncles_of(&self, hash: B256, header: &Header) -> Result<Option<Vec<Header>>> {
        if let Some(uncles) = BlockStore::uncles(self, hash)? {
            return Ok(Some(uncles));
        }
        if header.uncle_count == 0 {
            return Ok(Some(Vec::new()));
        }
        if BlockStore::canonical_hash(self, header.number)? == Some(hash) {
            if let Some(freezer) = self.freezer() {
                if let Some(uncles) = freezer.uncles(header.number)? {
                    return Ok(Some(uncles));
                }
            }
        }
        Ok(None)
    }
}

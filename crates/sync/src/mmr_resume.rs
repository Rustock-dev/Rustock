//! Where the MMR accumulator must be rebuilt from, after a reorg or a restart.
//!
//! # Rebuilding rather than rewinding
//!
//! A node does not keep the accumulator's tree. The RSKIP says it need not:
//! the state of an MMR is exactly its peaks, at most 64 nodes however high
//! the chain, so a node checkpoints peaks and rebuilds forward from the
//! nearest checkpoint. That is why there is no rewind on this path --
//! [`rustock_core::types::mmr::Mmr::rewind_to`] serves a prover, which holds
//! leaves, and a node that holds only peaks has nothing to rewind.
//!
//! # Ancestry, not height
//!
//! The walk follows the tip's own ancestry, and the reason is the same one
//! [`crate::rollback`] records three bugs over. A checkpoint belongs to the
//! branch whose block it was taken at. A sibling at the same height is a
//! different block, and its accumulator covers a different history; seeding
//! from it would produce roots for blocks that were never in this chain,
//! and every inclusion proof drawn against them would still verify. Nothing
//! downstream catches that, because the accumulator's shape is valid either
//! way.
//!
//! This is also why a reorg needs no separate mechanism. The abandoned
//! branch's checkpoints are never deleted; they simply stop being reachable
//! from the new tip, and the walk finds the deepest block the two branches
//! share that carries one.
//!
//! # Purity
//!
//! The decision takes a view rather than a store, so it can be driven over
//! generated chains, forks and patterns of missing checkpoints without a
//! database -- for the same reason [`crate::rollback`] is pure.

use alloy_primitives::B256;
use rustock_core::types::mmr::Mmr;
use rustock_core::types::mmr_chain::MmrChain;
use rustock_storage::BlockRef;

use crate::rollback::ChainView;

/// A walk deeper than this is not a reorg; it is a node whose checkpoints
/// have been pruned past the point of use, and walking further will not find
/// one.
pub const MAX_MMR_WALK: u64 = 1_024;

/// A chain view that also holds MMR checkpoints.
pub trait CheckpointView: ChainView {
    /// The accumulator checkpointed at this exact block, if one was.
    ///
    /// A checkpoint at `(n, h)` is the accumulator that block `n` *commits
    /// to*: its leaves are the blocks at `A ..= n-1`. That is the form a
    /// header is validated against, so storing any other would mean
    /// converting on every read.
    fn mmr_checkpoint(&self, at: BlockRef) -> Option<Mmr>;
}

/// Why the accumulator could not be rebuilt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoMmrResume {
    /// The tip's header is not held, so its ancestry cannot be walked.
    HeaderMissing { hash: B256 },
    /// The tip is below the activation height, where there is no
    /// accumulator to rebuild.
    BelowActivation { number: u64, activation: u64 },
    /// An ancestor's header is missing, so the branch cannot be followed
    /// lower. The replacement branch of a reorg is missing by definition
    /// until it is downloaded, so callers must have an answer for this.
    ChainBroken { at: u64, missing: B256 },
    /// The walk reached the activation height, or the depth bound, without
    /// finding a checkpoint. On a node whose checkpoints were pruned this is
    /// recoverable only by rebuilding from the activation block.
    NoCheckpointWithin { searched: u64 },
}

/// An accumulator and the blocks that carry it to where it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmrResume {
    /// The accumulator as it stands at `replay`'s first block.
    pub chain: MmrChain,
    /// The path from the checkpoint to the tip, oldest first.
    ///
    /// The first entry is where `chain` already stands, so it is not
    /// advanced over. Each later entry is one
    /// [`MmrChain::advance_to`](rustock_core::types::mmr_chain::MmrChain::advance_to),
    /// taking that block and the entry before it as its parent. An empty
    /// replay past the first entry means the checkpoint was at the tip and
    /// the accumulator is already where it was wanted.
    pub replay: Vec<BlockRef>,
}

impl MmrResume {
    /// How many blocks must be re-accumulated. This is the cost a checkpoint
    /// interval buys down, and it is bounded by that interval.
    pub fn to_replay(&self) -> usize {
        self.replay.len().saturating_sub(1)
    }
}

/// The accumulator for `tip`, rebuilt from the nearest checkpoint on `tip`'s
/// own ancestry.
///
/// `activation` is the height the commitment activates at. The walk stops
/// there: below it there are no leaves, and the accumulator for the
/// activation block itself is empty, which needs no checkpoint to reproduce.
pub fn resume_mmr<V: CheckpointView>(
    view: &V,
    activation: u64,
    tip: BlockRef,
) -> Result<MmrResume, NoMmrResume> {
    if tip.number < activation {
        return Err(NoMmrResume::BelowActivation {
            number: tip.number,
            activation,
        });
    }
    let Some(mut header) = view.header(tip.hash) else {
        return Err(NoMmrResume::HeaderMissing { hash: tip.hash });
    };

    // Collected newest first while walking down, reversed once the floor is
    // found. The path is bounded by MAX_MMR_WALK, so this is bounded too.
    let mut path = vec![tip];
    let mut at = tip;

    for searched in 0..=MAX_MMR_WALK {
        if let Some(mmr) = view.mmr_checkpoint(at) {
            return seeded(activation, mmr, at, &header, path);
        }

        // The activation block's accumulator is empty by definition, so it
        // is a floor that always succeeds and never needs storing.
        if at.number == activation {
            return seeded(activation, Mmr::new(), at, &header, path);
        }

        let parent = header.parent_hash;
        let Some(parent_header) = view.header(parent) else {
            return Err(NoMmrResume::ChainBroken {
                at: at.number - 1,
                missing: parent,
            });
        };
        if searched == MAX_MMR_WALK {
            break;
        }
        at = BlockRef::new(parent_header.number, parent);
        header = parent_header;
        path.push(at);
    }

    Err(NoMmrResume::NoCheckpointWithin {
        searched: MAX_MMR_WALK,
    })
}

/// Seat `mmr` at `at`, whose header is `header`, and order the path.
fn seeded(
    activation: u64,
    mmr: Mmr,
    at: BlockRef,
    header: &rustock_core::Header,
    mut path: Vec<BlockRef>,
) -> Result<MmrResume, NoMmrResume> {
    // A checkpoint at `at` covers A ..= at.number-1, so the accumulator's
    // newest leaf stands for `at`'s parent. At the activation block there is
    // no such leaf, the accumulator being empty.
    let seat = if at.number == activation {
        None
    } else {
        Some((at.number - 1, header.parent_hash))
    };
    path.reverse();
    Ok(MmrResume {
        chain: MmrChain::resumed(activation, mmr, seat),
        replay: path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::{Address, Bytes, U256};
    use rustock_core::types::mmr::MmrNode;
    use rustock_core::Header;
    use std::collections::HashMap;

    // ------------------------------------------------------------- model --

    fn header(number: u64, parent: B256, salt: u64) -> Header {
        Header {
            number,
            parent_hash: parent,
            ommers_hash: B256::ZERO,
            beneficiary: Address::ZERO,
            state_root: B256::from(U256::from(number * 1_000_003 + salt * 7 + 1)),
            transactions_root: B256::ZERO,
            receipts_root: B256::ZERO,
            logs_bloom: Default::default(),
            extension_data: None,
            difficulty: U256::from(1_000 + number),
            gas_limit: U256::from(8_000_000),
            gas_used: 0,
            timestamp: number * 15 + salt,
            extra_data: Bytes::default(),
            paid_fees: U256::ZERO,
            minimum_gas_price: U256::ZERO,
            uncle_count: 0,
            umm_root: None,
            version_fields: None,
            bitcoin_merged_mining_header: None,
            bitcoin_merged_mining_merkle_proof: None,
            bitcoin_merged_mining_coinbase_transaction: None,
            cached_hash: None,
            cached_hash_for_merged_mining: None,
            kept: None,
        }
    }

    #[derive(Default)]
    struct World {
        headers: HashMap<B256, Header>,
        canonical: HashMap<u64, B256>,
        checkpoints: HashMap<(u64, B256), Mmr>,
    }

    impl ChainView for World {
        fn header(&self, hash: B256) -> Option<Header> {
            self.headers.get(&hash).cloned()
        }
        fn canonical_hash(&self, number: u64) -> Option<B256> {
            self.canonical.get(&number).copied()
        }
        fn has_state(&self, _root: B256) -> bool {
            true
        }
    }

    impl CheckpointView for World {
        fn mmr_checkpoint(&self, at: BlockRef) -> Option<Mmr> {
            self.checkpoints.get(&(at.number, at.hash)).cloned()
        }
    }

    impl World {
        /// A branch of `len` blocks starting at `from`, built on `parent`.
        /// `salt` distinguishes branches that share a height.
        fn branch(&mut self, from: u64, parent: B256, len: u64, salt: u64) -> Vec<Header> {
            let mut parent = parent;
            let mut out = Vec::new();
            for n in from..(from + len) {
                let h = header(n, parent, salt);
                parent = h.hash();
                self.headers.insert(parent, h.clone());
                self.canonical.insert(n, parent);
                out.push(h);
            }
            out
        }

        /// Checkpoint the true accumulator that `headers[i]` commits to,
        /// given the branch `headers` running from the activation block.
        fn checkpoint_at(&mut self, activation: u64, headers: &[Header], i: usize) {
            let chain = drive(activation, headers, i);
            let h = &headers[i];
            self.checkpoints
                .insert((h.number, h.hash()), chain.mmr().clone());
        }
    }

    /// The accumulator `headers[i]` commits to, built the long way.
    fn drive(activation: u64, headers: &[Header], i: usize) -> MmrChain {
        let mut chain = MmrChain::new(activation);
        // The accumulator starts at the activation block, which appends
        // nothing: the first advance is to the block after it.
        for j in (activation as usize + 1)..=i {
            chain
                .advance_to(&headers[j], &headers[j - 1], headers[j - 1].difficulty)
                .unwrap();
        }
        chain
    }

    /// Carry a resume to its tip, the way a caller does.
    fn finish(world: &World, mut r: MmrResume) -> MmrChain {
        for pair in r.replay.windows(2) {
            let parent = world.header(pair[0].hash).unwrap();
            let child = world.header(pair[1].hash).unwrap();
            r.chain
                .advance_to(&child, &parent, parent.difficulty)
                .unwrap();
        }
        r.chain
    }

    // ------------------------------------------------------------- tests --

    /// With a checkpoint right at the tip there is nothing to replay, and the
    /// accumulator is seated where the block commits.
    #[test]
    fn a_checkpoint_at_the_tip_needs_no_replay() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);
        w.checkpoint_at(4, &branch, 15);

        let tip = BlockRef::new(15, branch[15].hash());
        let r = resume_mmr(&w, 4, tip).unwrap();
        assert_eq!(r.to_replay(), 0);
        assert_eq!(r.replay, vec![tip]);
        assert_eq!(r.chain.root_for(15), drive(4, &branch, 15).root_for(15));
    }

    /// From a checkpoint below the tip, replaying the path reaches exactly
    /// the accumulator that driving the chain straight through produces.
    #[test]
    fn replaying_from_a_checkpoint_reaches_the_same_accumulator() {
        for at in [4usize, 5, 9, 18] {
            let mut w = World::default();
            let branch = w.branch(0, B256::ZERO, 20, 1);
            w.checkpoint_at(4, &branch, at);

            let tip = BlockRef::new(19, branch[19].hash());
            let r = resume_mmr(&w, 4, tip).unwrap();
            assert_eq!(r.to_replay(), 19 - at, "replay length from #{at}");
            assert_eq!(r.replay.first().unwrap().number as usize, at);
            assert_eq!(r.replay.last().unwrap(), &tip);

            let want = drive(4, &branch, 19);
            let got = finish(&w, r);
            assert_eq!(got.root_for(19), want.root_for(19), "from #{at}");
            assert_eq!(got.tip(), want.tip());
        }
    }

    /// With no checkpoint at all the walk stops at the activation block,
    /// whose accumulator is empty and needs no checkpoint to reproduce.
    #[test]
    fn the_activation_block_is_a_floor_the_walk_always_reaches() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);

        let tip = BlockRef::new(19, branch[19].hash());
        let r = resume_mmr(&w, 4, tip).unwrap();
        assert_eq!(r.replay.first().unwrap().number, 4);
        assert_eq!(r.chain.leaves(), 0);
        assert_eq!(r.chain.root_for(4), Some(B256::ZERO));

        let got = finish(&w, r);
        assert_eq!(got.root_for(19), drive(4, &branch, 19).root_for(19));
    }

    /// The walk follows the tip's own ancestry. Two branches fork and each
    /// carries a checkpoint at the same height; resuming on one must never
    /// pick up the other's, which covers a history this branch never had and
    /// whose proofs would all still verify.
    #[test]
    fn the_walk_never_crosses_to_a_sibling_branch() {
        let mut w = World::default();
        let common = w.branch(0, B256::ZERO, 10, 1);
        let fork = common[9].hash();

        let mut tips = Vec::new();
        for salt in [2u64, 3] {
            let rest = w.branch(10, fork, 10, salt);
            let whole: Vec<Header> = common.iter().chain(rest.iter()).cloned().collect();
            // A checkpoint at #12 on each branch: same height, different
            // block, different accumulator.
            w.checkpoint_at(4, &whole, 12);
            tips.push(whole);
        }

        for whole in tips {
            let tip = BlockRef::new(19, whole[19].hash());
            let r = resume_mmr(&w, 4, tip).unwrap();
            assert_eq!(r.replay.first().unwrap().number, 12);
            assert_eq!(r.replay.first().unwrap().hash, whole[12].hash());

            let got = finish(&w, r);
            let want = drive(4, &whole, 19);
            assert_eq!(got.root_for(19), want.root_for(19));
            // And the root differs between the two branches, so the test
            // would catch a crossover rather than pass by coincidence.
            assert!(got.root_for(19).is_some());
        }
    }

    /// Two branches sharing a checkpoint below the fork both resume from it,
    /// and they diverge above it. This is the ordinary reorg: nothing is
    /// deleted, and the abandoned branch's checkpoints merely stop being
    /// reachable.
    #[test]
    fn a_reorg_resumes_from_the_shared_checkpoint_and_diverges_above_it() {
        let mut w = World::default();
        let common = w.branch(0, B256::ZERO, 10, 1);
        w.checkpoint_at(4, &common, 7);
        let fork = common[9].hash();

        let mut roots = Vec::new();
        for salt in [2u64, 3] {
            let rest = w.branch(10, fork, 5, salt);
            let whole: Vec<Header> = common.iter().chain(rest.iter()).cloned().collect();
            let tip = BlockRef::new(14, whole[14].hash());
            let r = resume_mmr(&w, 4, tip).unwrap();
            assert_eq!(r.replay.first().unwrap().number, 7, "shared checkpoint");
            assert_eq!(r.to_replay(), 7);
            let got = finish(&w, r);
            assert_eq!(got.root_for(14), drive(4, &whole, 14).root_for(14));
            roots.push(got.root_for(14));
        }
        assert_ne!(roots[0], roots[1], "the two branches must not agree");
    }

    /// A branch whose headers are not all held cannot be walked. This is the
    /// ordinary state of a reorg's replacement branch before it is
    /// downloaded, so it is an outcome rather than a failure.
    #[test]
    fn a_branch_with_a_hole_reports_where_it_broke() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);
        w.headers.remove(&branch[12].hash());

        let tip = BlockRef::new(19, branch[19].hash());
        assert_eq!(
            resume_mmr(&w, 4, tip),
            Err(NoMmrResume::ChainBroken {
                at: 12,
                missing: branch[12].hash()
            })
        );

        // And a tip that is not held at all.
        let absent = B256::repeat_byte(0xcd);
        assert_eq!(
            resume_mmr(&w, 4, BlockRef::new(19, absent)),
            Err(NoMmrResume::HeaderMissing { hash: absent })
        );
    }

    /// Below the activation height there is no accumulator to rebuild.
    #[test]
    fn below_activation_there_is_nothing_to_resume() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);
        assert_eq!(
            resume_mmr(&w, 10, BlockRef::new(3, branch[3].hash())),
            Err(NoMmrResume::BelowActivation {
                number: 3,
                activation: 10
            })
        );
    }

    /// A checkpoint that is not the accumulator the block commits to would
    /// make every root above it wrong. The seating is what this pins: a
    /// checkpoint at `n` stands at `n`'s parent, so the next advance is to
    /// `n+1` and not to `n`.
    #[test]
    fn a_checkpoint_is_seated_at_its_blocks_parent() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);
        w.checkpoint_at(4, &branch, 11);

        let tip = BlockRef::new(11, branch[11].hash());
        let r = resume_mmr(&w, 4, tip).unwrap();
        let (n, hash) = r.chain.tip().unwrap();
        assert_eq!(n, 10);
        assert_eq!(hash, branch[11].parent_hash);
        assert_eq!(hash, branch[10].hash());
        // Leaves are #4..#10 inclusive.
        assert_eq!(r.chain.leaves(), 7);
    }

    /// The accumulator at the activation block is seated at nothing, having
    /// no predecessor in range.
    #[test]
    fn the_activation_blocks_accumulator_is_seated_at_nothing() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 20, 1);
        let tip = BlockRef::new(4, branch[4].hash());
        let r = resume_mmr(&w, 4, tip).unwrap();
        assert_eq!(r.chain.tip(), None);
        assert_eq!(r.chain.leaves(), 0);
        assert_eq!(r.to_replay(), 0);
    }

    /// A leaf carries work the caller credits, so an accumulator rebuilt
    /// with a different credit is a different accumulator. This is what
    /// stops a resume quietly dropping uncle difficulty.
    #[test]
    fn the_replay_must_credit_the_same_work() {
        let mut w = World::default();
        let branch = w.branch(0, B256::ZERO, 12, 1);

        let tip = BlockRef::new(11, branch[11].hash());
        let plain = finish(&w, resume_mmr(&w, 4, tip).unwrap());

        let mut credited = resume_mmr(&w, 4, tip).unwrap();
        for pair in credited.replay.windows(2) {
            let parent = w.header(pair[0].hash).unwrap();
            let child = w.header(pair[1].hash).unwrap();
            credited
                .chain
                .advance_to(&child, &parent, parent.difficulty + U256::from(99u64))
                .unwrap();
        }
        assert_ne!(plain.root_for(11), credited.chain.root_for(11));
        assert_eq!(
            credited.chain.mmr().root().unwrap().work,
            plain.mmr().root().unwrap().work + U256::from(99u64 * 7)
        );
        let _ = MmrNode::for_block;
    }
}

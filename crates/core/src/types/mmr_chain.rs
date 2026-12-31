//! The MMR accumulator a node maintains as it follows the chain.
//!
//! [`crate::types::mmr::Mmr`] is the accumulator; this is the discipline of
//! driving one along a chain. It holds the two things the raw accumulator
//! cannot know on its own: which block each leaf stands for, and the
//! activation height below which there is no accumulator at all.
//!
//! # The ordering
//!
//! Block `B_n` commits to the blocks at heights `A, A+1, ..., n-1`, where `A`
//! is the activation height. A block cannot commit to itself, because its own
//! hash is the leaf, so the newest leaf in `B_n`'s accumulator stands for
//! `B_{n-1}` and its commitment is exactly `B_n`'s parent hash.
//!
//! That ordering is why a leaf is appended on seeing the *child*, not on
//! executing the block itself: the leaf for `B_{n-1}` carries
//! `difficultyNext`, the difficulty its child must have, and nothing in
//! `B_{n-1}` determines it -- Rootstock's adjustment reads the child's own
//! timestamp.

use alloy_primitives::{B256, U256};

use crate::types::header::Header;
use crate::types::mmr::{Mmr, MmrError, MmrNode};

/// An accumulator together with the chain position it stands at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MmrChain {
    activation: u64,
    mmr: Mmr,
    /// The block whose leaf was appended last, or `None` before the first.
    tip: Option<(u64, B256)>,
}

/// What went wrong driving an accumulator along a chain.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MmrChainError {
    #[error("#{number} is below the activation height #{activation}")]
    BelowActivation { number: u64, activation: u64 },
    #[error("#{number} does not follow #{tip}: a leaf is appended for the parent of each block")]
    NotTheNextBlock { number: u64, tip: u64 },
    #[error("#{number} names parent {named} but the accumulator stands at {held}")]
    WrongParent {
        number: u64,
        named: B256,
        held: B256,
    },
    #[error(transparent)]
    Mmr(#[from] MmrError),
}

impl MmrChain {
    /// An empty accumulator for a chain activating at `activation`.
    pub fn new(activation: u64) -> Self {
        MmrChain {
            activation,
            mmr: Mmr::new(),
            tip: None,
        }
    }

    /// An accumulator resumed from a checkpoint taken at `tip`.
    ///
    /// `tip` is the block whose leaf the checkpoint's newest leaf stands for,
    /// which is the parent of the block the checkpoint was written against.
    pub fn resumed(activation: u64, mmr: Mmr, tip: Option<(u64, B256)>) -> Self {
        MmrChain {
            activation,
            mmr,
            tip,
        }
    }

    /// The height the commitment activates at.
    pub fn activation(&self) -> u64 {
        self.activation
    }

    /// The accumulator itself, for checkpointing.
    pub fn mmr(&self) -> &Mmr {
        &self.mmr
    }

    /// The block whose leaf was appended last.
    pub fn tip(&self) -> Option<(u64, B256)> {
        self.tip
    }

    /// The number of blocks accumulated.
    pub fn leaves(&self) -> u64 {
        self.mmr.leaves()
    }

    /// The root `header` must carry, given the accumulator as it stands.
    ///
    /// At the activation block itself the accumulator is empty, because there
    /// is no earlier block in range to commit to, and the root is 32 zero
    /// bytes. Below activation there is no root at all.
    pub fn root_for(&self, number: u64) -> Option<B256> {
        if number < self.activation {
            return None;
        }
        Some(self.mmr.root_commitment().unwrap_or(B256::ZERO))
    }

    /// Check that `header` commits to the accumulator as it stands.
    ///
    /// Call this with the accumulator already advanced to `header` -- that
    /// is, after [`Self::advance_to`] for this header -- so that
    /// [`Self::root_for`] is the root the header must carry.
    ///
    /// The three outcomes are kept apart because their causes differ. A
    /// mismatch is a header making a false claim about its own ancestry. A
    /// missing root is a header built by something that does not know about
    /// the commitment. A premature root is a miner starting it early, which
    /// would put the first block above activation out of step with every node
    /// that had not.
    pub fn check(&self, header: &Header) -> Result<(), crate::validation::ValidationError> {
        use crate::validation::ValidationError;

        let carried = header.extension().and_then(|e| e.mmr_root());
        match (self.root_for(header.number), carried) {
            (None, None) => Ok(()),
            (None, Some(_)) => Err(ValidationError::MmrRootPremature {
                number: header.number,
            }),
            (Some(_), None) => Err(ValidationError::MmrRootMissing {
                number: header.number,
            }),
            (Some(expected), Some(got)) if expected == got => Ok(()),
            (Some(expected), Some(got)) => Err(ValidationError::MmrRootMismatch {
                number: header.number,
                expected,
                got,
            }),
        }
    }

    /// Advance the accumulator to stand where `header` needs it.
    ///
    /// `parent` is `header`'s parent, `parent_work` what the parent adds to
    /// the chain's total -- its own difficulty plus that of every uncle it
    /// credits -- and the leaf appended stands for the parent. After this the
    /// accumulator is the one `header.number` commits to, and
    /// [`Self::root_for`] gives the root the header must carry.
    ///
    /// Appending nothing at the activation block is deliberate rather than a
    /// special case escaping: the first block in range has no predecessor in
    /// range to accumulate.
    pub fn advance_to(
        &mut self,
        header: &Header,
        parent: &Header,
        parent_work: U256,
    ) -> Result<(), MmrChainError> {
        if header.number < self.activation {
            return Err(MmrChainError::BelowActivation {
                number: header.number,
                activation: self.activation,
            });
        }
        if header.number == self.activation {
            // Nothing to accumulate, and nothing to check: the parent is
            // below the range.
            return Ok(());
        }
        let expected = match self.tip {
            None => self.activation,
            Some((n, _)) => n + 1,
        };
        if parent.number != expected {
            return Err(MmrChainError::NotTheNextBlock {
                number: header.number,
                tip: expected.saturating_sub(1),
            });
        }
        if let Some((_, held)) = self.tip {
            if parent.parent_hash != held {
                return Err(MmrChainError::WrongParent {
                    number: header.number,
                    named: parent.parent_hash,
                    held,
                });
            }
        }
        let hash = parent.hash();
        if header.parent_hash != hash {
            return Err(MmrChainError::WrongParent {
                number: header.number,
                named: header.parent_hash,
                held: hash,
            });
        }
        self.mmr.append(MmrNode::for_block(
            hash,
            parent,
            parent_work,
            parent.uncle_count,
            header.difficulty,
        ))?;
        self.tip = Some((parent.number, hash));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::header::tests::standard_test_header;

    /// A chain of `n` blocks from #0, each naming the one before it.
    fn chain(n: u64) -> Vec<Header> {
        let mut headers: Vec<Header> = Vec::new();
        for number in 0..n {
            let parent_hash = headers.last().map(|h| h.hash()).unwrap_or_default();
            let mut h = standard_test_header();
            h.number = number;
            h.timestamp = 1_600_000_000 + number * 30;
            h.difficulty = U256::from(1000 + number);
            h.uncle_count = 0;
            h.parent_hash = parent_hash;
            headers.push(h);
        }
        headers
    }

    /// Drive an accumulator along `headers` from `activation`, up to and
    /// including the block at `to`.
    fn driven(headers: &[Header], activation: u64, to: u64) -> MmrChain {
        let mut c = MmrChain::new(activation);
        for n in activation..=to {
            if n == activation {
                continue;
            }
            let header = &headers[n as usize];
            let parent = &headers[(n - 1) as usize];
            c.advance_to(header, parent, parent.difficulty).unwrap();
        }
        c
    }

    /// RSKIP conformance case 10: the activation block's root is 32 zero
    /// bytes. There is no earlier block in range for it to commit to.
    #[test]
    fn the_activation_block_commits_to_an_empty_accumulator() {
        let headers = chain(10);
        let c = driven(&headers, 4, 4);
        assert_eq!(c.leaves(), 0);
        assert_eq!(c.root_for(4), Some(B256::ZERO));
    }

    /// Below activation there is no accumulator and no root, and advancing
    /// into one is an error rather than a silent no-op.
    #[test]
    fn below_activation_there_is_no_root() {
        let headers = chain(10);
        let c = MmrChain::new(4);
        assert_eq!(c.root_for(3), None);
        assert_eq!(c.root_for(4), Some(B256::ZERO));
        assert_eq!(
            MmrChain::new(4).advance_to(&headers[3], &headers[2], U256::from(1u64)),
            Err(MmrChainError::BelowActivation {
                number: 3,
                activation: 4
            })
        );
    }

    /// RSKIP conformance case 9, ordering: the newest leaf of `B_n`'s
    /// accumulator stands for `B_{n-1}`, so its commitment is `B_n`'s parent
    /// hash, and the accumulator covers exactly `A..n-1`.
    ///
    /// Nothing about an accumulator's shape or its proofs catches a chain
    /// driven one block out of step: every proof still verifies, against the
    /// wrong chain position. The ordering has to be asserted directly.
    #[test]
    fn the_newest_leaf_stands_for_the_blocks_parent() {
        let headers = chain(12);
        for n in 5..12u64 {
            let c = driven(&headers, 4, n);
            assert_eq!(c.leaves(), n - 4, "covers #4..#{} at #{n}", n - 1);
            let (tip_number, tip_hash) = c.tip().unwrap();
            assert_eq!(tip_number, n - 1);
            assert_eq!(tip_hash, headers[n as usize].parent_hash);
            let root = c.mmr().root().unwrap();
            assert_eq!(root.start_height, 4);
            assert_eq!(root.end_height, n - 1);
        }
    }

    /// A block's own difficulty is its parent leaf's `difficultyNext`, which
    /// is why the leaf is appended on seeing the child.
    #[test]
    fn a_leaf_takes_its_next_difficulty_from_the_child() {
        let headers = chain(8);
        let c = driven(&headers, 0, 7);
        let leaves: Vec<_> = (0..7)
            .map(|i| {
                let mut one = MmrChain::new(0);
                for n in 1..=(i + 1) {
                    one.advance_to(&headers[n as usize], &headers[(n - 1) as usize], U256::from(1u64))
                        .unwrap();
                }
                one
            })
            .collect();
        assert_eq!(c.leaves(), 7);
        assert_eq!(leaves.last().unwrap().leaves(), 7);

        // Directly: the leaf for #3 carries #4's difficulty.
        let node = MmrNode::for_block(
            headers[3].hash(),
            &headers[3],
            headers[3].difficulty,
            0,
            headers[4].difficulty,
        );
        assert_eq!(node.difficulty_start, headers[3].difficulty);
        assert_eq!(node.difficulty_next, headers[4].difficulty);
        assert_ne!(node.difficulty_start, node.difficulty_next);
    }

    /// A block that does not follow the accumulator's tip is refused. A chain
    /// driven past a gap would accumulate a history no chain ever had, and
    /// every proof against it would still verify.
    #[test]
    fn a_block_that_does_not_follow_the_tip_is_refused() {
        let headers = chain(12);
        let mut c = driven(&headers, 4, 7);

        // Skipping #7: the leaf for #7 was never appended.
        assert_eq!(
            c.clone().advance_to(&headers[9], &headers[8], U256::from(1u64)),
            Err(MmrChainError::NotTheNextBlock { number: 9, tip: 6 })
        );

        // A parent at the right height but off a different branch.
        let mut forked = headers[7].clone();
        forked.timestamp += 1;
        assert!(matches!(
            c.clone().advance_to(&headers[8], &forked, U256::from(1u64)),
            Err(MmrChainError::WrongParent { number: 8, .. })
        ));

        // And a header whose parent hash is not the parent it was handed.
        let mut lying = headers[8].clone();
        lying.parent_hash = B256::repeat_byte(0xee);
        assert!(matches!(
            c.advance_to(&lying, &headers[7], U256::from(1u64)),
            Err(MmrChainError::WrongParent { number: 8, .. })
        ));
    }

    /// Resuming from a checkpoint reaches the same accumulator as never
    /// having stopped. This is what a node does after a reorg, and what lets
    /// it hold peaks rather than the tree.
    #[test]
    fn a_resumed_chain_reaches_the_same_root() {
        let headers = chain(30);
        let straight = driven(&headers, 4, 29);

        for stop in 5..29u64 {
            let part = driven(&headers, 4, stop);
            let peaks = Mmr::decode_peaks(&part.mmr().encode_peaks()).unwrap();
            let mut resumed = MmrChain::resumed(4, peaks, part.tip());
            for n in (stop + 1)..=29 {
                resumed
                    .advance_to(
                        &headers[n as usize],
                        &headers[(n - 1) as usize],
                        headers[(n - 1) as usize].difficulty,
                    )
                    .unwrap();
            }
            assert_eq!(
                resumed.root_for(29),
                straight.root_for(29),
                "resuming at #{stop} diverged"
            );
            assert_eq!(resumed.tip(), straight.tip());
        }
    }

    /// Give `header` a version-3 extension carrying `root`.
    fn commit_to(header: &mut Header, root: B256) {
        header.version_fields = Some(crate::types::header::HeaderVersionFields {
            version: 3,
            edges: None,
            base_event: Some(alloy_primitives::Bytes::new()),
            mmr_root: Some(root),
        });
        header.extension_data = None;
        header.cached_hash = None;
    }

    /// A header committing to the accumulator the node built passes, and one
    /// off by a single bit does not.
    #[test]
    fn a_header_must_commit_to_the_accumulator_its_ancestors_produce() {
        use crate::validation::ValidationError;
        let headers = chain(12);
        let c = driven(&headers, 4, 9);
        let root = c.root_for(9).unwrap();

        let mut good = headers[9].clone();
        commit_to(&mut good, root);
        assert_eq!(c.check(&good), Ok(()));

        let mut wrong = headers[9].clone();
        let mut off = root;
        off.0[31] ^= 1;
        commit_to(&mut wrong, off);
        assert_eq!(
            c.check(&wrong),
            Err(ValidationError::MmrRootMismatch {
                number: 9,
                expected: root,
                got: off
            })
        );
    }

    /// At or above activation a header must carry a root, and below it must
    /// not. The two are separate outcomes because their causes differ: one is
    /// software that does not know about the commitment, the other a miner
    /// starting it early.
    #[test]
    fn a_root_is_required_above_activation_and_refused_below_it() {
        use crate::validation::ValidationError;
        let headers = chain(12);

        // Above activation, carrying nothing.
        let c = driven(&headers, 4, 9);
        assert_eq!(
            c.check(&headers[9]),
            Err(ValidationError::MmrRootMissing { number: 9 })
        );

        // Below activation, carrying a root.
        let below = MmrChain::new(8);
        let mut early = headers[5].clone();
        commit_to(&mut early, B256::repeat_byte(0x11));
        assert_eq!(
            below.check(&early),
            Err(ValidationError::MmrRootPremature { number: 5 })
        );

        // Below activation, carrying nothing: the ordinary pre-fork block.
        assert_eq!(below.check(&headers[5]), Ok(()));
    }

    /// The activation block commits to 32 zero bytes, and anything else at
    /// that height is a mismatch rather than an absence.
    #[test]
    fn the_activation_block_must_commit_to_the_zero_root() {
        use crate::validation::ValidationError;
        let headers = chain(12);
        let c = driven(&headers, 4, 4);

        let mut zero = headers[4].clone();
        commit_to(&mut zero, B256::ZERO);
        assert_eq!(c.check(&zero), Ok(()));

        let mut other = headers[4].clone();
        commit_to(&mut other, B256::repeat_byte(0x01));
        assert_eq!(
            c.check(&other),
            Err(ValidationError::MmrRootMismatch {
                number: 4,
                expected: B256::ZERO,
                got: B256::repeat_byte(0x01)
            })
        );
    }

    /// A header checked against an accumulator standing one block short is
    /// refused. Nothing else catches this: the accumulator is valid, the
    /// header is valid, and only the root ties them to the same height.
    #[test]
    fn an_accumulator_one_block_behind_refuses_the_header() {
        let headers = chain(12);
        let right = driven(&headers, 4, 9);
        let behind = driven(&headers, 4, 8);

        let mut header = headers[9].clone();
        commit_to(&mut header, right.root_for(9).unwrap());
        assert_eq!(right.check(&header), Ok(()));
        assert!(behind.check(&header).is_err());
    }

    /// The work a leaf carries is what the caller gives it, not the block's
    /// own difficulty, so a block crediting uncles weighs more in the
    /// accumulator's aggregate.
    #[test]
    fn the_accumulated_work_is_what_the_caller_credits() {
        let headers = chain(8);
        let bare = driven(&headers, 0, 7);

        let mut credited = MmrChain::new(0);
        for n in 1..=7u64 {
            let parent = &headers[(n - 1) as usize];
            credited
                .advance_to(
                    &headers[n as usize],
                    parent,
                    parent.difficulty + U256::from(500u64),
                )
                .unwrap();
        }

        let bare_work = bare.mmr().root().unwrap().work;
        let credited_work = credited.mmr().root().unwrap().work;
        assert_eq!(credited_work, bare_work + U256::from(500u64 * 7));
        assert_ne!(bare.root_for(7), credited.root_for(7));
    }
}

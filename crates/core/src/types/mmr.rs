//! A difficulty-weighted Merkle Mountain Range over the block chain, for
//! FlyClient-style proofs.
//!
//! # What this is for
//!
//! A light client that holds only headers cannot tell which of two chains has
//! more work without downloading them. FlyClient's answer is to have every
//! block commit to an accumulator over all its ancestors, so a verifier can
//! sample a logarithmic number of blocks, check each one's membership against
//! the head's commitment, and reject a prover whose sampled blocks do not
//! hang together. The security argument is in Bünz, Kiffer, Luu and Zamani,
//! *FlyClient: Super-Light Clients for Cryptocurrencies*, IEEE S&P 2020.
//!
//! The accumulator is a Merkle Mountain Range: an append-only forest of
//! perfect binary trees ("peaks") whose sizes are the set bits of the leaf
//! count. Appending is amortised O(1) and worst-case O(log n); an inclusion
//! proof is O(log n); and crucially a later root can be *proved consistent*
//! with an earlier one, which is what lets a client that has already
//! synchronised verify only the suffix.
//!
//! # Why RSK's node is not FlyClient's node, and not Zcash's either
//!
//! FlyClient's Definition 7 gives a difficulty MMR node as
//! `h, w, t, D_start, D_next, n, data`. Two things about Rootstock make a
//! direct transcription wrong rather than merely incomplete.
//!
//! **Work on this chain includes uncles.** rskj gives a block its parent's
//! total difficulty plus its own difficulty *and its uncles'*
//! (`Block.getCumulativeDifficulty`). FlyClient's `w` is trunk work: it does
//! not model uncles at all, and neither does Zcash's `nSubTreeTotalWork`,
//! Zcash having none. A node that aggregated trunk difficulty here would
//! commit to a number that disagrees with the chain's own notion of total
//! difficulty, and a light client comparing two chains by it would be
//! comparing something neither chain uses. So [`MmrNode::work`] is cumulative
//! difficulty *including* credited uncle difficulty.
//!
//! That is not merely a correction. It is the single largest thing this
//! structure buys Rootstock, and it is worth being explicit about: uncle
//! headers travel only in the **body**, so today a client holding headers
//! alone can only lower-bound a block's total difficulty, and header-first
//! sync has to settle the total later once bodies arrive
//! (`crates/sync/src/total_difficulty.rs`). A committed per-block work figure
//! removes that gap — a header plus an MMR proof carries the chain's real
//! weight, with no body and no trust.
//!
//! **Difficulty here adjusts every block, and the adjustment consumes the
//! uncle count.** `DifficultyRule::difficulty_for_child` takes
//! `(parent, number, timestamp, uncle_count)`. FlyClient's verification
//! checks are written for Bitcoin's epoch model — "if the node is within an
//! epoch, i.e., below level log2(m)" — and Rootstock has no epochs: every
//! block is its own adjustment. That removes the epoch-boundary case
//! analysis entirely, and replaces it with the requirement that a node
//! carrying a difficulty transition also carry the inputs that transition
//! consumed. Hence [`MmrNode::uncle_count`], which has no counterpart in
//! either reference design.
//!
//! # Ordering
//!
//! A block cannot commit to itself, so the root in block `n` is the root of
//! the MMR over blocks `0..=n-1`. This follows Zcash ZIP-221, whose wording
//! is "block 500 will commit to all roots up to block 499, but not the final
//! root of block 500", and it is forced rather than chosen: the commitment
//! sits in the header, and the header's hash is the leaf.

use alloy_primitives::{keccak256, B256, U256};
use alloy_rlp::{Decodable, Encodable, Header as RlpHeader};

/// Domain separation for every hash this module computes.
///
/// Prefixed to the preimage of an internal node so that an MMR node digest
/// can never be confused with a trie node, a receipt, or a block hash —
/// each of which is also a keccak256 over RLP on this chain. Zcash gets the
/// same property from BLAKE2b's personalization field; keccak256 has no such
/// parameter, so the separation has to be in the preimage.
pub const MMR_DOMAIN: &[u8] = b"RSKFlyClientMMRv1";

/// One node of the difficulty MMR.
///
/// A leaf describes one block. An internal node describes the contiguous run
/// of blocks beneath it, and every field is either inherited from one child
/// or combined from both — never recomputed from outside the tree, so a
/// verifier holding two children can check their parent with no other input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MmrNode {
    /// For a leaf, the block's hash. For an internal node,
    /// `keccak256(MMR_DOMAIN || left.encode() || right.encode())`.
    pub commitment: B256,
    /// First block height covered by this subtree.
    pub start_height: u64,
    /// Last block height covered by this subtree, inclusive.
    pub end_height: u64,
    /// Timestamp of the first block covered.
    pub earliest_timestamp: u64,
    /// Timestamp of the last block covered.
    pub latest_timestamp: u64,
    /// **Cumulative difficulty of this subtree, uncles included.**
    ///
    /// For a leaf: the block's own difficulty plus the difficulty of every
    /// uncle it credits, which is what rskj adds to the parent's total. For
    /// an internal node: the sum of its children's.
    ///
    /// Saturating rather than wrapping on overflow. Zcash specifies
    /// `nSubTreeTotalWork` as a sum modulo 2^256; wrapping here would let a
    /// forged subtree claim a tiny weight by overshooting the modulus, and
    /// saturation fails in the direction that rejects rather than accepts.
    pub work: U256,
    /// The difficulty of the first block covered.
    pub difficulty_start: U256,
    /// The difficulty the block *after* this subtree must carry, as the
    /// adjustment function gives it. FlyClient's `D_next`: it is what makes
    /// the join check `left.difficulty_next == right.difficulty_start`
    /// meaningful.
    pub difficulty_next: U256,
    /// Total uncles credited across this subtree.
    ///
    /// No counterpart in FlyClient or ZIP-221. Rootstock's difficulty
    /// adjustment consumes the uncle count, so a verifier re-deriving a
    /// transition needs it; and it is the quantity that distinguishes this
    /// chain's work from trunk-only work.
    pub uncle_count: u64,
}

impl MmrNode {
    /// The leaf for a block, as the RSKIP defines it.
    ///
    /// `work` is the block's contribution to total difficulty -- its own
    /// difficulty plus that of every uncle it credits -- and `uncle_count` is
    /// how many it credits. Both are given rather than derived here. Crediting
    /// an uncle needs the ancestry and rskj's whole uncle rule, which live
    /// above this crate, and a second computation of the quantity rskj adds to
    /// the parent's total is a second thing to diverge from it.
    ///
    /// `child_difficulty` is the difficulty of the block that follows this
    /// one. It cannot come from `header`: Rootstock's adjustment reads the
    /// child's own timestamp. The caller always holds it, because the leaf for
    /// `B_{n-1}` is appended while `B_n` is built and `B_n.difficulty` is the
    /// value. That same ordering is what leaves the last leaf of `B_n`'s
    /// accumulator carrying `B_n.parentHash`.
    pub fn for_block(
        hash: B256,
        header: &crate::types::header::Header,
        work: U256,
        uncle_count: u64,
        child_difficulty: U256,
    ) -> Self {
        MmrNode {
            commitment: hash,
            start_height: header.number,
            end_height: header.number,
            earliest_timestamp: header.timestamp,
            latest_timestamp: header.timestamp,
            work,
            difficulty_start: header.difficulty,
            difficulty_next: child_difficulty,
            uncle_count,
        }
    }

    /// Number of blocks this subtree covers.
    pub fn leaves(&self) -> u64 {
        self.end_height - self.start_height + 1
    }

    /// Whether this node describes exactly one block.
    ///
    /// Leaf and internal nodes are distinguishable without a tag, as in
    /// ZIP-221: a leaf's block range is exactly 1. Carrying an explicit tag
    /// would be a second source of truth for the same fact.
    pub fn is_leaf(&self) -> bool {
        self.start_height == self.end_height
    }

    /// The canonical encoding, which is what a parent's hash commits to.
    ///
    /// RLP, because every other commitment on this chain is RLP and a second
    /// serialisation convention is a second thing to get wrong. Field order
    /// is the declaration order above and is consensus-critical.
    pub fn encode(&self) -> Vec<u8> {
        let mut items: Vec<Vec<u8>> = Vec::with_capacity(9);
        let mut push = |v: &dyn Encodable| {
            let mut buf = Vec::new();
            v.encode(&mut buf);
            items.push(buf);
        };
        push(&self.commitment.as_slice());
        push(&self.start_height);
        push(&self.end_height);
        push(&self.earliest_timestamp);
        push(&self.latest_timestamp);
        push(&self.work);
        push(&self.difficulty_start);
        push(&self.difficulty_next);
        push(&self.uncle_count);

        let payload_length = items.iter().map(|i| i.len()).sum();
        let mut out = Vec::new();
        RlpHeader { list: true, payload_length }.encode(&mut out);
        for i in items {
            out.extend_from_slice(&i);
        }
        out
    }

    /// Reads back what [`Self::encode`] wrote.
    ///
    /// This is the inverse of the consensus encoding rather than a second
    /// serialisation of its own, so a node checkpointing its accumulator
    /// cannot drift from the bytes a digest is taken over.
    pub fn decode(bytes: &[u8]) -> Result<MmrNode, alloy_rlp::Error> {
        let mut buf = bytes;
        let node = MmrNode::decode_from(&mut buf)?;
        if !buf.is_empty() {
            return Err(alloy_rlp::Error::ListLengthMismatch {
                expected: 9,
                got: 10,
            });
        }
        Ok(node)
    }

    /// One node off the front of `buf`, leaving the cursor on what follows.
    ///
    /// Separate from [`Self::decode`] because a node inside a list is
    /// followed by its siblings, and reading the width back out of a
    /// re-encoding to step past it is both slower and a second place for the
    /// two directions to disagree.
    fn decode_from(buf: &mut &[u8]) -> Result<MmrNode, alloy_rlp::Error> {
        let payload = RlpHeader::decode(buf)?;
        if !payload.list {
            return Err(alloy_rlp::Error::UnexpectedString);
        }
        if payload.payload_length > buf.len() {
            return Err(alloy_rlp::Error::InputTooShort);
        }
        // Bound the field reads to this item, so a short list cannot eat into
        // the next one and still parse.
        let (mut body, rest) = buf.split_at(payload.payload_length);
        let node = MmrNode {
            commitment: B256::decode(&mut body)?,
            start_height: u64::decode(&mut body)?,
            end_height: u64::decode(&mut body)?,
            earliest_timestamp: u64::decode(&mut body)?,
            latest_timestamp: u64::decode(&mut body)?,
            work: U256::decode(&mut body)?,
            difficulty_start: U256::decode(&mut body)?,
            difficulty_next: U256::decode(&mut body)?,
            uncle_count: u64::decode(&mut body)?,
        };
        if !body.is_empty() {
            return Err(alloy_rlp::Error::ListLengthMismatch {
                expected: 9,
                got: 10,
            });
        }
        *buf = rest;
        Ok(node)
    }

    /// This node's digest, as its parent refers to it.
    pub fn digest(&self) -> B256 {
        let mut preimage = Vec::with_capacity(MMR_DOMAIN.len() + 64);
        preimage.extend_from_slice(MMR_DOMAIN);
        preimage.extend_from_slice(&self.encode());
        keccak256(&preimage)
    }

    /// The parent of two adjacent subtrees.
    ///
    /// Returns `None` when the children are not adjacent — `left` must end
    /// exactly where `right` begins. An MMR only ever joins adjacent runs, so
    /// a caller that gets `None` has a bug rather than an unusual chain, and
    /// silently producing a node over a gap would let a proof skip blocks.
    pub fn join(left: &MmrNode, right: &MmrNode) -> Option<MmrNode> {
        if left.end_height + 1 != right.start_height {
            return None;
        }
        let mut preimage = Vec::with_capacity(MMR_DOMAIN.len() + 128);
        preimage.extend_from_slice(MMR_DOMAIN);
        preimage.extend_from_slice(&left.encode());
        preimage.extend_from_slice(&right.encode());

        Some(MmrNode {
            commitment: keccak256(&preimage),
            start_height: left.start_height,
            end_height: right.end_height,
            earliest_timestamp: left.earliest_timestamp,
            latest_timestamp: right.latest_timestamp,
            work: left.work.saturating_add(right.work),
            difficulty_start: left.difficulty_start,
            difficulty_next: right.difficulty_next,
            uncle_count: left.uncle_count.saturating_add(right.uncle_count),
        })
    }

    /// The join check a verifier runs on a parent it was handed.
    ///
    /// `Ok(())` means these three nodes are consistent *structurally*: the
    /// parent is the join of the children, and the children meet. It does
    /// **not** mean the difficulty transition between them is legal — that
    /// needs the chain's adjustment function and is
    /// [`Self::difficulties_meet`].
    pub fn check_join(parent: &MmrNode, left: &MmrNode, right: &MmrNode) -> Result<(), MmrError> {
        let expected = MmrNode::join(left, right).ok_or(MmrError::NotAdjacent {
            left_end: left.end_height,
            right_start: right.start_height,
        })?;
        if &expected != parent {
            return Err(MmrError::ParentMismatch);
        }
        Ok(())
    }

    /// FlyClient's check 2: `lc.D_next = rc.D_start`.
    ///
    /// Separate from [`Self::check_join`] because it is the one check that
    /// can fail on an *honestly* built tree if the caller's view of the
    /// adjustment function differs from the chain's — so a failure here means
    /// something different from a structural failure, and conflating the two
    /// would hide which.
    pub fn difficulties_meet(left: &MmrNode, right: &MmrNode) -> bool {
        left.difficulty_next == right.difficulty_start
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MmrError {
    #[error("subtrees are not adjacent: left ends at #{left_end}, right starts at #{right_start}")]
    NotAdjacent { left_end: u64, right_start: u64 },
    #[error("the parent node is not the join of its children")]
    ParentMismatch,
    #[error("difficulty does not meet at the join: left's next is not right's start")]
    DifficultyGap,
    #[error("leaf index {index} is past the end of an MMR holding {leaves} leaves")]
    LeafOutOfRange { index: u64, leaves: u64 },
    #[error("the proof does not reconstruct the claimed root")]
    RootMismatch,
    #[error("the proof is malformed: {0}")]
    Malformed(&'static str),
    #[error("blocks must be appended in order: expected #{expected}, got #{got}")]
    OutOfOrder { expected: u64, got: u64 },
    #[error("a subtree claims an aggregate no legal chain could produce: {0}")]
    Infeasible(String),
    #[error("the checkpointed peaks are not a legal accumulator")]
    MalformedCheckpoint,
}

/// Which side of a join a sibling sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// An append-only difficulty MMR over a run of blocks.
///
/// Only the **peaks** are kept: the roots of the perfect subtrees whose sizes
/// are the set bits of the leaf count. That is all appending needs, and all
/// the root needs. Holding every interior node would cost O(n) memory for a
/// structure whose point is to let a verifier hold none of it.
///
/// A node that also serves proofs needs the interior nodes, but it can
/// recompute any of them from the leaves it already stores, and the leaves
/// are derived from headers it already has. So this type deliberately does
/// not persist a tree — see [`Mmr::peaks`] for what a full node would need to
/// checkpoint, which is a few hundred bytes rather than a database.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mmr {
    /// Peaks, left to right: largest subtree first, as the binary expansion
    /// of the leaf count gives them.
    peaks: Vec<MmrNode>,
}

impl Mmr {
    pub fn new() -> Self {
        Self { peaks: Vec::new() }
    }

    /// Rebuild from a checkpoint.
    pub fn from_peaks(peaks: Vec<MmrNode>) -> Self {
        Self { peaks }
    }

    /// The peaks, left to right. A full node checkpointing its accumulator
    /// stores exactly this.
    pub fn peaks(&self) -> &[MmrNode] {
        &self.peaks
    }

    /// Total blocks covered.
    pub fn leaves(&self) -> u64 {
        self.peaks.iter().map(|p| p.leaves()).sum()
    }

    /// Height of the next block to append, or `None` when empty.
    pub fn next_height(&self) -> Option<u64> {
        self.peaks.last().map(|p| p.end_height + 1)
    }

    /// Append one block.
    ///
    /// Refuses a leaf that does not continue the run. An MMR over a chain is
    /// only meaningful if its leaves are the chain in order, and accepting a
    /// gap would produce a root that commits to a sequence no chain ever had.
    pub fn append(&mut self, leaf: MmrNode) -> Result<(), MmrError> {
        if !leaf.is_leaf() {
            return Err(MmrError::Malformed("append expects a single-block leaf"));
        }
        if let Some(expected) = self.next_height() {
            if leaf.start_height != expected {
                return Err(MmrError::OutOfOrder { expected, got: leaf.start_height });
            }
        }
        self.peaks.push(leaf);

        // Merge equal-sized neighbours, right to left, as ZIP-221's `append`
        // does. Equal size is the MMR's shape invariant: two adjacent perfect
        // trees of the same height are exactly the pair that must become one.
        while self.peaks.len() >= 2 {
            let n = self.peaks.len();
            if self.peaks[n - 2].leaves() != self.peaks[n - 1].leaves() {
                break;
            }
            let right = self.peaks.pop().expect("checked len");
            let left = self.peaks.pop().expect("checked len");
            let parent = MmrNode::join(&left, &right)
                .ok_or(MmrError::NotAdjacent {
                    left_end: left.end_height,
                    right_start: right.start_height,
                })?;
            self.peaks.push(parent);
        }
        Ok(())
    }

    /// Drop the newest `count` leaves, for a reorg.
    ///
    /// Rebuilds from the retained leaves rather than trying to unwind the
    /// merges. Unwinding is possible and is what ZIP-221's `delete`
    /// pseudocode attempts, but it needs the interior nodes that were
    /// discarded on the way up, and a caller that holds the leaves — which
    /// any node with the headers does — loses nothing by rebuilding. The cost
    /// is O(n) rather than O(log k); a node for which that matters should
    /// keep periodic checkpoints of [`Mmr::peaks`] and rebuild from the
    /// nearest one.
    pub fn rewind_to(leaves: &[MmrNode], keep: u64) -> Result<Mmr, MmrError> {
        let mut mmr = Mmr::new();
        for leaf in leaves.iter().take(keep as usize) {
            mmr.append(leaf.clone())?;
        }
        Ok(mmr)
    }

    /// The root, by bagging the peaks right to left.
    ///
    /// `None` for an empty range: a chain with no blocks has no commitment,
    /// and returning a zero hash would be a value a forged proof could aim
    /// at. ZIP-221 makes the same distinction by specifying all-zero bytes in
    /// the activation block and saying it "MUST NOT be interpreted as a root
    /// hash".
    ///
    /// The result is the whole root *node*, not just a digest, because its
    /// `work` is the number a light client came for.
    /// The accumulator's whole state, as a checkpoint holds it.
    ///
    /// An MMR over millions of leaves has at most 64 peaks, so this is a few
    /// kilobytes whatever the chain's height. That is what makes a checkpoint
    /// cheap enough to write often, and a reorg cheap to answer: a node
    /// rebuilds forward from the nearest checkpoint rather than keeping the
    /// tree.
    pub fn encode_peaks(&self) -> Vec<u8> {
        let items: Vec<Vec<u8>> = self.peaks.iter().map(|p| p.encode()).collect();
        let payload_length = items.iter().map(|i| i.len()).sum();
        let mut out = Vec::new();
        RlpHeader { list: true, payload_length }.encode(&mut out);
        for i in items {
            out.extend_from_slice(&i);
        }
        out
    }

    /// Reads back what [`Self::encode_peaks`] wrote, refusing a peak list that
    /// is not a legal accumulator.
    ///
    /// The check is the point. A checkpoint comes off disk, and peaks that do
    /// not descend in size or do not meet end to end describe no MMR at all;
    /// appending to them would produce roots that verify against nothing.
    pub fn decode_peaks(bytes: &[u8]) -> Result<Mmr, MmrError> {
        let mut buf = bytes;
        let payload = RlpHeader::decode(&mut buf).map_err(|_| MmrError::MalformedCheckpoint)?;
        if !payload.list {
            return Err(MmrError::MalformedCheckpoint);
        }
        if payload.payload_length != buf.len() {
            return Err(MmrError::MalformedCheckpoint);
        }
        let mut peaks = Vec::new();
        while !buf.is_empty() {
            peaks.push(MmrNode::decode_from(&mut buf).map_err(|_| MmrError::MalformedCheckpoint)?);
        }
        Mmr::from_checked_peaks(peaks)
    }

    /// `from_peaks` with the shape invariant enforced.
    fn from_checked_peaks(peaks: Vec<MmrNode>) -> Result<Mmr, MmrError> {
        for pair in peaks.windows(2) {
            let (left, right) = (&pair[0], &pair[1]);
            if left.end_height + 1 != right.start_height {
                return Err(MmrError::NotAdjacent {
                    left_end: left.end_height,
                    right_start: right.start_height,
                });
            }
            // Peaks run left to right in strictly decreasing size: two of the
            // same size would have been joined when the second was appended.
            if left.leaves() <= right.leaves() {
                return Err(MmrError::MalformedCheckpoint);
            }
        }
        Ok(Mmr::from_peaks(peaks))
    }

    pub fn root(&self) -> Option<MmrNode> {
        let mut iter = self.peaks.iter().rev();
        let mut acc = iter.next()?.clone();
        for peak in iter {
            acc = MmrNode::join(peak, &acc).expect("peaks are adjacent by construction");
        }
        Some(acc)
    }

    /// The 32-byte commitment that goes in a block header.
    pub fn root_commitment(&self) -> Option<B256> {
        self.root().map(|r| r.digest())
    }
}

/// A proof that one block is a leaf of the MMR with a given root.
///
/// Carries whole [`MmrNode`]s rather than bare digests. A plain Merkle proof
/// can get away with hashes because the verifier only recomputes a hash; here
/// the verifier also has to recompute each parent's **work, height span and
/// difficulty bounds**, and check they are consistent — which is the entire
/// difference between a membership proof and FlyClient's weighted one. A
/// sibling is therefore ~100 bytes rather than 32, and Zcash pays the same
/// price at 147 to 171 bytes a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InclusionProof {
    /// The block being proved.
    pub leaf: MmrNode,
    /// Siblings from the leaf up to its peak, deepest first.
    pub path: Vec<(Side, MmrNode)>,
    /// Peaks to the left of the one containing the leaf, in order.
    pub peaks_left: Vec<MmrNode>,
    /// Peaks to the right of it, in order.
    pub peaks_right: Vec<MmrNode>,
}

impl InclusionProof {
    /// Recompute the root this proof implies.
    ///
    /// Every join on the way up is checked for adjacency and for the
    /// difficulty meeting condition, so a proof whose nodes are individually
    /// well-formed but do not describe a contiguous, legally-adjusted run is
    /// rejected here rather than producing a root that happens not to match.
    /// The distinction matters for diagnosis: a `DifficultyGap` says the
    /// prover's chain is inconsistent, a `RootMismatch` says it is consistent
    /// but not the chain asked about.
    pub fn compute_root(&self) -> Result<MmrNode, MmrError> {
        if !self.leaf.is_leaf() {
            return Err(MmrError::Malformed("the proved node is not a single block"));
        }
        let mut node = self.leaf.clone();
        for (side, sibling) in &self.path {
            let (left, right) = match side {
                Side::Left => (sibling, &node),
                Side::Right => (&node, sibling),
            };
            if !MmrNode::difficulties_meet(left, right) {
                return Err(MmrError::DifficultyGap);
            }
            node = MmrNode::join(left, right).ok_or(MmrError::NotAdjacent {
                left_end: left.end_height,
                right_start: right.start_height,
            })?;
        }

        // Bag: everything left of our peak, our peak, everything right.
        let mut all: Vec<MmrNode> = Vec::with_capacity(
            self.peaks_left.len() + 1 + self.peaks_right.len(),
        );
        all.extend_from_slice(&self.peaks_left);
        all.push(node);
        all.extend_from_slice(&self.peaks_right);

        let mut iter = all.iter().rev();
        let mut acc = iter.next().expect("at least our own peak").clone();
        for peak in iter {
            if !MmrNode::difficulties_meet(peak, &acc) {
                return Err(MmrError::DifficultyGap);
            }
            acc = MmrNode::join(peak, &acc).ok_or(MmrError::NotAdjacent {
                left_end: peak.end_height,
                right_start: acc.start_height,
            })?;
        }
        Ok(acc)
    }

    /// Check this proof against a root commitment taken from a header.
    pub fn verify(&self, expected_root: B256) -> Result<MmrNode, MmrError> {
        let root = self.compute_root()?;
        if root.digest() != expected_root {
            return Err(MmrError::RootMismatch);
        }
        Ok(root)
    }
}

/// Build an MMR and the interior nodes needed to prove against it.
///
/// Separate from [`Mmr`] because the two have opposite storage postures: the
/// accumulator keeps peaks and nothing else, while a prover needs every
/// interior node it might be asked about. Keeping them apart stops a node
/// that only follows the chain from paying a prover's memory.
pub struct MmrProver {
    leaves: Vec<MmrNode>,
    /// Memo of interior nodes, keyed by `(offset, size)`.
    ///
    /// Without it [`MmrProver::subtree`] recomputes a subtree from its leaves
    /// on every call, and a proof asks for several — so serving one proof per
    /// leaf is quadratic in the number of leaves, each step a keccak over an
    /// RLP encoding. An MMR has fewer than `2n` interior nodes, so caching
    /// every one of them is linear in what the prover already holds.
    memo: std::cell::RefCell<std::collections::HashMap<(u64, u64), MmrNode>>,
}

impl MmrProver {
    pub fn new() -> Self {
        Self { leaves: Vec::new(), memo: Default::default() }
    }

    pub fn from_leaves(leaves: Vec<MmrNode>) -> Self {
        Self { leaves, memo: Default::default() }
    }

    pub fn push(&mut self, leaf: MmrNode) {
        self.leaves.push(leaf);
        self.memo.get_mut().clear();
    }

    pub fn leaves(&self) -> &[MmrNode] {
        &self.leaves
    }

    /// The accumulator over the leaves held.
    pub fn mmr(&self) -> Result<Mmr, MmrError> {
        let mut mmr = Mmr::new();
        for leaf in &self.leaves {
            mmr.append(leaf.clone())?;
        }
        Ok(mmr)
    }

    /// Prove the leaf at `index`, counting from the first block in the range.
    pub fn prove(&self, index: u64) -> Result<InclusionProof, MmrError> {
        let total = self.leaves.len() as u64;
        if index >= total {
            return Err(MmrError::LeafOutOfRange { index, leaves: total });
        }

        // Peak sizes are the set bits of the leaf count, largest first.
        let mut sizes: Vec<u64> = Vec::new();
        let mut remaining = total;
        while remaining > 0 {
            let size = 1u64 << (63 - remaining.leading_zeros());
            sizes.push(size);
            remaining -= size;
        }

        // Locate the peak holding `index`, and build the peaks either side.
        let mut offset = 0u64;
        let mut peaks_left = Vec::new();
        let mut peaks_right = Vec::new();
        let mut target: Option<(u64, u64)> = None; // (offset, size)
        for size in &sizes {
            if target.is_none() && index < offset + size {
                target = Some((offset, *size));
            } else if target.is_none() {
                peaks_left.push(self.subtree(offset, *size)?);
            } else {
                peaks_right.push(self.subtree(offset, *size)?);
            }
            offset += size;
        }
        let (peak_offset, peak_size) = target.ok_or(MmrError::Malformed("no peak holds the leaf"))?;

        // Walk down the peak collecting siblings, then reverse so the proof
        // reads deepest-first as the verifier consumes it.
        let mut path = Vec::new();
        let mut lo = peak_offset;
        let mut size = peak_size;
        while size > 1 {
            let half = size / 2;
            if index < lo + half {
                path.push((Side::Right, self.subtree(lo + half, half)?));
                size = half;
            } else {
                path.push((Side::Left, self.subtree(lo, half)?));
                lo += half;
                size = half;
            }
        }
        path.reverse();

        Ok(InclusionProof {
            leaf: self.leaves[index as usize].clone(),
            path,
            peaks_left,
            peaks_right,
        })
    }

    /// The node covering `size` leaves starting at `offset`.
    fn subtree(&self, offset: u64, size: u64) -> Result<MmrNode, MmrError> {
        if size == 1 {
            return Ok(self.leaves[offset as usize].clone());
        }
        if let Some(hit) = self.memo.borrow().get(&(offset, size)) {
            return Ok(hit.clone());
        }
        let half = size / 2;
        let left = self.subtree(offset, half)?;
        let right = self.subtree(offset + half, half)?;
        let node = MmrNode::join(&left, &right).ok_or(MmrError::NotAdjacent {
            left_end: left.end_height,
            right_start: right.start_height,
        })?;
        self.memo.borrow_mut().insert((offset, size), node.clone());
        Ok(node)
    }
}

impl Default for MmrProver {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A leaf for block `h`, with `uncles` credited uncles each of the same
    /// difficulty as the block itself.
    fn leaf(h: u64, difficulty: u64, uncles: u64) -> MmrNode {
        let own = U256::from(difficulty);
        MmrNode {
            commitment: keccak256(h.to_be_bytes()),
            start_height: h,
            end_height: h,
            earliest_timestamp: 1_600_000_000 + h * 30,
            latest_timestamp: 1_600_000_000 + h * 30,
            // What rskj adds to the parent's total: own difficulty plus every
            // credited uncle's.
            work: own.saturating_add(own.saturating_mul(U256::from(uncles))),
            difficulty_start: own,
            difficulty_next: own,
            uncle_count: uncles,
        }
    }

    /// RSKIP test case 9, ordering: the last leaf of `B_n`'s accumulator has
    /// `commitment == B_n.parentHash`.
    ///
    /// The property is what stops an accumulator being one block out of step,
    /// which no shape or membership test would catch -- every proof would
    /// still verify, against the wrong chain position.
    #[test]
    fn the_last_leaf_of_a_blocks_accumulator_is_its_parent() {
        use crate::types::header::{tests::standard_test_header, Header};

        // Three blocks, each naming the one before it.
        let mut headers: Vec<Header> = Vec::new();
        for number in 1u64..=3 {
            let parent_hash = headers.last().map(|h: &Header| h.hash()).unwrap_or_default();
            let mut h = standard_test_header();
            h.number = number;
            h.timestamp = 1_600_000_000 + number * 30;
            h.difficulty = U256::from(1000 + number);
            h.parent_hash = parent_hash;
            headers.push(h);
        }

        // B_3's accumulator covers B_1 and B_2: a block cannot commit to
        // itself, because its own hash is the leaf.
        let mut mmr = Mmr::new();
        for (i, h) in headers.iter().take(2).enumerate() {
            let child_difficulty = headers[i + 1].difficulty;
            mmr.append(MmrNode::for_block(
                h.hash(),
                h,
                h.difficulty,
                0,
                child_difficulty,
            ))
            .unwrap();
        }

        let last = MmrNode::for_block(
            headers[1].hash(),
            &headers[1],
            headers[1].difficulty,
            0,
            headers[2].difficulty,
        );
        assert_eq!(last.commitment, headers[2].parent_hash);
        assert_eq!(mmr.leaves(), 2);
        assert_eq!(mmr.root().unwrap().end_height, headers[2].number - 1);
    }

    /// The leaf takes the contribution it is given rather than recomputing it,
    /// so a block crediting uncles weighs more than its own difficulty.
    #[test]
    fn a_leaf_carries_the_contribution_it_is_given() {
        use crate::types::header::tests::standard_test_header;
        let mut h = standard_test_header();
        h.number = 7;
        h.timestamp = 1_600_000_210;
        h.difficulty = U256::from(1000);
        let node = MmrNode::for_block(h.hash(), &h, U256::from(2500), 2, U256::from(1100));
        assert!(node.is_leaf());
        assert_eq!(node.start_height, 7);
        assert_eq!(node.end_height, 7);
        assert_eq!(node.work, U256::from(2500));
        assert_eq!(node.difficulty_start, U256::from(1000));
        assert_eq!(node.difficulty_next, U256::from(1100));
        assert_eq!(node.uncle_count, 2);
        assert_eq!(node.earliest_timestamp, node.latest_timestamp);
    }

    #[test]
    fn a_node_survives_a_round_trip_through_its_consensus_encoding() {
        for node in chain(5) {
            assert_eq!(MmrNode::decode(&node.encode()).unwrap(), node);
        }
        // An internal node too, whose fields are aggregates rather than a
        // single block's.
        let joined = MmrNode::join(&leaf(0, 1000, 0), &leaf(1, 1000, 2)).unwrap();
        assert_eq!(MmrNode::decode(&joined.encode()).unwrap(), joined);
    }

    #[test]
    fn a_node_encoding_with_a_tenth_field_is_refused() {
        let node = leaf(0, 1000, 0);
        let mut bytes = node.encode();
        bytes.push(0x80);
        bytes[0] += 1; // widen the list header to cover the extra item
        assert!(MmrNode::decode(&bytes).is_err());
    }

    /// A checkpoint restores the accumulator exactly, at every peak shape.
    ///
    /// The sweep runs over leaf counts 0 to 40 because the peak set changes
    /// shape with the binary expansion of the count, and a codec that happens
    /// to work at a power of two can still be wrong at 11.
    #[test]
    fn a_checkpoint_restores_the_accumulator_at_every_shape() {
        for n in 0..=40u64 {
            let mut mmr = Mmr::new();
            for leaf in chain(n) {
                mmr.append(leaf).unwrap();
            }
            let restored = Mmr::decode_peaks(&mmr.encode_peaks()).unwrap();
            assert_eq!(restored.peaks(), mmr.peaks(), "peaks differ at {n} leaves");
            assert_eq!(restored.leaves(), n);
            assert_eq!(restored.root(), mmr.root());
        }
    }

    /// Rebuilding forward from a checkpoint reaches the same root as never
    /// having stopped. This is what a node does after a reorg, and what lets
    /// it hold peaks rather than the tree.
    #[test]
    fn rebuilding_from_a_checkpoint_reaches_the_same_root() {
        let leaves = chain(100);
        let mut straight = Mmr::new();
        for leaf in leaves.iter().cloned() {
            straight.append(leaf).unwrap();
        }

        for checkpoint_at in [0usize, 1, 37, 64, 99] {
            let mut mmr = Mmr::new();
            for leaf in leaves.iter().take(checkpoint_at).cloned() {
                mmr.append(leaf).unwrap();
            }
            let mut resumed = Mmr::decode_peaks(&mmr.encode_peaks()).unwrap();
            for leaf in leaves.iter().skip(checkpoint_at).cloned() {
                resumed.append(leaf).unwrap();
            }
            assert_eq!(
                resumed.root_commitment(),
                straight.root_commitment(),
                "resuming at {checkpoint_at} diverged"
            );
        }
    }

    /// A checkpoint comes off disk, so decoding enforces the shape rather
    /// than trusting it. Peaks that do not meet end to end, or that do not
    /// descend in size, describe no MMR; appending to either would produce
    /// roots that verify against nothing.
    #[test]
    fn peaks_that_are_not_an_accumulator_are_refused() {
        let encode = |peaks: &[MmrNode]| {
            let items: Vec<Vec<u8>> = peaks.iter().map(|p| p.encode()).collect();
            let payload_length = items.iter().map(|i| i.len()).sum();
            let mut out = Vec::new();
            RlpHeader { list: true, payload_length }.encode(&mut out);
            for i in items {
                out.extend_from_slice(&i);
            }
            out
        };

        // A gap: the second peak starts two past where the first ends.
        let gapped = vec![
            MmrNode::join(&leaf(0, 1000, 0), &leaf(1, 1000, 1)).unwrap(),
            leaf(3, 1000, 0),
        ];
        assert!(matches!(
            Mmr::decode_peaks(&encode(&gapped)),
            Err(MmrError::NotAdjacent { .. })
        ));

        // Ascending sizes: two adjacent peaks of one leaf each would have
        // been joined, and a small peak before a large one never occurs.
        let ascending = vec![
            leaf(0, 1000, 0),
            MmrNode::join(&leaf(1, 1000, 1), &leaf(2, 1000, 2)).unwrap(),
        ];
        assert!(matches!(
            Mmr::decode_peaks(&encode(&ascending)),
            Err(MmrError::MalformedCheckpoint)
        ));

        // Equal sizes, for the same reason.
        let equal = vec![leaf(0, 1000, 0), leaf(1, 1000, 1)];
        assert!(matches!(
            Mmr::decode_peaks(&encode(&equal)),
            Err(MmrError::MalformedCheckpoint)
        ));

        // Not a list, and truncated bytes.
        assert!(Mmr::decode_peaks(&[0x80]).is_err());
        let good = encode(&[leaf(0, 1000, 0)]);
        assert!(Mmr::decode_peaks(&good[..good.len() - 1]).is_err());
    }

    fn chain(n: u64) -> Vec<MmrNode> {
        (0..n).map(|h| leaf(h, 1000, h % 3)).collect()
    }

    fn prover(n: u64) -> MmrProver {
        MmrProver::from_leaves(chain(n))
    }

    #[test]
    fn an_empty_range_has_no_root() {
        assert!(Mmr::new().root().is_none());
        assert!(Mmr::new().root_commitment().is_none());
    }

    /// Peak sizes are the set bits of the leaf count. This is the shape
    /// invariant everything else rests on, so it is asserted directly rather
    /// than inferred from proofs passing.
    #[test]
    fn peaks_are_the_binary_expansion_of_the_leaf_count() {
        for n in 1u64..=64 {
            let mmr = prover(n).mmr().unwrap();
            let sizes: Vec<u64> = mmr.peaks().iter().map(|p| p.leaves()).collect();
            let expected: Vec<u64> = {
                let mut v = Vec::new();
                let mut r = n;
                while r > 0 {
                    let s = 1u64 << (63 - r.leading_zeros());
                    v.push(s);
                    r -= s;
                }
                v
            };
            assert_eq!(sizes, expected, "n={n}");
            assert_eq!(mmr.leaves(), n);
        }
    }

    /// **The test that matters: every leaf proves, at every tree shape.**
    ///
    /// Shapes with one peak (powers of two) and shapes with many are
    /// structurally different walks, so sweeping n catches a bagging error
    /// that a single size would not.
    #[test]
    fn every_leaf_proves_against_the_root() {
        for n in 1u64..=40 {
            let p = prover(n);
            let root = p.mmr().unwrap().root_commitment().unwrap();
            for i in 0..n {
                let proof = p.prove(i).expect("leaf in range");
                let verified = proof
                    .verify(root)
                    .unwrap_or_else(|e| panic!("n={n} leaf={i}: {e}"));
                assert_eq!(verified.start_height, 0);
                assert_eq!(verified.end_height, n - 1);
            }
        }
    }

    /// **The root carries this chain's work, uncles included.**
    ///
    /// This is the whole reason the node differs from FlyClient's and from
    /// ZIP-221's. A trunk-only aggregate would give `n * 1000`; the chain's
    /// own total difficulty counts each credited uncle too, and that is the
    /// number a light client must be given.
    #[test]
    fn the_root_aggregates_work_including_uncle_difficulty() {
        let n = 30u64;
        let p = prover(n);
        let root = p.mmr().unwrap().root().unwrap();

        let trunk_only = U256::from(1000u64) * U256::from(n);
        let expected: U256 = chain(n).iter().fold(U256::ZERO, |a, l| a + l.work);

        assert!(
            expected > trunk_only,
            "the fixture must credit some uncles, or this proves nothing"
        );
        assert_eq!(root.work, expected);
        assert_eq!(root.uncle_count, chain(n).iter().map(|l| l.uncle_count).sum::<u64>());
    }

    /// A leaf the tree does not hold must not verify, however well-formed.
    #[test]
    fn a_leaf_from_another_chain_does_not_verify() {
        let p = prover(16);
        let root = p.mmr().unwrap().root_commitment().unwrap();
        let mut proof = p.prove(7).unwrap();

        proof.leaf.commitment = keccak256(b"a different block");
        assert_eq!(proof.verify(root), Err(MmrError::RootMismatch));
    }

    /// Nor may its claimed work be inflated.
    ///
    /// The attack this rules out is the one the structure exists to stop: a
    /// prover claiming more work than its chain did. Every ancestor's work
    /// feeds the root, so raising a leaf's work changes the root and the
    /// proof stops verifying.
    #[test]
    fn inflating_a_leafs_work_breaks_the_proof() {
        let p = prover(16);
        let root = p.mmr().unwrap().root_commitment().unwrap();
        let mut proof = p.prove(3).unwrap();

        proof.leaf.work = proof.leaf.work * U256::from(1_000_000u64);
        assert_eq!(proof.verify(root), Err(MmrError::RootMismatch));
    }

    /// A sibling covering the wrong range is rejected as a gap, not as a
    /// hash mismatch — so the failure says which thing was wrong.
    #[test]
    fn a_proof_over_a_gap_is_refused_before_the_hash_is_checked() {
        let p = prover(8);
        let root = p.mmr().unwrap().root_commitment().unwrap();
        let mut proof = p.prove(0).unwrap();

        // Shift the first sibling off its range.
        proof.path[0].1.start_height += 5;
        proof.path[0].1.end_height += 5;
        assert!(matches!(
            proof.verify(root),
            Err(MmrError::NotAdjacent { .. })
        ));
    }

    /// FlyClient's check 2: difficulty must meet at a join.
    #[test]
    fn a_difficulty_discontinuity_is_refused() {
        let p = prover(8);
        let root = p.mmr().unwrap().root_commitment().unwrap();
        let mut proof = p.prove(0).unwrap();

        proof.path[0].1.difficulty_start = U256::from(999_999u64);
        assert_eq!(proof.verify(root), Err(MmrError::DifficultyGap));
    }

    /// Appending out of order is refused rather than producing a root that
    /// commits to a sequence no chain ever had.
    #[test]
    fn a_gap_in_the_appended_run_is_refused() {
        let mut mmr = Mmr::new();
        mmr.append(leaf(0, 1000, 0)).unwrap();
        mmr.append(leaf(1, 1000, 0)).unwrap();
        assert_eq!(
            mmr.append(leaf(3, 1000, 0)),
            Err(MmrError::OutOfOrder { expected: 2, got: 3 })
        );
    }

    #[test]
    fn appending_an_internal_node_is_refused() {
        let mut mmr = Mmr::new();
        let joined = MmrNode::join(&leaf(0, 1000, 0), &leaf(1, 1000, 0)).unwrap();
        assert!(mmr.append(joined).is_err());
    }

    /// **Rewinding leaves exactly the tree that never saw the dropped
    /// blocks.** A reorg must not leave a trace in the accumulator, or two
    /// nodes that agree on the chain would disagree on its commitment.
    #[test]
    fn rewinding_a_reorg_matches_a_tree_built_without_the_dropped_blocks() {
        let full = chain(21);
        for keep in 1u64..=21 {
            let rewound = Mmr::rewind_to(&full, keep).unwrap();
            let fresh = MmrProver::from_leaves(full[..keep as usize].to_vec())
                .mmr()
                .unwrap();
            assert_eq!(rewound, fresh, "keep={keep}");
            assert_eq!(rewound.root_commitment(), fresh.root_commitment());
        }
    }

    /// Two different chains must not share a commitment.
    #[test]
    fn a_different_chain_gives_a_different_root() {
        let a = MmrProver::from_leaves(chain(20)).mmr().unwrap();
        let mut other = chain(20);
        other[11].difficulty_start = U256::from(1001u64);
        let b = MmrProver::from_leaves(other).mmr().unwrap();
        assert_ne!(a.root_commitment(), b.root_commitment());
    }

    /// Domain separation: an MMR node digest must not collide with a bare
    /// keccak of its own encoding, which is what every other commitment on
    /// this chain looks like.
    #[test]
    fn node_digests_are_domain_separated() {
        let n = leaf(5, 1000, 1);
        assert_ne!(n.digest(), keccak256(n.encode()));
    }

    #[test]
    fn a_leaf_out_of_range_is_named_as_such() {
        let p = prover(8);
        assert_eq!(
            p.prove(8),
            Err(MmrError::LeafOutOfRange { index: 8, leaves: 8 })
        );
    }

    /// The checkpoint round-trips: a node can store its peaks and rebuild.
    #[test]
    fn peaks_are_a_sufficient_checkpoint() {
        let mmr = prover(37).mmr().unwrap();
        let restored = Mmr::from_peaks(mmr.peaks().to_vec());
        assert_eq!(restored.root_commitment(), mmr.root_commitment());
        assert_eq!(restored.leaves(), 37);
        assert_eq!(restored.next_height(), Some(37));
    }
}

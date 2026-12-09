//! FlyClient's check 3, adapted to a chain that adjusts difficulty every
//! block.
//!
//! # The problem
//!
//! A difficulty MMR node claims an aggregate: *these `n` blocks spanned this
//! much time, started at this difficulty, ended needing that one, and did
//! this much work.* [`MmrNode::check_join`] establishes that a parent is the
//! arithmetic combination of its children, and
//! [`MmrNode::difficulties_meet`] that difficulty is continuous at the join.
//! Neither asks whether the aggregate is **reachable** — whether any legal
//! sequence of difficulty transitions produces it.
//!
//! Without that, a prover can mint work. It hands over a subtree claiming an
//! enormous `work` for a modest `difficulty_start` and `difficulty_next`, and
//! every structural check passes, because the structural checks only verify
//! that the claim was summed consistently, not that it could have happened.
//!
//! FlyClient's Definition 7 closes this with a case analysis keyed to
//! Bitcoin's epochs:
//!
//! > If the node is within an epoch, i.e., below level log2(m), ensure that
//! > the difficulty and weight are consistent with the epoch's difficulty.
//!
//! and bounds the attainable weight by *"first raising the difficulty by the
//! dampening factor τ and then lowering it over a set of epochs by 1/τ such
//! that the next difficulty target is D_next."*
//!
//! **Rootstock has no epochs.** `DifficultyRule` recalculates every block, so
//! there is no level below which difficulty is constant, no boundary to
//! detect, and nothing for the case analysis to case on. It does not simplify
//! — it evaporates, and with it the only check standing between a verifier
//! and a minted-work subtree.
//!
//! # The adaptation
//!
//! Per-block adjustment turns out to give a *better* handle than epochs, not
//! a worse one, because the step is small, multiplicative and bounded:
//!
//! ```text
//! D_child = D_parent ± D_parent / divisor        (divisor = 400 on mainnet)
//! ```
//!
//! with the sign decided by whether the block arrived before or after
//! `(1 + uncle_count) · duration_limit` seconds.
//!
//! That yields one asymmetry, and the whole check rests on it:
//!
//! > **Raising difficulty is cheap in time. Lowering it is not.**
//!
//! An up-step needs a block that arrived *early* — `delta < calcDur` — which
//! costs as little as zero seconds. A down-step needs one that arrived
//! *late* — `delta > calcDur` — which costs strictly more than
//! `(1 + uncle_count) · duration_limit` seconds, and `uncle_count ≥ 0`, so
//! more than `duration_limit` seconds at the very least.
//!
//! So a prover can climb as fast as it likes, but it must **climb back down**
//! to the `difficulty_next` it declared, and descending burns wall-clock time
//! that the node's own `earliest_timestamp` and `latest_timestamp` have
//! already committed to. The time span is therefore a budget for descent, and
//! a budget for descent is a ceiling on the peak:
//!
//! ```text
//! descents_available = span / (duration_limit + 1)
//! peak ≤ difficulty_next · (divisor / (divisor − 1)) ^ descents_available
//! ```
//!
//! together with the trivial climb limit `peak ≤ difficulty_start ·
//! ((divisor + 1) / divisor) ^ (n − 1)`. The work a subtree can claim is then
//! bounded by its block count times that peak.
//!
//! No logarithms, no epoch bookkeeping, and `O(log span)` arithmetic.
//!
//! # How tight it is, and where
//!
//! Tightest exactly where FlyClient samples hardest. On mainnet
//! (`divisor = 400`, `duration_limit = 14`):
//!
//! | subtree | span | descents | peak bound |
//! |---|---|---|---|
//! | 16 blocks | ~224 s | 14 | **1.04×** `difficulty_next` |
//! | 1,024 blocks | ~4 h | 956 | ~11× |
//! | 2²⁰ blocks | ~5 months | ~10⁶ | unbounded |
//!
//! That gradient is the right shape. The paper's own argument is that an
//! adversary forking near the tip has few blocks to fabricate and must
//! therefore be caught by dense sampling there; near the tip is also where
//! subtrees are small and this bound is strongest. Over a span of months,
//! difficulty genuinely can go anywhere, and a check claiming otherwise would
//! be wrong rather than strict.
//!
//! # Soundness direction
//!
//! Every rounding here is chosen to **over**-estimate the attainable peak and
//! **under**-estimate the floor, so the check errs toward accepting a chain
//! it cannot bound rather than rejecting a legal one. A consensus check that
//! rejects a legal chain is a fork; one that accepts an illegal subtree
//! merely fails to catch it, and the sampling protocol gets another chance at
//! the next node. The two failures are not symmetric and are not treated as
//! though they were.
//!
//! The upper bound is the security-critical one: an adversary wants to claim
//! *more* work than it did. Understating a subtree's work hurts the prover,
//! so the lower bound is a consistency check rather than a defence.

use super::mmr::{MmrError, MmrNode};
use alloy_primitives::U256;

/// The chain parameters this check needs, as consensus has them at the
/// heights a node covers.
///
/// Taken as an explicit struct rather than read from `ChainConfig` because
/// the values are height-dependent — `divisor` changes at papyrus200
/// (RSKIP-156, 50 → 400) and differs on regtest — and a verifier checking a
/// historical subtree needs the parameters that were in force *then*. Passing
/// them in makes that the caller's problem, visibly, instead of hiding a
/// wrong answer inside a lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DifficultyModel {
    /// `Constants.getDifficultyBoundDivisor`: 400 on mainnet after
    /// papyrus200, 50 before, 2,048 on regtest.
    pub divisor: u64,
    /// `duration_limit`: 14 s on mainnet and testnet, 10 s on regtest.
    pub duration_limit: u64,
    /// The difficulty floor in force, which no block may fall below.
    pub min_difficulty: U256,
}

impl DifficultyModel {
    /// Mainnet after papyrus200.
    pub fn mainnet(min_difficulty: U256) -> Self {
        Self { divisor: 400, duration_limit: 14, min_difficulty }
    }
}

/// How far a bound may be pushed before it stops constraining anything.
///
/// Above this the multiply into a work bound would overflow, and a difficulty
/// this large has never existed on any chain. Saturating here makes the check
/// vacuous for very large subtrees, which is the honest answer rather than a
/// convenient one.
const BOUND_CEILING: U256 = U256::from_limbs([0, 0, 0, 1 << 48]);

/// Why an aggregate could not have happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Infeasible {
    /// `difficulty_next` cannot be reached from `difficulty_start` in the
    /// number of blocks the node covers, at one bounded step per block.
    Unreachable { start: U256, next: U256, blocks: u64 },
    /// The claimed work exceeds what the attainable peak difficulty allows.
    WorkTooHigh { claimed: U256, ceiling: U256 },
    /// The claimed work is below what the attainable floor requires.
    WorkTooLow { claimed: U256, floor: U256 },
    /// Timestamps run backwards across the subtree.
    TimeRunsBackwards,
}

impl std::fmt::Display for Infeasible {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable { start, next, blocks } => write!(
                f,
                "difficulty {next} is not reachable from {start} in {blocks} blocks"
            ),
            Self::WorkTooHigh { claimed, ceiling } => {
                write!(f, "claimed work {claimed} exceeds the attainable ceiling {ceiling}")
            }
            Self::WorkTooLow { claimed, floor } => {
                write!(f, "claimed work {claimed} is below the attainable floor {floor}")
            }
            Self::TimeRunsBackwards => write!(f, "the subtree's timestamps run backwards"),
        }
    }
}

/// `base · (num/den)^exp`, saturating at [`BOUND_CEILING`], rounding **up**.
///
/// Rounding up is what makes this usable as an upper bound: a division that
/// truncated would understate the attainable peak and could reject a legal
/// chain. Exits early once the ceiling is reached, so a huge `exp` costs a
/// handful of iterations rather than `exp` of them.
fn scale_up(base: U256, num: u64, den: u64, exp: u64) -> U256 {
    let num = U256::from(num);
    let den = U256::from(den);
    let mut acc = base;
    for _ in 0..exp {
        if acc >= BOUND_CEILING {
            return BOUND_CEILING;
        }
        let scaled = acc.saturating_mul(num);
        // Ceiling division: (x + den - 1) / den.
        acc = (scaled.saturating_add(den - U256::from(1u64))) / den;
    }
    acc.min(BOUND_CEILING)
}

/// `base · (num/den)^exp` rounding **down**, for a lower bound, with a floor.
fn scale_down(base: U256, num: u64, den: u64, exp: u64, floor: U256) -> U256 {
    let num = U256::from(num);
    let den = U256::from(den);
    let mut acc = base;
    for _ in 0..exp {
        if acc <= floor {
            return floor;
        }
        acc = acc.saturating_mul(num) / den;
    }
    acc.max(floor)
}

/// How many descending steps the subtree's time span could have paid for.
///
/// A down-step requires `delta > (1 + uncle_count) · duration_limit`, so at
/// minimum `duration_limit + 1` seconds. Uncles only make a descent more
/// expensive, so ignoring them is the conservative direction: it over-counts
/// the descents available and therefore over-estimates the peak.
fn descents_affordable(model: &DifficultyModel, span_seconds: u64) -> u64 {
    span_seconds / (model.duration_limit + 1)
}

/// The highest difficulty any block in this subtree could have carried.
///
/// Two independent ceilings, whichever is lower:
///
/// 1. **Climb limit.** Starting at `difficulty_start`, one up-step per block,
///    over `n - 1` transitions.
/// 2. **Descent budget.** Whatever peak was reached, the chain had to come
///    back down to `difficulty_next`, and the span pays for only so many
///    down-steps.
///
/// The second is what makes this check bite, and it is the piece that has no
/// counterpart in FlyClient's epoch analysis.
pub fn peak_ceiling(node: &MmrNode, model: &DifficultyModel) -> U256 {
    let blocks = node.leaves();
    let d = model.divisor;

    let climb = scale_up(node.difficulty_start, d + 1, d, blocks.saturating_sub(1));

    let span = node.latest_timestamp.saturating_sub(node.earliest_timestamp);
    let descents = descents_affordable(model, span);
    // One extra step of headroom, and it must be an *inverse down-step*.
    //
    // `difficulty_next` belongs to the block after this subtree, so the last
    // in-subtree block sits one step away. The largest that block can be is
    // reached when that step was a descent, and undoing a descent means
    // multiplying by `d/(d-1)` -- not by `(d+1)/d`. The two are not
    // inverses: `(d+1)/d · (d-1)/d = (d²-1)/d² < 1`.
    //
    // Using the up-step ratio here under-estimates by that factor, which for
    // d = 400 is 0.0006%: small enough to pass for rounding, large enough to
    // reject an honest all-descending chain. In consensus that is a fork.
    // It was caught by a two-block subtree whose own `difficulty_start`
    // came out above its peak ceiling -- an impossibility that says the
    // bound, not the chain, was wrong.
    let from_descent = scale_up(node.difficulty_next, d, d - 1, descents + 1);

    climb.min(from_descent)
}

/// The floor that actually binds this subtree.
///
/// Not simply `model.min_difficulty`. `calculate_expected_difficulty`
/// returns `parent.difficulty` **before** applying the clamp when
/// `sign == 0` -- that is, when a block arrives exactly `calcDur` seconds
/// after its parent -- so a chain already sitting below the minimum stays
/// there rather than being pulled up. Only the two stepping paths clamp.
///
/// A check that assumed the minimum always binds would therefore reject a
/// legal chain, which is a fork. Taking the lower of the two is the
/// conservative reading and costs nothing on a chain above the floor, which
/// is every real one.
fn effective_floor(node: &MmrNode, model: &DifficultyModel) -> U256 {
    model.min_difficulty.min(node.difficulty_start)
}

/// The lowest difficulty any block in this subtree could have carried.
pub fn trough_floor(node: &MmrNode, model: &DifficultyModel) -> U256 {
    let blocks = node.leaves();
    let d = model.divisor;
    scale_down(
        node.difficulty_start,
        d - 1,
        d,
        blocks.saturating_sub(1),
        effective_floor(node, model),
    )
}

/// Whether `difficulty_next` is reachable from `difficulty_start` at one
/// bounded step per block.
fn reachable(node: &MmrNode, model: &DifficultyModel) -> bool {
    let d = model.divisor;
    // `leaves()` transitions: `n - 1` inside the subtree, plus the one into
    // the block that follows it, whose difficulty is `difficulty_next`.
    let steps = node.leaves();
    let ceiling = scale_up(node.difficulty_start, d + 1, d, steps);
    let floor = scale_down(node.difficulty_start, d - 1, d, steps, effective_floor(node, model));
    node.difficulty_next <= ceiling && node.difficulty_next >= floor
}

/// Sum of a geometric run `base, base·r, …, base·r^(count-1)` where
/// `r = num/den > 1`, rounding up.
///
/// Computed as `den/(num-den) · (base·r^count − base)`, which avoids ever
/// forming `r^count` on its own — starting a ratio power from 1 in integer
/// arithmetic truncates to nothing and loses the whole series. Scaling the
/// base through the power keeps every bit.
fn geometric_sum_up(base: U256, num: u64, den: u64, count: u64) -> U256 {
    if count == 0 {
        return U256::ZERO;
    }
    debug_assert!(num > den);
    let end = scale_up(base, num, den, count);
    let span = end.saturating_sub(base);
    // Multiplier is den/(num-den); for r=(d+1)/d that is d, for ρ=d/(d-1) it
    // is d-1.
    span.saturating_mul(U256::from(den / (num - den)))
}

/// **The attainable work of a subtree, bounded position by position.**
///
/// [`peak_ceiling`] gives the highest difficulty *any* block could have
/// carried, and charging every block at it — `n · peak` — is sound but
/// wasteful: a chain cannot be at its peak throughout, because it has to
/// climb there and descend afterwards, and the blocks spent climbing and
/// descending are demonstrably lower.
///
/// Each position `i ∈ 1..=n` has its own ceiling, the lesser of:
///
/// ```text
/// climb_i   = difficulty_start · ((d+1)/d)^(i−1)
/// descent_i = difficulty_next · ((d+1)/d) · (d/(d−1))^min(B, n−i)
/// ```
///
/// — how high it could have got from the start, and how high it can be and
/// still reach `difficulty_next` within the descents the time span affords.
/// `climb_i` rises with `i`, `descent_i` falls, so they cross exactly once
/// and the sum of their minimum is two geometric runs meeting at the
/// crossover. That sum *is* the tent FlyClient describes — rise to a peak,
/// fall to the declared endpoint — obtained without ever having to find the
/// tent's apex explicitly.
///
/// Cost is `O(log n)` crossover probes, each `O(log span)`.
///
/// Uncle difficulty is added at the peak rather than per position: an uncle
/// is a near-sibling of the block that credits it, so its own difficulty is
/// within a step or two of its nephew's, and the subtree's peak bounds it.
pub fn work_ceiling(node: &MmrNode, model: &DifficultyModel) -> U256 {
    let n = node.leaves();
    let d = model.divisor;
    let span = node.latest_timestamp.saturating_sub(node.earliest_timestamp);
    let budget = descents_affordable(model, span);

    // The step from the subtree's last block out to `difficulty_next` lies
    // outside the span, so it is headroom rather than budgeted descent --
    // and it is undone with `d/(d-1)`, the inverse of a down-step. See
    // `peak_ceiling` for why the up-step ratio is the wrong inverse.
    let endpoint = scale_up(node.difficulty_next, d, d - 1, 1);

    let climb_at = |i: u64| scale_up(node.difficulty_start, d + 1, d, i - 1);
    let descent_at = |i: u64| scale_up(endpoint, d, d - 1, budget.min(n - i));

    // Largest k with climb_k ≤ descent_k; 0 when the climb bound never wins.
    let (mut lo, mut hi) = (0u64, n);
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if climb_at(mid) <= descent_at(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let k = lo;

    // Positions 1..=k, bounded by the climb.
    let climbing = geometric_sum_up(node.difficulty_start, d + 1, d, k);

    // Positions k+1..=n, bounded by the descent. With j = n − i running
    // n−k−1 down to 0, the run is `endpoint · ρ^min(B, j)`: geometric while
    // j ≤ B, then flat at the cap.
    let j_max = n.saturating_sub(k).saturating_sub(1);
    let descending = if n > k {
        if j_max <= budget {
            geometric_sum_up(endpoint, d, d - 1, j_max + 1)
        } else {
            let geometric = geometric_sum_up(endpoint, d, d - 1, budget + 1);
            let capped = scale_up(endpoint, d, d - 1, budget)
                .saturating_mul(U256::from(j_max - budget));
            geometric.saturating_add(capped)
        }
    } else {
        U256::ZERO
    };

    let blocks = climbing.saturating_add(descending);
    let uncles = peak_ceiling(node, model).saturating_mul(U256::from(node.uncle_count));
    blocks.saturating_add(uncles)
}

/// FlyClient's check 3 for a per-block-adjustment chain.
///
/// Establishes that the node's `(span, difficulty_start, difficulty_next,
/// work, uncle_count)` could have arisen from some legal run of blocks.
/// Cheap, `O(log span)`, and sound in the direction that matters — see the
/// module note on which way the rounding goes.
///
/// A leaf is accepted without a work bound: a single block's work is its own
/// difficulty plus its uncles', and bounding that needs the uncle headers
/// rather than an aggregate argument. Leaves are checked by the ordinary
/// header rules wherever the verifier holds the header.
pub fn check_feasible(node: &MmrNode, model: &DifficultyModel) -> Result<(), Infeasible> {
    if node.latest_timestamp < node.earliest_timestamp {
        return Err(Infeasible::TimeRunsBackwards);
    }
    if node.is_leaf() {
        return Ok(());
    }
    if !reachable(node, model) {
        return Err(Infeasible::Unreachable {
            start: node.difficulty_start,
            next: node.difficulty_next,
            blocks: node.leaves(),
        });
    }

    // Work is the sum over blocks of (own difficulty + credited uncle
    // difficulty), bounded position by position rather than charging every
    // block at the subtree's peak.
    let ceiling = work_ceiling(node, model);
    if node.work > ceiling {
        return Err(Infeasible::WorkTooHigh { claimed: node.work, ceiling });
    }

    // `uncle_count` is committed in the node, so each uncle it counts did
    // carry at least the floor difficulty.
    let units = U256::from(node.leaves().saturating_add(node.uncle_count));
    let floor = trough_floor(node, model).saturating_mul(units);
    if node.work < floor {
        return Err(Infeasible::WorkTooLow { claimed: node.work, floor });
    }

    Ok(())
}

/// [`check_feasible`], as an [`MmrError`] for the proof path.
pub fn check_feasible_in_proof(
    node: &MmrNode,
    model: &DifficultyModel,
) -> Result<(), MmrError> {
    check_feasible(node, model).map_err(|e| MmrError::Infeasible(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ChainConfig;
    use crate::types::mmr::{MmrNode, MmrProver};
    use crate::validation::difficulty::DifficultyRule;
    use alloy_primitives::{keccak256, B256};
    use std::sync::Arc;

    fn model(cfg: &ChainConfig) -> DifficultyModel {
        DifficultyModel::mainnet(cfg.min_difficulty)
    }

    /// Build a run of blocks with the **real** adjustment rule, and turn each
    /// into an MMR leaf the way a node would.
    ///
    /// `pattern` supplies, per block, the seconds since its parent and the
    /// uncle count — so a caller can drive the chain fast, slow, or in bursts
    /// and see that the feasibility bound survives all of it.
    fn simulate(
        cfg: &Arc<ChainConfig>,
        start_height: u64,
        count: u64,
        mut pattern: impl FnMut(u64) -> (u64, u64),
    ) -> Vec<MmrNode> {
        let rule = DifficultyRule { config: cfg.clone() };
        let blank = |number: u64, timestamp: u64, difficulty: U256| crate::types::header::Header {
            parent_hash: B256::ZERO,
            ommers_hash: B256::ZERO,
            beneficiary: Default::default(),
            state_root: B256::ZERO,
            transactions_root: B256::ZERO,
            receipts_root: B256::ZERO,
            logs_bloom: Default::default(),
            extension_data: None,
            difficulty,
            number,
            gas_limit: U256::from(1_000_000u64),
            gas_used: 0,
            timestamp,
            extra_data: Default::default(),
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
        };
        let mut parent = blank(
            start_height - 1,
            1_600_000_000,
            U256::from(20_000_000_000_000_000u64),
        );

        let mut leaves = Vec::new();
        for i in 0..count {
            let (delta, uncles) = pattern(i);
            let number = start_height + i;
            let timestamp = parent.timestamp + delta;
            let difficulty = rule.difficulty_for_child(&parent, number, timestamp, uncles);

            let mut child = parent.clone();
            child.number = number;
            child.timestamp = timestamp;
            child.difficulty = difficulty;
            child.uncle_count = uncles;

            // What rskj adds to the parent's total: own difficulty plus each
            // credited uncle's. An uncle is a near-sibling, so its difficulty
            // is its nephew's to within a step or two; using the block's own
            // is the realistic approximation.
            let work = difficulty.saturating_mul(U256::from(1 + uncles));

            // `difficulty_next` is what the block after this one must carry.
            // A node building the MMR knows it only once that block exists,
            // which is exactly the ordering the commitment already has.
            leaves.push(MmrNode {
                commitment: keccak256(number.to_be_bytes()),
                start_height: number,
                end_height: number,
                earliest_timestamp: timestamp,
                latest_timestamp: timestamp,
                work,
                difficulty_start: difficulty,
                difficulty_next: difficulty, // patched below
                uncle_count: uncles,
            });
            parent = child;
        }

        // Patch each leaf's `difficulty_next` to its successor's difficulty,
        // and the last one to what the next block would carry.
        for i in 0..leaves.len().saturating_sub(1) {
            leaves[i].difficulty_next = leaves[i + 1].difficulty_start;
        }
        if let Some(last) = leaves.last_mut() {
            last.difficulty_next = last.difficulty_start;
        }
        leaves
    }

    /// Every internal node of a tree built over `leaves` must pass.
    fn assert_all_feasible(leaves: &[MmrNode], m: &DifficultyModel, label: &str) {
        let prover = MmrProver::from_leaves(leaves.to_vec());
        let mmr = prover.mmr().expect("builds");
        // Walk every node the verifier could ever be handed: each proof path
        // and the peaks.
        for i in 0..leaves.len() as u64 {
            let proof = prover.prove(i).expect("in range");
            for (_, sibling) in &proof.path {
                if let Err(e) = check_feasible(sibling, m) {
                    panic!("{label}: a legally-built subtree was rejected: {e}");
                }
            }
            for p in proof.peaks_left.iter().chain(proof.peaks_right.iter()) {
                if let Err(e) = check_feasible(p, m) {
                    panic!("{label}: a legally-built peak was rejected: {e}");
                }
            }
        }
        if let Some(root) = mmr.root() {
            if let Err(e) = check_feasible(&root, m) {
                panic!("{label}: a legally-built root was rejected: {e}");
            }
        }
    }

    /// **The soundness test, and the one that decides whether this is safe to
    /// put in consensus.**
    ///
    /// A check that rejects a legal chain is a fork. So the chains here are
    /// not hand-built aggregates — they are generated by `DifficultyRule`
    /// itself, the same code consensus runs, across block patterns chosen to
    /// stress the bound: steady, maximally fast, maximally slow, bursty, and
    /// heavily uncled.
    #[test]
    fn a_chain_built_by_the_real_rule_is_never_called_infeasible() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let base = 5_000_000u64; // comfortably past papyrus200

        // Steady at the target rate.
        assert_all_feasible(&simulate(&cfg, base, 64, |_| (14, 0)), &m, "steady");

        // As fast as blocks can come: every step is an up-step.
        assert_all_feasible(&simulate(&cfg, base, 64, |_| (0, 0)), &m, "all-fast");

        // Slow: every step is a down-step.
        assert_all_feasible(&simulate(&cfg, base, 64, |_| (120, 0)), &m, "all-slow");

        // Bursts: 8 fast then 8 slow, which is the tent the bound models.
        assert_all_feasible(
            &simulate(&cfg, base, 64, |i| if (i / 8) % 2 == 0 { (1, 0) } else { (90, 0) }),
            &m,
            "bursty",
        );

        // Heavy uncles, which raise `calcDur` and so make blocks count as
        // early that would otherwise be late.
        assert_all_feasible(&simulate(&cfg, base, 64, |i| (20, i % 4)), &m, "uncled");

        // A long run, where the bound goes vacuous and must still not reject.
        assert_all_feasible(&simulate(&cfg, base, 512, |i| (i % 40, i % 3)), &m, "long-mixed");
    }

    /// **The security property: minted work is caught.**
    ///
    /// The attack the check exists to stop. Every structural check still
    /// passes — the subtree is summed consistently — and only the feasibility
    /// bound notices that no legal run of blocks could have produced that
    /// much work at those difficulties in that time.
    #[test]
    fn a_subtree_claiming_minted_work_is_refused() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 32, |_| (14, 0));
        let prover = MmrProver::from_leaves(leaves);
        let proof = prover.prove(0).unwrap();

        // Take a genuine internal node and inflate only its work.
        let mut forged = proof.path.last().unwrap().1.clone();
        assert!(check_feasible(&forged, &m).is_ok(), "the honest node must pass first");

        forged.work = forged.work.saturating_mul(U256::from(1000u64));
        assert!(
            matches!(check_feasible(&forged, &m), Err(Infeasible::WorkTooHigh { .. })),
            "a subtree claiming 1000x its attainable work must be refused"
        );
    }

    /// A subtree cannot claim a difficulty it could not have reached.
    #[test]
    fn an_unreachable_difficulty_is_refused() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 16, |_| (14, 0));
        let mut node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();

        // 16 blocks can move difficulty by at most (401/400)^16, about 4%.
        node.difficulty_next = node.difficulty_start.saturating_mul(U256::from(3u64));
        assert!(matches!(
            check_feasible(&node, &m),
            Err(Infeasible::Unreachable { .. })
        ));
    }

    /// **The descent budget is what bites.**
    ///
    /// A subtree claiming a high peak must have had time to climb back down
    /// to its declared `difficulty_next`. Hold everything constant and shrink
    /// only the time span: the ceiling must fall.
    #[test]
    fn a_shorter_span_buys_a_lower_ceiling() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 64, |_| (14, 0));
        let node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();

        let mut wide = node.clone();
        wide.latest_timestamp = wide.earliest_timestamp + 100_000;
        let mut narrow = node.clone();
        narrow.latest_timestamp = narrow.earliest_timestamp + 100;

        assert!(
            peak_ceiling(&narrow, &m) < peak_ceiling(&wide, &m),
            "a subtree with less time to descend must be allowed a lower peak"
        );
    }

    /// The gradient the module note claims: tight on small subtrees, loose on
    /// large ones. This pins the numbers so a change to the model that
    /// quietly destroys the bound is visible.
    #[test]
    fn the_ceiling_tightens_as_the_subtree_shrinks() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);

        let ratio = |blocks: u64| -> f64 {
            let leaves = simulate(&cfg, 5_000_000, blocks, |_| (14, 0));
            let node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();
            let ceiling = peak_ceiling(&node, &m);
            // How many times the starting difficulty the peak may reach.
            let c: u128 = (ceiling / U256::from(1_000_000u64)).to::<u128>();
            let s: u128 = (node.difficulty_start / U256::from(1_000_000u64)).to::<u128>();
            c as f64 / s as f64
        };

        let small = ratio(16);
        let large = ratio(512);
        assert!(
            small < large,
            "a 16-block subtree must be bounded more tightly than a 512-block one: {small} vs {large}"
        );
        assert!(
            small < 1.5,
            "a 16-block subtree's peak should be within ~50% of its start, got {small}x"
        );
    }

    /// **The tight bound beats charging every block at the peak.**
    ///
    /// The looser rule was `work ≤ (n + uncles) · peak`. A chain cannot sit
    /// at its peak throughout: it must climb there and descend afterwards,
    /// and those blocks are demonstrably lower. Summing the per-position
    /// ceilings recovers that, and this measures how much.
    #[test]
    fn the_position_wise_bound_is_tighter_than_the_peak_bound() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);

        for blocks in [16u64, 64, 256, 512] {
            let leaves = simulate(&cfg, 5_000_000, blocks, |i| (i % 28, 0));
            let node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();

            let naive = peak_ceiling(&node, &m)
                .saturating_mul(U256::from(node.leaves() + node.uncle_count));
            let tight = work_ceiling(&node, &m);

            assert!(
                tight <= naive,
                "{blocks} blocks: the position-wise bound must never exceed the peak bound"
            );
            assert!(
                node.work <= tight,
                "{blocks} blocks: and must still admit the real chain"
            );

            // Report the slack each bound leaves over the chain's true work.
            let scale = U256::from(1_000_000u64);
            let truth = (node.work / scale).to::<u128>() as f64;
            let n_slack = (naive / scale).to::<u128>() as f64 / truth;
            let t_slack = (tight / scale).to::<u128>() as f64 / truth;
            println!(
                "{blocks:>4} blocks: peak bound {n_slack:.3}x true work, position-wise {t_slack:.3}x"
            );
        }
    }

    /// **A randomised sweep for the one property that must never break.**
    ///
    /// Both bugs found in this check so far — the difficulty floor that does
    /// not always bind, and the wrong inverse step — were caught by chains
    /// the real rule generated, not by hand-built aggregates, and each would
    /// have been a fork. So the soundness property is swept across many
    /// block patterns rather than the handful chosen by intuition.
    ///
    /// Deterministic: a fixed LCG, so a failure is reproducible from the
    /// seed printed with it.
    #[test]
    fn no_generated_chain_is_ever_called_infeasible() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);

        for seed in 0u64..48 {
            let mut state = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let mut next = move || {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                state >> 33
            };
            // Vary the regime: some chains race, some crawl, some lurch.
            let spread = 1 + (seed % 5) * 30;
            let uncle_max = seed % 4;
            let leaves = simulate(&cfg, 5_000_000, 96, |_| {
                let d = next() % spread;
                let u = if uncle_max == 0 { 0 } else { next() % (uncle_max + 1) };
                (d, u)
            });
            assert_all_feasible(&leaves, &m, &format!("seed {seed}"));
        }
    }

    #[test]
    fn time_running_backwards_is_refused() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 8, |_| (14, 0));
        let mut node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();
        node.latest_timestamp = node.earliest_timestamp - 1;
        assert_eq!(check_feasible(&node, &m), Err(Infeasible::TimeRunsBackwards));
    }

    /// A leaf is exempt: its work is one block's, which the header rules
    /// check directly wherever the verifier holds the header.
    #[test]
    fn a_leaf_is_not_subject_to_the_aggregate_bound() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let mut leaf = simulate(&cfg, 5_000_000, 1, |_| (14, 0)).pop().unwrap();
        leaf.work = leaf.work.saturating_mul(U256::from(10_000u64));
        assert!(check_feasible(&leaf, &m).is_ok());
    }

    /// **When the descent budget stops binding, the climb limit still does.**
    ///
    /// Over an enormous span a subtree had time to descend from any peak, so
    /// that half of the bound saturates. The ceiling then falls back on the
    /// other half -- one up-step per block from `difficulty_start` -- which
    /// is never vacuous. The two limits are independent on purpose, and this
    /// pins that: a span long enough to defeat one must not defeat both.
    #[test]
    fn an_enormous_span_falls_back_on_the_climb_limit() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 32, |_| (14, 0));
        let mut node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();
        node.latest_timestamp = node.earliest_timestamp + 10_000_000_000;

        let climb_only = scale_up(node.difficulty_start, m.divisor + 1, m.divisor, 31);
        assert_eq!(
            peak_ceiling(&node, &m),
            climb_only,
            "with unlimited time to descend, only the climb limit remains"
        );
        assert!(climb_only < BOUND_CEILING, "and it is still a real bound");
        assert!(check_feasible(&node, &m).is_ok());
    }

    /// The reverse: a subtree so long that even the climb limit saturates.
    /// The check must then accept rather than reject, since difficulty
    /// genuinely can go anywhere over that many blocks.
    #[test]
    fn a_subtree_of_millions_of_blocks_goes_vacuous_rather_than_rejecting() {
        let cfg = Arc::new(ChainConfig::mainnet());
        let m = model(&cfg);
        let leaves = simulate(&cfg, 5_000_000, 4, |_| (14, 0));
        let mut node = MmrProver::from_leaves(leaves).mmr().unwrap().root().unwrap();
        node.end_height = node.start_height + 4_000_000;
        node.latest_timestamp = node.earliest_timestamp + 56_000_000;
        node.work = U256::from(u128::MAX);

        assert_eq!(peak_ceiling(&node, &m), BOUND_CEILING);
        assert!(
            check_feasible(&node, &m).is_ok(),
            "over four million blocks difficulty really can go anywhere; \
             a check claiming otherwise would be wrong, not strict"
        );
    }
}

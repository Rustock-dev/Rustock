---
rskip: pull_request_number_here
title: FlyClient light-client synchronisation over MMR proofs
created: 01-DEC-26
author: SDL (@SergioDemianLerner), Claude Opus 5
purpose: Sca
layer: Net
complexity: 3
status: Draft
description: How a client holding no blocks determines the heaviest chain from a logarithmic sample of headers, using the MMR commitment of its companion proposal, and what security that buys given a difficulty check that bounds rather than determines subtree weight.
---

|RSKIP          |pull_request_number_here           |
| :------------ |:-------------|
|**Title**      |FlyClient light-client synchronisation over MMR proofs |
|**Created**    |01-DEC-26 |
|**Author**     |SDL, Claude Opus 5 |
|**Purpose**    |Sca |
|**Layer**      |Net |
|**Complexity** |3 |
|**Status**     |Draft |

## Abstract

Given the header commitment specified by the companion proposal, *Merkle
Mountain Range commitment in the block header*, this RSKIP specifies how a
client that holds no blocks decides which of several claimed chains is the
heaviest: which blocks to sample, what a prover sends, what the verifier
checks, and what security the result carries.

**This proposal changes no consensus rule.** It binds only clients that choose
to use it, and a node that ignores it entirely remains correct. That is why it
is separate from its companion, which is a hard fork and binds everyone.

## Motivation

### Linear verification does not scale

A client that weighs a chain by downloading it pays, on Rootstock, ~1,128
bytes of trunk header plus ~1,285 bytes of uncle headers per block — measured
over blocks #9,448,072–#9,449,071 — so about 2.4 KB a block, roughly 23 GB
for the chain to date. The uncle half is not optional: total difficulty
advances by the trunk block's difficulty plus every uncle's.

Rootstock already avoids paying that in full, by sampling. The next section
sets out the mechanism it uses, what that mechanism can and cannot establish,
and what a commitment changes — because the case for this proposal rests on
the comparison with what exists, not on the comparison with downloading
everything.

The companion proposal makes a block's accumulated work provable from a
header. This one makes it unnecessary to fetch most of the headers.

## The existing mechanism, and what this adds

Rootstock already has a header-sampling mechanism for exactly this question.
The **snapshot sync difficulty gate** samples headers at random heights
between a checkpoint and a peer's claimed tip, and from them derives a
*ceiling* on the total difficulty that peer's chain can carry. It is
implemented and in use (`crates/sync/src/sampler.rs`,
`docs/difficulty-gate.md`), it needs no consensus change, and it works against
rskj peers today.

Any proposal here has to justify itself against that, not against a strawman
of downloading every header.

### What the gate does

It draws `max(RANDOM_SAMPLES, W / SAMPLE_INTERVAL)` heights over a window `W`
above the checkpoint -- 340 and 768 today -- closes any gap wider than
`max_gap` with evenly spaced extras, and from each sampled header's
`uncle_count` bounds how much uncle difficulty the unsampled stretches could
hold.

Two properties of it matter for the comparison.

**Its cost is linear in the window.** `W / SAMPLE_INTERVAL` samples, one
message each, because random heights cannot be batched into a strided
`GetBlockHeaders`. At today's 276,000-block window that is 513 sampled heights
plus 72 skeleton messages: about 585 messages, 0.6 MB, some 35 seconds against
rskj's rate limit.

**Its accuracy is bounded by estimation, and improves only as `1/k`.** Uncle
work is not seen, it is inferred from uncle *counts* at sampled heights, so
the bound carries a range term that does not depend on what was observed:

| samples | allowance | vs. the true 1.91 |
|---|---|---|
| 340 | 4.20 | 2.20x |
| 1,000 | 2.78 | 1.45x |
| 3,400 | 2.22 | 1.16x |

`docs/difficulty-gate.md` states the consequence plainly: *"No amount of
sampling closes the rest."* What closes it is downloading the uncles, about
10.5 GB on mainnet.

### What changes with a commitment

The gate estimates uncle work because it cannot see it. Under the companion
proposal it does not have to: **`work` is a committed field of every MMR
leaf, and it already includes credited uncle difficulty.** The entire
estimation error disappears -- not shrinks, disappears -- because there is
nothing left to estimate. The 1.16x floor at 3,400 samples becomes 1.000x at
any sample count.

That is the substantive gain, and it is larger than the change in asymptotics.

### Cost, side by side

Illustrative only: FlyClient's parameters are not fixed (see *Unresolved
questions*), and these use `c = 0.5`, `lambda = 50`, `k = 16`.

| | difficulty gate | FlyClient |
|---|---|---|
| samples over `W = 276,000` | 513 + 72 skeleton | ~19 + ~4 tail |
| samples over the whole chain (9.4M) | ~12,240 | ~19 + ~141 tail |
| scaling | `O(W)` | `O(log n)` |
| bytes, whole chain | ~12.9 MB | ~220 KB |
| uncle work | estimated, >= 1.16x | **committed, exact** |
| accuracy improves as | `1/k` | not applicable |
| verdict is | a pre-check | the answer |

The last row is the one that changes what a client can be. The gate decides
whether a peer's claim is *worth committing a full header walk to*; the walk
then downloads every header and every referenced uncle and establishes the
work exactly, and the sampling verdict is discarded at that point. FlyClient
has no walk behind it. The sample is the result.

### Why a commitment is not "another field"

`docs/difficulty-gate.md` considered and rejected putting cumulative work in
the header:

> **A header field stating the total does not close it** [...] Such a field is
> data, not work: a miner can mine a header with valid proof of work and write
> any cumulative total into it, because the rule binding the field to its
> parent's value is enforced by nodes that validate the parent's *body*.

It is right, and the objection does not apply here, for a reason worth being
precise about.

A bare field is **read**. The client takes the number or does not, and a miner
willing to write a false one defeats it -- the document's own arithmetic puts
the attacker's break-even at 17.4% of honest trunk hashpower.

A commitment is **interrogated**. The client does not read the root; it
challenges the prover to produce inclusion proofs against it, at positions the
prover could not predict, each carrying real headers with real proof of work,
chained, continuous in difficulty, and attainable under check 4. A miner may
still write any 32 bytes it likes into `mmrRoot` -- and then has to answer for
them at every sampled position.

The same document ends the passage with:

> Work is proven by exhibiting it, and shrinking the proof needs a different
> proof *system*, not another field.

This proposal is that system. The MMR root is the commitment it needs; the
sampling protocol is how the client interrogates it.

### The gate does not become redundant

Three things it still does that this does not:

- **It needs no hard fork**, and works against rskj peers, which will never
  serve an MMR proof.
- **It covers pre-activation history.** The MMR starts at the activation
  height, so for any range below it the gate is the only sampling mechanism
  there is. If the companion proposal's genesis-coverage question is answered
  by seeding rather than by building from genesis, that stays true permanently.
- **Its bound is concrete and conservative today.** The security argument here
  still rests on a slack factor that has been measured rather than proven
  (see *Security*). Until that is closed, the gate is the mechanism with the
  better-understood guarantee, even though it is the weaker and costlier one.

The natural arrangement is both: the gate below the activation height and for
peers that cannot serve proofs, FlyClient above it for those that can.

## Dependencies

This proposal is meaningless without the MMR commitment, and assumes
throughout:

- the node format, encoding and hashing of the companion proposal;
- that block `B_n` commits to the MMR over blocks `A .. n-1`;
- that every node of the tree carries `work`, `difficultyStart`,
  `difficultyNext`, `uncleCount` and the two timestamps.

The last is the reason those fields are committed at all. Nothing not hashed
into the commitment is provable, so a client can only reason about what the
companion proposal chose to put in.

## Specification

### The verification checks

A verifier handed a parent `p` and its children `l`, `r` checks:

1. **Adjacency.** `l.endHeight + 1 == r.startHeight`.
2. **Combination.** `p` equals the internal-node combination of `l` and `r`,
   field by field, including `commitment`.
3. **Continuity.** `l.difficultyNext == r.difficultyStart`. This is
   FlyClient's Definition 7 check 2.
4. **Attainability.** The aggregate could have arisen from some legal run of
   blocks. This is FlyClient's Definition 7 check 3 and is specified below.

Checks 1-3 are kept distinct in any implementation, because they mean
different things: an adjacency or combination failure says the prover's *tree*
is malformed, a continuity failure says the prover's *chain* is inconsistent.

#### Check 4: the aggregate must be attainable

This is FlyClient's Definition 7 check 3, and it is where Rootstock departs
from the paper most.

The paper requires a verifier to establish that a node's aggregate is
*reachable* under some legal sequence of difficulty transitions, with a case
analysis keyed to epoch boundaries — *"if the node is within an epoch, i.e.,
below level log2(m), ensure that the difficulty and weight are consistent with
the epoch's difficulty"* — and bounds the attainable weight by *"first raising
the difficulty by the dampening factor τ and then lowering it over a set of
epochs by 1/τ such that the next difficulty target is D_next."*

**Rootstock has no epochs.** Difficulty is recalculated every block, so there
is no level below which it is constant and no boundary to detect. The case
analysis does not simplify; it evaporates. Without a replacement a prover can
**mint work**: hand over a subtree claiming an enormous `work` for modest
`difficultyStart` and `difficultyNext` values, and every other check passes,
because the others verify only that the claim was summed consistently — not
that it could have happened.

##### The asymmetry that replaces it

Per-block adjustment gives a better handle than epochs, because the step is
small, multiplicative and bounded:

```
D_child = D_parent ± D_parent / divisor
```

with the sign set by whether the block arrived before or after
`(1 + uncleCount) · durationLimit` seconds. From which:

> **Raising difficulty is cheap in time. Lowering it is not.**

An up-step needs a block that arrived *early*, which costs as little as zero
seconds. A down-step needs one that arrived *late*, which costs strictly more
than `(1 + uncleCount) · durationLimit` seconds, and `uncleCount ≥ 0`, so more
than `durationLimit` seconds at the very least.

A prover may therefore climb as fast as it likes, but it must climb back down
to the `difficultyNext` it declared, and descending burns wall-clock time that
the node's own `earliestTimestamp` and `latestTimestamp` have already
committed to. **The time span is a budget for descent, and a budget for
descent is a ceiling on the peak.**

##### The check

Let `d = divisor`, `L = durationLimit`, `n = endHeight − startHeight + 1`, and
`span = latestTimestamp − earliestTimestamp`.

1. **Reachability.** `difficultyNext` MUST lie within
   `[difficultyStart · ((d−1)/d)^n , difficultyStart · ((d+1)/d)^n]`.

2. **Peak ceiling.** The highest difficulty any block in the subtree could
   have carried is the lesser of two independent limits:

   ```
   climb   = difficultyStart · ((d+1)/d)^(n−1)
   descent = difficultyNext · ((d+1)/d) · (d/(d−1))^(span / (L+1))
   peak    = min(climb, descent)
   ```

3. **Work bound, position by position.** Charging every block at `peak`
   would be sound but wasteful: a chain cannot sit at its peak throughout,
   because it must climb there and descend afterwards, and the blocks spent
   doing so are demonstrably lower. Each position `i ∈ 1..=n` has its own
   ceiling, the lesser of:

   ```
   climb_i   = difficultyStart · ((d+1)/d)^(i−1)
   descent_i = difficultyNext · (d/(d−1))^(min(B, n−i) + 1)
   ```

   `climb_i` rises with `i` and `descent_i` falls, so they cross exactly
   once and `Σ min(climb_i, descent_i)` is two geometric runs meeting at the
   crossover. That sum **is** the tent the paper describes — rise to a peak,
   fall to the declared endpoint — obtained without having to locate the
   apex. Uncle difficulty is added at `peak`, an uncle being a near-sibling
   whose difficulty is within a step or two of its nephew's.

   The lower bound stays simple: `work ≥ (n + uncleCount) · trough`, where
   `trough` is `difficultyStart · ((d−1)/d)^(n−1)`, floored as described
   below.

No logarithms, no epoch bookkeeping. `O(log n)` crossover probes, each
`O(log span)`.

##### The inverse of a down-step is not an up-step

`descent_i` multiplies by `d/(d−1)`, not by `(d+1)/d`. The two are **not**
inverses:

```
(d+1)/d · (d−1)/d = (d²−1)/d² < 1
```

For `d = 400` that factor is 0.9999938 — a 0.0006% under-estimate per step,
small enough to pass for rounding and large enough to reject an honest
all-descending chain. An implementation that gets this wrong will fork.

It surfaced as a two-block subtree whose own `difficultyStart` came out
*above* its computed peak ceiling, which is impossible and therefore
indicts the bound rather than the chain.

##### How tight it is, and where

Measured on mainnet parameters (`d = 400`, `L = 14`) against chains the
node's own difficulty rule produced, as a multiple of their true work — so
1.000× means the bound admits nothing an honest chain did not do.

The right-hand column **is the slack `sigma`** of the *Security* section
below; the left is what the simpler rule, charging every block at the
subtree's peak, would have given.

| subtree | peak bound | position-wise bound (`sigma`) |
|---|---|---|
| 16 blocks | 1.019× | **1.000×** |
| 64 blocks | 1.148× | 1.034× |
| 256 blocks | 1.775× | 1.165× |
| 512 blocks | 3.207× | **1.391×** |

At 512 blocks the room an adversary has to mint work falls from +220% to
+39%.

The gradient has the right shape. The paper's own argument is that an
adversary forking near the tip has few blocks to fabricate and must be caught
by dense sampling there — and near the tip is where subtrees are small and
this bound is strongest.

Beyond a few thousand blocks both bounds saturate and the check goes vacuous.
That is the honest answer rather than a convenient one: over a span of months
difficulty genuinely can go anywhere, and a check claiming otherwise would be
wrong rather than strict. It does mean `sigma` is unbounded for large
subtrees, which the *Security* section has to confront.

##### Soundness direction

Every rounding MUST over-estimate the attainable peak and under-estimate the
floor. A consensus check that rejects a legal chain is a fork; one that
accepts an unbounded subtree merely fails to catch it, and the sampling
protocol gets another chance at the next node. The two failures are not
symmetric and MUST NOT be treated as though they were.

The upper bound is the security-critical one — an adversary wants to claim
*more* work than it did — so the lower bound is a consistency check rather
than a defence.

##### The floor does not always bind

`difficultyStart` may legitimately sit **below** the network's minimum
difficulty, and an implementation that assumes otherwise will reject legal
chains.

rskj's `calculate_expected_difficulty` returns `parent.difficulty` directly
when the block arrived exactly `calcDur` seconds after its parent — the
`sign == 0` path — and that return happens **before** the
`max(minimumDifficulty, fromParent)` clamp. Only the two stepping paths clamp.
So a chain already below the minimum stays there.

The floor used in checks 1 and 3 MUST therefore be
`min(minimumDifficulty, difficultyStart)`, not `minimumDifficulty`. This was
found by running the check against chains generated by the real adjustment
rule rather than against hand-built aggregates; it is exactly the class of
error that reasoning about the specification would miss.

## Security

### What FlyClient's Theorem 1 says

> Assuming a variable difficulty backbone protocol such that all adversaries
> are limited to be **(c, L)-adversaries as per Assumption 2** and assuming a
> collision-resistant hash function H, the FlyClient protocol is a secure
> NIPoPoW protocol in the random oracle model with all but negligible
> probability. The protocol is succinct with proof size
> `O(L + lambda * log_{1/c}(n) * log^2(n))`.

And Assumption 2:

> There exists no adversary in the variable-difficulty model **that respects
> the target recalculation function from Definition 1** and can, with
> non-negligible probability, produce a fork that contains more than L blocks
> such that a c fraction of the difficulty weight in these blocks is honest.

Everything turns on that middle clause. Theorem 1 says nothing whatever about
an adversary that does *not* respect the recalculation function -- such an
adversary is outside the quantifier. The paper is explicit elsewhere that
*"it is vital that an adversary cannot arbitrarily set/change the difficulty
of his forks"*, and that the assumption *"is broken if the adversary can
arbitrarily manipulate block difficulties."*

**Check 4 is the mechanism that enforces membership in that class.** It is not
a refinement on top of the security argument; it is what makes the argument
apply at all.

### Why the theorem must be restated here

Check 4 as specified above does not enforce "respects the target
recalculation function". It enforces a *relaxation*: an aggregate within
bounds that every respecting chain satisfies, and which also admits some
chains that do not respect it. Call the worst-case ratio between what the
bound admits and what a respecting chain could produce the **slack** `sigma`.

The adversary this proposal must assume is therefore not a `(c, L)`-adversary:

> **Definition (`(c, L, sigma)`-adversary).** An adversary that respects the
> target recalculation function *up to a factor `sigma` on any aggregated
> subtree* -- that is, one that can cause a verifier to accept a subtree whose
> claimed weight is up to `sigma` times what a respecting chain of its real
> power could have produced.

An honest prover claims its true weight. This adversary, with real weight
fraction `c` of the honest chain, can present up to `sigma * c`. So its
**effective power is `c' = sigma * c`**, and Theorem 1 carries over under two
conditions:

1. **`sigma * c < 1`.** Otherwise the adversary presents more apparent weight
   than the honest chain, and *no* number of samples recovers security.
2. **The sample count is computed at `c'`, not `c`.** Samples scale as
   `lambda * ln n / ln(1/c)`, so the multiplier is
   `ln(1/c) / (ln(1/c) - ln sigma)`.

#### `sigma` is not one number, and that is the hard part

The definition above treats `sigma` as uniform. It is not: check 4's slack
grows with subtree size, and saturates entirely past a few thousand blocks.
Taking `sigma` to be its worst case over all subtree sizes would make
condition 1 fail outright, since `sigma` is unbounded for a subtree spanning
months — which would say the scheme is insecure, and that conclusion is too
strong.

What saves it is that a verifier does not check one node. **Every proof path
runs from a sampled leaf up to the root, through nodes of size 1, 2, 4, ...**,
and the small nodes near the leaf are where `sigma` is close to 1. Work
inflated anywhere is reflected in the work of every ancestor, because a
parent's work is the sum of its children's and check 2 enforces that exactly.
So inflation hidden in a large unsampled subtree still has to survive the
tight checks on whichever small nodes *are* sampled beneath it.

The correct statement is therefore not `sigma * c < 1` for a scalar `sigma`,
but a condition on the **distribution** of `sigma(m)` against the probability
that a node of size `m` lies on a sampled path. Deriving that condition, and
the sample count it implies, is the real content of the restatement and is not
done here.

Two things can be said now without it. The scheme is plausible because
`sigma(m) -> 1` as `m -> 1` and every path reaches a leaf. And condition 1 in
its scalar form remains a sound *necessary* check at any size the verifier
relies on alone — which is why the peak bound's `sigma = 3.207` at 512 blocks
was disqualifying rather than merely expensive.

### What the slack costs

Measured against chains generated by the node's own difficulty rule, at the
paper's `c = 0.5`:

| subtree | sigma | extra samples |
|---|---|---|
| 16 blocks | 1.000 | 1.0x |
| 64 blocks | 1.034 | 1.05x |
| 256 blocks | 1.165 | 1.28x |
| 512 blocks | 1.391 | **1.91x** |

### Why the position-wise bound is not an optimisation

An earlier draft of check 4 bounded a subtree's work by charging every block
at the subtree's peak difficulty. That rule gave `sigma = 3.207` at 512
blocks.

Condition 1 requires `sigma < 1/c = 2`.

So the simpler bound **does not cost extra samples -- it destroys the security
argument.** An adversary with half the honest chain's weight could have
presented more apparent weight than the honest chain, and no sample count
fixes that. The position-wise bound is load-bearing, not a constant-factor
refinement, and an implementation that simplifies it back is not making a
performance trade.

### What is proven and what is measured

The bound *formulas* are sound by construction: every rounding over-estimates
the attainable peak and under-estimates the floor, so the check errs toward
accepting a chain it cannot bound rather than rejecting a legal one.

**`sigma` itself is measured, not proven.** The figures above come from chains
generated by the real difficulty rule. An adversary chooses its chain rather
than drawing one, so the worst-case `sigma` over all legal chains could be
higher. Condition 1 makes this load-bearing rather than cosmetic: the argument
needs `sigma < 1/c`, so a `sigma` that is merely *usually* small is not
enough.

Deriving a provable worst-case `sigma` -- or showing the measured one is
extremal -- is the principal piece of unfinished work in this proposal.

## Reference implementation

rustock, `crates/core/src/types/mmr_difficulty.rs`: checks 1-4, the
position-wise work ceiling, and the measured `sigma` figures above. Checks 1-3
and the proof walk live in `crates/core/src/types/mmr.rs` with the structure
they verify.

Nothing in the sampling protocol is implemented. The existing
`crates/sync/src/sampler.rs` draws uniformly and is a pre-check whose verdict
a full header walk supersedes (issue #259); it is **not** an implementation of
this proposal and must not be mistaken for one.

## Unresolved questions

1. **The restatement itself, over size-dependent `sigma`.** See *`sigma` is
   not one number*. A condition on the distribution of `sigma(m)` against the
   sampling distribution, and the sample count it implies, is the principal
   open item. Everything below depends on it.

2. **A provable worst-case `sigma(m)`.** The figures here are measured on
   chains the real difficulty rule produced; an adversary chooses its chain
   rather than drawing one. Until a worst case is derived, the security claim
   rests on a measured quantity.

3. **The sampling distribution and its parameters.** FlyClient's optimal
   density is `g(x) = 1/((x-1) ln delta)` over `[0, 1-delta]` with
   `delta = c^k`, giving per-query success `p = log_delta(c)`, and the
   non-interactive variant is secure while `p^m < 2^-lambda / (c*n)`.
   Choosing `c`, `delta` and `lambda` for Rootstock needs measurement rather
   than transcription, and must use `c' = sigma * c`.

4. **Merged mining.** Rootstock's proof of work is Bitcoin's. Whether
   Assumption 2's bound on the blocks an attacker can produce transfers
   unchanged to a merge-mined chain is addressed by neither FlyClient nor
   ZIP-221, and should be settled before any parameter is fixed.

5. **Proof encoding and network messages.** A proof carries whole MMR nodes
   rather than bare digests, since the verifier must recompute each parent's
   work, span and difficulty bounds. At roughly 100 bytes a node this is the
   dominant term in proof size and wants measuring before an encoding is
   fixed.

6. **Uncle difficulty inside a proof.** Check 4 bounds credited uncle
   difficulty at the subtree peak. Whether a tighter treatment is available --
   and whether it matters -- is open.

## References

1. Bunz, Kiffer, Luu, Zamani. *FlyClient: Super-Light Clients for
   Cryptocurrencies.* IEEE Symposium on Security and Privacy, 2020.
   Also Cryptology ePrint Archive, Report 2019/226. Theorem 1, Assumption 2
   and Definition 7 are quoted from the IEEE version.
2. Zcash Improvement Proposal 221, *FlyClient -- Consensus-Layer Changes.*
   <https://zips.z.cash/zip-0221>
3. *Merkle Mountain Range commitment in the block header* (companion
   proposal).

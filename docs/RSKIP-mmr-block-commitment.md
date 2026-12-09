---
rskip: pull_request_number_here
title: Merkle Mountain Range commitment in the block header
created: 01-DEC-26
author: SDL (@SergioDemianLerner), Claude Opus 5
purpose: Sca
layer: Core
complexity: 2
status: Draft
description: Commit every block to a difficulty-weighted Merkle Mountain Range over its ancestors, carried in the RSKIP-351 header extension, so that a block's accumulated work -- uncles included -- becomes provable from the header alone.
---

|RSKIP          |pull_request_number_here           |
| :------------ |:-------------|
|**Title**      |Merkle Mountain Range commitment in the block header |
|**Created**    |01-DEC-26 |
|**Author**     |SDL, Claude Opus 5 |
|**Purpose**    |Sca |
|**Layer**      |Core |
|**Complexity** |2 |
|**Status**     |Draft |

## Abstract

This RSKIP adds a Merkle Mountain Range (MMR) commitment to the Rootstock
block header, carried as a new field in the [RSKIP-351](./RSKIP351) header
extension, so that a block commits to a difficulty-weighted accumulator over
all its ancestors.

It specifies **the data structure and the consensus rule that builds and
validates it**, and nothing about how the commitment is consumed. A companion
proposal, *FlyClient light-client synchronisation*, specifies the sampling
protocol, the proof format and the verification algorithm that use it. The two
are deliberately separate: this one is a **hard fork** and binds every node,
while the companion changes no consensus rule and binds only clients that
choose to use it.

The construction follows FlyClient [[1]](#references), with two departures
forced by Rootstock's consensus rules: the aggregated weight is **cumulative
difficulty including uncles**, not trunk difficulty, and each node carries the
**uncle count**, because Rootstock's difficulty adjustment consumes it.

## Motivation

### A client holding headers cannot weigh this chain

Rootstock gives a block its parent's total difficulty plus its own difficulty
**and its uncles'** (rskj `Block.getCumulativeDifficulty`). Uncle headers
travel only in the **body**.

A client that holds headers alone therefore cannot compute total difficulty at
all. It can compute a lower bound — parent's total plus the block's own
difficulty — and that bound is not close: measured on this node, a header-first
sync that never settled its uncle credit was 6.9 × 10²⁵ short of rskj after
8,000 blocks. Catch-up code has to revisit every block once its body arrives to
make the total exact.

This is worse than it is on Ethereum, and far worse than on Bitcoin, where a
header carries everything needed to weigh it. It means the *heaviest chain
rule* — the thing a light client most needs to evaluate — is the one question
Rootstock headers cannot answer.

A committed per-block work figure closes that gap exactly. A header plus an MMR
proof carries the chain's real weight, with no body and no trust.

### What the commitment is worth on its own

Even with no light-client protocol built on it, the commitment makes a block's
accumulated work **provable from a header**. That is a property Rootstock does
not have today at any cost, and it does not depend on any of the sampling
machinery in the companion proposal.

### What this proposal does not do

It specifies no sampling distribution, no proof encoding, no network message
and no verification algorithm beyond the consensus rule that a block's
committed root is the one the chain produces. Those belong to the companion
proposal, because they need no consensus change and because fixing their
parameters needs measurement this proposal should not wait on.

## Specification

### Terminology

- **Activation height** `A`: the block number at which this RSKIP activates.
- **MMR leaf** for block `B`: the node defined under *Leaf nodes*, below.
- The MMR of block `B_n` covers blocks `A, A+1, ..., n-1`.

### The MMR node

Every node — leaf and internal alike — has nine fields, in this order:

| # | Field | Type | Meaning |
|---|---|---|---|
| 1 | `commitment` | 32 bytes | leaf: the block hash. internal: see *Hashing* |
| 2 | `startHeight` | uint | first block height covered |
| 3 | `endHeight` | uint | last block height covered, inclusive |
| 4 | `earliestTimestamp` | uint | timestamp of the first block covered |
| 5 | `latestTimestamp` | uint | timestamp of the last block covered |
| 6 | `work` | uint256 | **cumulative difficulty, uncles included** |
| 7 | `difficultyStart` | uint256 | difficulty of the first block covered |
| 8 | `difficultyNext` | uint256 | difficulty the block after this subtree must carry |
| 9 | `uncleCount` | uint | uncles credited across this subtree |

A node is serialized as the RLP list of those nine fields in that order. RLP
rather than a packed binary layout because every other commitment on this chain
is RLP, and a second serialization convention is a second thing to get wrong.

Leaf and internal nodes are **not** distinguished by a tag. A leaf is a node
whose `startHeight` equals its `endHeight`, as in ZIP-221 [[2]](#references),
where a leaf is identified by a block range of exactly 1. A tag would be a
second source of truth for the same fact.

#### Leaf nodes

For the block `B` at height `h`:

```
commitment        = hash(B)
startHeight       = h
endHeight         = h
earliestTimestamp = B.timestamp
latestTimestamp   = B.timestamp
work              = B.difficulty + Σ difficulty(u) for each uncle u credited by B
difficultyStart   = B.difficulty
difficultyNext    = the difficulty the child of B must carry
uncleCount        = the number of uncles B credits
```

`work` is precisely the quantity rskj adds to the parent's total difficulty.

#### Internal nodes

For a node with left child `l` and right child `r`:

```
commitment        = keccak256( MMR_DOMAIN ‖ RLP(l) ‖ RLP(r) )
startHeight       = l.startHeight
endHeight         = r.endHeight
earliestTimestamp = l.earliestTimestamp
latestTimestamp   = r.latestTimestamp
work              = l.work + r.work          (saturating; see below)
difficultyStart   = l.difficultyStart
difficultyNext    = r.difficultyNext
uncleCount        = l.uncleCount + r.uncleCount
```

Two children MUST be adjacent: `l.endHeight + 1 == r.startHeight`. A node over
a gap MUST NOT be constructed, and a proof containing one MUST be rejected.

**Saturating addition, not modular.** ZIP-221 specifies `nSubTreeTotalWork` as
a sum modulo 2²⁵⁶. Wrapping would let a forged subtree claim a tiny weight by
overshooting the modulus; saturation fails in the direction that rejects.

### Hashing and domain separation

```
MMR_DOMAIN = "RSKFlyClientMMRv1"       (ASCII, 17 bytes)
digest(node) = keccak256( MMR_DOMAIN ‖ RLP(node) )
```

Every commitment on this chain is a keccak256 over RLP: trie nodes, receipts,
block hashes. Without a domain prefix an MMR node digest could be confused with
one of those. Zcash gets this property from BLAKE2b's personalization
parameter; keccak256 has no such parameter, so the separation must be in the
preimage.

Note that a **leaf's** `commitment` is the block hash itself and is not
re-hashed, matching ZIP-221, where the leaf's `hashSubtreeCommitment` is the
block hash in internal byte order and does not use the personalization string.

### The root

The MMR root is obtained by *bagging the peaks*: with peaks `p_0 … p_{k-1}`
left to right, the root is

```
bag(p_0, bag(p_1, … bag(p_{k-2}, p_{k-1})))
```

where `bag` is the internal-node rule above. The header commitment is
`digest(root)`.

An empty range has **no root**, not a zero root. A zero value is something a
forged proof can aim at; see *Activation*.

### Placement: header extension version 3

[RSKIP-351](./RSKIP351) moved the logs bloom out of the header and replaced it
with `extendedData = RLP(version, blockHeaderExtensionHash)`, explicitly so
that new fields could be added without changing the header format or requiring
federation HSM firmware upgrades. This proposal uses that mechanism.

A new extension version **3** is defined. Following rskj's
`addElementsEncoded` convention, in which a subclass emits its own field before
delegating to its parent, version 3 prepends `mmrRoot` to version 2's fields:

```
blockHeaderExtensionEncoded = RLP(logsBloom, mmrRoot, baseEvent, edges)

blockHeaderExtensionHash    = keccak256(RLP(
                                keccak256(logsBloom), mmrRoot, baseEvent, edges))
```

`mmrRoot` is 32 bytes and is carried raw, not hashed. RSKIP-351 recommends
hashing any field of length ≥ 32 bytes; that recommendation exists so a
verifier need not be sent a large field it may already have, and it does not
apply to a value that is already a 32-byte digest — hashing it again would add
a preimage the verifier must then be given.

After the activation height, consensus MUST validate that the block header
version is exactly 3, until a later consensus change increments it.

### What a block commits to

For a block `B_n` at height `n > A`:

> `mmrRoot` is the root of the MMR whose leaves are, in order, the blocks at
> heights `A, A+1, …, n-1`.

A block cannot commit to itself: the commitment sits in the header, and the
header's hash is the leaf. So the root in block `n` covers up to `n-1`. ZIP-221
states the same property as "block 500 will commit to all roots up to block
499, but not the final root of block 500".

Equivalently, and this is the invariant an implementation should assert: the
`commitment` field of the last leaf of `B_n`'s MMR is exactly `B_n`'s
`parentHash`.

### Activation

In the activation block `B_A`, `mmrRoot` MUST be 32 zero bytes, and this value
MUST NOT be interpreted as a root hash. The MMR is empty at that point and an
empty range has no root.

The first leaf is `B_A` itself, so `B_{A+1}` commits to a single-leaf MMR.

**The tree starts at activation and does not cover earlier history.** The
alternative — building the MMR from genesis during activation — would give
light clients provable history immediately rather than after a wait, and is
tempting for that reason. It is not proposed here, for a reason specific to
this chain: a leaf's `work` depends on which uncles a block *credits*, and
every node would have to agree on that for all 9.4 million historical blocks.
Uncle crediting depends on validation against ancestry, implementations differ
on what they credit when an ancestor is missing, and a disagreement would be a
chain split at the activation block rather than a wrong number. The conservative
construction is to start empty, where every node observes the same blocks
going forward.

A variant worth considering separately is to seed the first leaf with a
**checkpointed** pre-activation total difficulty rather than an MMR over it,
which gives absolute weight comparisons without requiring agreement on
historical uncle attribution. That is left to a future proposal.

### Reorganisations

On a reorg of depth `d`, a node MUST drop the newest `d` leaves and rebuild.
Because the accumulator's state is exactly its peaks — a few hundred bytes —
a node may checkpoint peaks periodically and rebuild forward from the nearest
checkpoint rather than from the activation height.

### The consensus rule

After the activation height, a block is **invalid** unless its `mmrRoot` equals
the root a node computes by appending leaves for blocks `A .. n-1` in order,
by the rules above.

That is the whole consensus obligation. A full node already holds every input:
block hashes, timestamps, difficulties, and the uncles each block credits. No
node is required to verify an MMR *proof* -- proofs are for clients that lack
the blocks, and verifying one is specified by the companion proposal.

### Why a node need not keep the tree

The accumulator's entire state is its **peaks**: the roots of the perfect
subtrees whose sizes are the set bits of the leaf count. For a chain of nine
million blocks that is 24 nodes, a few kilobytes. A node that only follows the
chain keeps the peaks and nothing else.

A node that also *serves* proofs needs interior nodes, but can recompute any of
them from leaves it derives from headers it already holds. Neither case
requires a new database.

## Rationale

### Why the weight must include uncles

FlyClient's `w` is trunk work. Zcash's `nSubTreeTotalWork` is trunk work, Zcash
having no uncles. Transcribing either would commit Rootstock to a number that
disagrees with its own consensus notion of total difficulty, and a light client
comparing two chains by it would be comparing a quantity neither chain uses to
choose between them.

It is also where most of the value is. Trunk-only weight would be derivable
from headers already; it is the uncle component that headers cannot reach.

### Why the uncle count is in the node

Rootstock's difficulty adjustment takes the uncle count as an input
(rskj `DifficultyCalculator.calcDifficulty`, and in this implementation
`DifficultyRule::difficulty_for_child(parent, number, timestamp, uncle_count)`).
A verifier re-deriving `difficultyNext` therefore needs it. Neither FlyClient
nor ZIP-221 has a counterpart field, because on neither chain does the
adjustment depend on anything but timestamps.

### Why the extension rather than a new header field

The extension exists for this. RSKIP-351's stated motivation is to allow the
header to be "modified and versioned including new information without changing
the block header format", specifically so federation HSMs need no firmware
upgrade. A new top-level header field would forfeit that.

### Why not a hash-only MMR

A plain MMR would give membership proofs at 32 bytes a node. The weighted
variant costs ~100 bytes a node, since a verifier must recompute each parent's
work, span and difficulty bounds rather than just a hash. That is the entire
difference between proving a block is *in* a chain and proving what the chain
*weighs*, which is the question being asked. ZIP-221 pays the same price at
147–171 bytes a node.

### Why the node carries fields only a client will read

`work`, `difficultyStart`, `difficultyNext`, `uncleCount` and the two
timestamps are not needed to *build* the chain -- a full node knows all of them
already. They are in the node because they are what a client with only headers
cannot otherwise obtain, and because anything not hashed into the commitment is
not provable.

So this proposal must fix their encoding exactly even though it is the
companion proposal that explains what they are for. Specifying *what is
committed* and specifying *what may be concluded from it* are different jobs,
and the first has to be settled first.

## Backwards compatibility

Requires a hard fork. All consensus nodes must be updated.

- Block header **format** is unchanged: the commitment rides in the RSKIP-351
  extension, in the slot the logs bloom used to occupy.
- Federation HSMs need no firmware change, for the same reason RSKIP-351 gives.
- Blocks before the activation height are unaffected and keep extension
  version 1 or 2.
- A node that does not implement this RSKIP will reject post-activation blocks
  as having an unknown extension version, which is the intended behaviour for a
  hard fork.

## Test cases

A conforming implementation should satisfy at least:

1. **Shape.** For every leaf count `n` in 1..64, the peak sizes equal the set
   bits of `n`, largest first.
2. **Membership.** For every `n` in 1..40 and every leaf index `i < n`, a proof
   of leaf `i` reconstructs the root. Sweeping `n` matters: a power of two is a
   single peak and exercises a different walk from a count with many.
3. **Weight is bound.** Raising a leaf's `work` and recomputing MUST change the
   root.
4. **Uncle weight is counted.** For a fixture in which some blocks credit
   uncles, the root's `work` MUST exceed the sum of trunk difficulties. A test
   whose fixture credits no uncles passes vacuously and proves nothing.
5. **Gaps are refused.** Joining two non-adjacent subtrees MUST fail, and
   distinguishably from a hash mismatch.
6. **Difficulty meets.** A join where `left.difficultyNext !=
   right.difficultyStart` MUST be detectable.
7. **Reorg leaves no trace.** For every `keep <= n`, rewinding an `n`-leaf
   accumulator to `keep` MUST equal an accumulator built from `keep` leaves,
   peaks and root included.
8. **Domain separation.** `digest(node) != keccak256(RLP(node))`.
9. **Ordering.** The last leaf of `B_n`'s MMR has
   `commitment == B_n.parentHash`.
10. **Activation.** `B_A.mmrRoot` is 32 zero bytes and is not treated as a
    root.
11. **Peaks are a sufficient checkpoint.** An accumulator rebuilt from stored
    peaks produces the same root.

## Reference implementation

rustock, `crates/core/src/types/mmr.rs`, with tests in the same file. Items
1-8 and 11 are implemented there; 9 and 10 belong with the header-extension and
activation work, which is not yet written.

The implementation split mirrors the proposal split: the structure lives in
`mmr.rs`, and the client-side verification bound the companion proposal
specifies lives in `mmr_difficulty.rs`.

## Unresolved questions

1. **Genesis coverage.** Whether to seed the first leaf with a checkpointed
   pre-activation total difficulty, as discussed under *Activation*.

2. **Mainnet validation.** Per this project's rules, a consensus change is
   checked against real mainnet history from a node's own block store rather
   than reasoned about. That validation has not been run, and for a hard fork
   it is not optional.

3. **The extension version byte.** This proposal assumes version 3 follows
   version 2. If another proposal claims 3 first, the two must be sequenced.

## References

1. Bunz, Kiffer, Luu, Zamani. *FlyClient: Super-Light Clients for
   Cryptocurrencies.* IEEE Symposium on Security and Privacy, 2020.
   Also Cryptology ePrint Archive, Report 2019/226.
2. Zcash Improvement Proposal 221, *FlyClient -- Consensus-Layer Changes.*
   <https://zips.z.cash/zip-0221>
3. Todd. *Merkle Mountain Ranges.* 2016.
4. [RSKIP-351](./RSKIP351), *Miniheader -- block header compression.*

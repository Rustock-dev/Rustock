# Total difficulty, uncles, and why this node's totals are short

A node's stored total difficulty decides which chain it follows. This one's is
short by its uncles' difficulty on thousands of blocks, in a pattern that
depends on how it synced rather than on the chain. That last part is what makes
it more than an accounting error.

## 1. The rule

A block's total difficulty is all the work in the chain up to and including it.
rskj, `Block.getCumulativeDifficulty()`:

```java
BlockDifficulty calcDifficulty = this.header.getDifficulty();
for (BlockHeader uncle : uncleList) {
    calcDifficulty = calcDifficulty.add(uncle.getDifficulty());
}
```

So:

```
total(n) = total(n-1) + difficulty(n) + sum of each uncle's difficulty
```

Uncles count because they are real work on the same chain, mined on a branch
that lost. This is where RSK departs from Ethereum, where uncles affect rewards
but not work.

Fork choice compares exactly this number. `SelectionRule.shouldWeAddThisBlock`,
and rustock's `should_we_add_this_block`, take the chain whose total is larger.

## 2. Why rustock cannot simply copy it

Uncles travel in the **body**. A header does not name them; it commits to them
through `unclesHash` but does not carry them.

rustock syncs headers first. When a header arrives it can only compute a lower
bound -- the parent's total plus the block's own difficulty -- because the
uncles are not there yet to add. `crates/sync/src/total_difficulty.rs` exists to
raise that bound to the exact value once the body arrives, which it calls
settling.

rskj has no such problem: it computes the total when it stores a block it has
already validated, and validation has already checked the uncles.

## 3. What settling does, and the three properties that matter

`settle` is called once per block, when its body arrives. Before crediting the
uncles it re-validates them against the ancestry this node holds. If it cannot,
it credits zero rather than risk overstating. The module says so:

> An uncle is credited only once it passes rskj's uncle rule against the
> ancestry this node holds [...] An uncle that fails is not credited, which
> leaves the total understated, the safe direction, rather than overstated.

Three properties follow:

1. **All or nothing.** `credited_uncles` returns one result for the whole list,
   and `settle` maps any error to zero. One unjudgeable uncle discards the
   difficulty of every uncle the block names.
2. **The ancestry test is strict.** `has_ancestry` walks every ancestor within
   the uncle-generation window and fails if any lacks its uncle list -- which is
   reported whenever that ancestor's body is not held and it is not canonical
   with a freezer entry. Mid-sync, that is common.
3. **There is no retry.** Declining is permanent. Nothing revisits a block when
   the missing ancestry arrives a minute later.

Note what is *not* missing: the block's own body. It has arrived; that is what
triggered settling. What is missing is the **uncle lists of its recent
ancestors**.

## 4. What this produced

Measured on this node with `td_selfcheck`, which needs no second client: a
block's own difficulty and its uncles' are both in the store, so
`td(n) - td(n-1) == difficulty(n) + sum(uncles)` is checkable against the store
itself.

| range | blocks with uncles | short |
|---|---|---|
| #9,288,000 .. #9,300,000 | 7,362 | 3,281 (45%) |
| #9,300,000 .. #9,308,000 | 4,934 | 689 (14%) |
| last 50,000 before the head | 40 sampled | 0 |

First short block: **#9,288,886**, where the shortfall is exactly the two
uncles it names. Short and correct blocks **alternate** -- which rules out a
single catch-up during which nothing settled, because that would cluster.

Two blocks, #9,298,011 and #9,299,893, have a total equal to their parent's:
they contributed nothing at all. `settle` always adds at least the block's own
difficulty, which is non-zero, so those were written by something else and
remain unexplained.

The node accumulates correctly today. The damage is historical, but every total
above it carries the offset.

## 5. Why "understated is the safe direction" does not hold

Understating is harmless when it is **uniform**: if every branch loses the same
weight, their order is unchanged.

This understatement is not uniform. Whether a block's uncles were credited
depends on what this node held when that body arrived -- a property of its sync
history, not of the chain. Two branches representing identical work can be
ranked differently because one was downloaded while ancestry was complete and
the other during a catch-up.

So total difficulty stops being a function of the chain and becomes a function
of how a node happened to fetch it. Two nodes can order the same pair of
branches differently; one node can order them differently depending on arrival
order. That is the part worth fixing.

## 6. Three ways to fix the behaviour

### 6.1 Retry later

Record blocks settled without credit and revisit them once the missing ancestry
arrives.

- Fixes property 3. Shortfalls become temporary.
- Costs a persisted cursor and a background pass.
- Keeps the existing caution intact.
- Does not help while a block is still wrong, so fork choice can misjudge in
  the window.
- Risk: low, purely additive.

### 6.2 Credit each uncle separately

Judge uncles one at a time so that one unjudgeable uncle does not discard the
rest.

- Fixes property 1. Shrinks each shortfall.
- Nearly free.
- Shortfalls still happen and are still permanent: smaller, not rarer.
- Risk: low. The weakest of the three on its own.

### 6.3 Settle after validation rather than on body arrival

Write the exact total where the block is validated, which is where its uncles
are checked anyway, and sum them unconditionally -- as rskj does.

- Fixes all three properties. The total becomes a function of the chain.
- Totals are written later, so the lower bound stands for longer during sync.
- Risk: highest, and it touches fork choice. Wants `mainnet_block_rules`
  over real history before it is trusted.

**Assessment.** 6.3 is the correct fix and 6.1 is the safe one. 6.2 is worth
doing regardless because it is nearly free, but alone it only shrinks the error.

## 7. What a repair does and does not do

`rustock-cli --repair total-difficulty --repair-from 9288886` recomputes
history, summing uncles unconditionally. #9,288,885 is verified correct against
an rskj database of the same chain, which makes it the right seed. It must run
to the **head**, not to the end of the damaged region: every block above the
damage inherits the offset even where its own step is correct.

It needs the node stopped, because it opens the store read-write.

It fixes the stored numbers. It does not change the live path, which will
understate again on the next catch-up. A repair without one of the fixes above
buys a correct history and the same future.

## 8. The durable fix is at the protocol layer

Both options remove the cause rather than the symptom, and both are drafted:

- **Headers carrying their uncles** (`RSKIP-headers-with-uncles`). A header
  message that carries each trunk header with the uncle headers it references.
  Self-verifying, because `unclesHash` already commits to the list: a peer can
  neither add, drop, nor alter an uncle without breaking a commitment in a
  header whose proof of work the receiver checks. Peer layer, so it helps only
  against peers that implement it.
- **Cumulative difficulty in the header**
  (`RSKIP-cumulative-difficulty-in-header`). A `cumulativeDifficulty` field in
  the header extension, making the chain's accumulated work readable from a
  single header. Stronger, because no accumulation is needed at all, but it is
  a consensus change, and a claimed value cannot be verified without the
  uncles -- so it is trustworthy only once enforced.

Neither repairs stored history, and neither helps until peers adopt it. They
are the end state; sections 6 and 7 are what gets this node correct meanwhile.

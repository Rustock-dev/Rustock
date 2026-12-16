# Why marking loaded nodes `saved` breaks a reduced segment set

A node read from the store is written straight back the next time a subtree
containing it is saved, because `try_from_message` builds it with
`saved: false` and nothing marks it otherwise. Measured over a 9,493-block
range: **22,170 of 71,649 nodes read from the store were re-emitted
unchanged** -- 30.9% of reads, 1.44% of writes.

Suppressing that looks free. Against **segbuild-R + segbuild-LLW** it is not:
the replay fails. The reason is not the one you would guess, and not the one
first written here.

## The mechanism, in one measurement

One node, the first 1,200 blocks of chunk `917`, watched through rustock's
own replay:

```
without the fix   written 7x:  #9480602  #9480610  #9480616
                               #9480898  #9480906  #9481109  #9481432
with the fix      written 1x:  #9480602
```

The node is **created once**. The other six writes are re-emissions of a node
that was loaded from the store -- precisely what the flag removes.

Now put that next to the retention window. A replay of a reduced chunk holds
the last `n = 500` blocks of its own writes, and a node's place in that ring
is set **when it is written**:

```
            n = 500 blocks
            |<--------------------------->|
 #9480602   write  (created)
 #9480610   write  -> position refreshed
 #9480616   write  -> refreshed
 #9480898   write  -> refreshed
 #9480906   write  -> refreshed
 #9481109   write  -> refreshed      <-- and READ here
 #9481432   write  -> refreshed
```

Every redundant re-emission was **refreshing the node in the window**. It
never had to survive 500 blocks, because it was rewritten every few dozen.

With the flag, the writes stop after the first:

```
            n = 500 blocks
            |<--------------------------->|
 #9480602   write  (created)
            ...nothing...
 #9481109   READ   -- 507 blocks later. Evicted at 9481102.
                      Not in the window.
                      Not in R: it was written, so the reduction dropped it.
                      MISSING NODE.
```

`9481109 - 9480602 = 507`, seven blocks past the window. That is the whole
failure.

## Why the listing does not cover it

segbuild-LLW exists for exactly this -- nodes that outlive the window are
listed with the block after which they may be dropped. This node is not in
the listing, and it should not be: **the listing was measured under the old
behaviour**, where the node was refreshed every few dozen blocks and its
observed residency never exceeded `n`.

So the flag does not merely change performance. It changes the residency of
written nodes, which is the quantity the listing records. A listing built
before the flag describes a client that no longer exists.

## What is *not* the cause

Three plausible explanations were checked and ruled out. They are recorded
because each is the sort of thing that gets proposed again.

**Not the subtree skip.** `collect_for_save` returns early on a saved node,
before recursing into children, so a saved parent hides its whole subtree.
That looks alarming against a reduced store -- but a node's materialised
children were themselves loaded, so they are imports and R has them. The
early return is sound here.

**Not in-place mutation.** Nodes are immutable: *"the only `&mut self` method
is `save`, which merely sets the `saved` flag"*. A modification builds new
nodes, which carry `saved: false`.

**Not clone inheritance.** The hand-written `Clone` copies `saved`, which is
sound because a clone has identical content, so if the original is stored the
clone is too. Nothing builds a *changed* node by cloning.

**Not re-creation.** An earlier failure in this family did involve a node
written twice 1,883 blocks apart -- a storage cell returning to a previous
value, so the same bytes and the same hash. That one turned out to be an
unrelated wrapper bug (`a-missing-node-that-was-not.md`). The node here is
created once; its repeated writes are re-emissions, not re-creations.

## A false illustration, and why it was false

An earlier version of this document drew:

```
        P      "read from the segment"
       / \
      A   C    "C: written by the replay"
```

That cannot happen. A parent's hash is a function of its children's, so if
`C` is new then its parent is a new node too -- `P` as read from the store
cannot have a newly-written child. Either both are read or both are written.
The diagram described a trie that cannot exist, and the conclusion drawn
from it was wrong.

## What this means for the sets

The existing R and LLW sets took 29 hours to build and are validated on both
clients. They are correct **for a client that re-emits loaded nodes**.

Adopting the flag means rebuilding both, because the residencies change --
and the rebuilt LLW would be *larger*, since nodes that were previously kept
fresh by re-emission must now be listed explicitly. That cost is the real
price of the 1.44% write saving, and it is not obviously worth paying.

If both are wanted, the cheap option is to mark `saved` only when the backing
store is complete, leaving the reduced replay as it is. The optimisation then
applies to the node in normal operation, where the 30.9% is a pure waste, and
the reduced replay keeps the behaviour its listing was measured against.

## The rule this suggests

A retention window measures *when a node was last written*. Anything that
changes **how often a node is written** therefore changes what the window
holds, even when it changes nothing about correctness. Before removing a
redundant write, ask what is measuring writes.

## See also

* `segment-derivability.md` -- why writes are droppable, and the measurements.
* `a-missing-node-that-was-not.md` -- a missing node in the same family that
  was an instrument bug. Same symptom, unrelated cause.

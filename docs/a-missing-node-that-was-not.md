# When a missing node is your own instrument

segbuild-R drops the nodes a range writes, because re-executing the range
produces them again (`segment-derivability.md`). A second client reading that
set is the real test of the idea, and rskj passed it:

```
Executed 96596 blocks from 9133348 to 9229943; every state root matched
```

That is chunk `095` from the reduced set with its declared `R+LLW:500`
listing, through `SegbuildLlwTrieStore`, with no fallback to the original.

Getting there took most of a day, and nearly ended in the wrong conclusion.
This records the wrong turn, because the symptom was convincing and the shape
of the mistake will recur.

## The symptom

```
block     = 9136372
tx        = 4f8318f2282a84bcedfa5691f123cd47bde884bb27b10936dc454dd9fb15d220
node      = 71e1a7105a12465127d88f076da7040d1e90051c09e9eae5239f1899a22aa8de
stateRoot = 58de20c277c25bbf0fce19ceb457842886c1cefd66b38bd790c049ecc6c64890
key       = 00f0c1e779515f0ddce283e1844c5d63...
```

Everything about it pointed at a design-level incompatibility:

| observation | the reading it invited |
|---|---|
| the node is in RW, absent from R | the reduction dropped something needed |
| rustock **writes** it, never fetches it | so the reduction was right *for rustock* |
| it is in the previous chunk's R | so it pre-existed; it is not range-local |
| retaining **every** write changes nothing | so retention is not the issue |

Four experiments, each ruling something out, converging on: *the two clients
draw the read/write line differently, so a set reduced by one is unusable by
the other.* That is a real hazard -- `trie-segments-design.md` §6.9d -- and it
fitted every fact above.

It was wrong.

## The actual cause

The store written to hold the replay's own writes served a node from the
chunk like this:

```java
return reads.retrieve(hash);          // wrong
```

`SegbuildTrieStore.retrieve` builds its `Trie` with **itself** as the store.
So every lazy child of a chunk-served node resolved directly against the
chunk and never saw what the replay had written. The fix:

```java
return reads.retrieve(hash).map(t -> Trie.fromMessage(t.toMessage(), this));
```

One line. The replay went from failing at 45 seconds to replaying 96,596
blocks clean.

## Why the symptom read as a design fault

The lost reference only matters for a node reached *through* a chunk-served
parent, so the failure arrives thousands of blocks after the cause and names
a node that is genuinely absent from the chunk -- which is true, and
irrelevant. Every fact gathered was correct. The inference joining them was
not.

Two claims made along the way were refuted by instrumenting the client
rather than reasoning about it:

* *"rskj never produces that node."* It does -- `#9134489: rskj WROTE it`,
  the same block rustock writes it.
* *"rskj inherits it by reference without loading."* Also no. It wrote it, the
  store held it, and a read at `#9134494` was served from memory. The only
  read that failed was the one that escaped the wrapper.

## Why the node is written twice at all

Because a storage cell returned to a value it had held before. Trie nodes are
content-addressed, so the same value is the same node, and a cell that goes
`V -> W -> V` produces, destroys and re-produces one hash. Watching the node
through rustock's replay shows exactly two creations, 1,883 blocks apart, and
no reads:

```
WATCH #9134489: written by the replay
WATCH #9136372: written by the replay
```

That is why it is written without ever being fetched, and it is ordinary
rather than exotic. Both clients do it, which is why dropping it is safe.

## Telling the two apart next time

A missing node says *what* is absent, never *why*. Before concluding that two
clients disagree:

1. **Instrument both sides for the same node.** One line each -- log every
   write and every read of one hash. Had this been done first it would have
   shown rskj writing the node and the wrapper never seeing the failing read,
   in one run.
2. **Remove the variable you built most recently.** The reduction was weeks
   of measurement; the store wrapper was an hour old. The new thing is the
   suspect.
3. **A design incompatibility should fail early and often.** This failed once,
   3,024 blocks in, at a node with an unremarkable history -- too specific for
   a structural mismatch, which should have been the tell.
4. **Check that a wrapper preserves what it wraps.** A store that hands back
   objects built against the inner store has not wrapped it; it has leaked it.

## See also

* `segment-derivability.md` -- why writes are droppable, with measurements.
* `trie-segments-design.md` §6.9d -- a segment cannot validate a read the
  builder never made. Real, and not what happened here.

# Why most of a segbuild segment can be thrown away

A segbuild segment holds every trie node its build **read or wrote**
(`WindowStore`: `put` inserts, `get` inserts on a hit from any layer).
Measured against this node's own set, between 79% and 97.5% of a segment is
not needed to replay its range. This is why.

The short answer is **derivability**. It is not locality, and it is not that
the discarded nodes go unread — both of those are true-ish statements about
the data that turn out to be the wrong explanation.

## The criterion

> A node is required in the segment **iff the replay must obtain it from
> outside**: it existed before the range, and the range reads it.

A node the range *writes* can never qualify. By the time anything reads it,
the replay has already produced it. So it can be dropped no matter how often
it is read, by whom, or how soon.

That is the whole argument. Everything below is about magnitude.

## Four lines that show it

```
block 1: reads  A's old leaf      <- pre-existing, REQUIRED
         writes A's new leaf
block 2: reads  A's new leaf      <- read back, NOT required: block 1 made it
         writes A's newer leaf
```

The segment holds all three leaves and the path nodes above them. A minimal
segment holds only the first. The middle leaf is read, and is still
removable, because replaying block 1 reconstructs it.

## Why "they are never read back" is the wrong explanation

It is the natural guess, and the data refutes it for the case it would have
to cover. Instrumenting a replay to count writes that are later read back
through the store:

| segment | blocks | written | read back within the range |
|---|---|---|---|
| `919-9490770-9491161` | 392 | 45,499 | 42,007 (92.3%) |
| `918-9490087-9490769` | 683 | 86,948 | 80,416 (92.5%) |
| `917-9480594-9490086` | 9,493 | 1,538,085 | 1,498,684 (97.4%) |

`919` is 392 blocks and `REROOT_EVERY` is 500, so that replay never drops its
materialized tree and never re-reads on that account. Its 92.3% is not an
artifact of re-rooting. Written nodes are read back constantly, and are
removable anyway.

Read-back frequency and neededness are independent. Conflating them is easy
because both are about "is this node used", but one asks *who supplies it*
and the other asks *whether anyone touches it*.

## Why locality is also the wrong explanation, and what it does explain

Locality does not make a written node droppable — derivability does that on
its own. What locality sets is **how much** dropping them removes:

```
saving  ~=  |W| / (|W| + |R_external|)
```

where `W` is what the range writes and `R_external` what it imports. The
saving is 94% rather than 50% because a range writes far more than it reaches
outside itself for. That ratio sharpens with range length:

| segment | blocks | stored | required | removed |
|---|---|---|---|---|
| `919` | 392 | 5.3 MB | 1.1 MB | 79.1% |
| `917` | 9,493 | 156.8 MB | 9.7 MB | 93.8% |
| `052` | 137,320 | 1475.0 MB | 85.4 MB | 94.2% |
| `088` | 136,556 | 1811.0 MB | 45.6 MB | 97.5% |

A range 350x longer imports only about 5x more. `088` replays 136,556 blocks
on 409,753 imported nodes.

So the two facts sit either side of the range boundary, and only the first
is about this question at all:

* **inside** the range that wrote them, most written nodes *are* read back;
* **outside** it, almost none are — a range imports on the order of 5% of a
  range's write volume from the whole of prior history;
* **neither** is why they can be dropped.

The underlying mechanism is ordinary trie shape. Every block rewrites the
root and the upper path nodes for each account it touches, and the next block
supersedes them. Those versions are read heavily by the blocks immediately
following and are of no interest to anything else.

## What this licenses, and what it does not

A reduced segment is sound for **replaying its range from its first block
with this client**, which is what the measurement verified: every state root
was checked against its header, so a reduced segment is only produced from a
replay that verified end to end.

It is not a thinner general-purpose segment set. By
`trie-segments-design.md` §6.9d a segment is sound for the code that sealed
it, and dropping the written nodes removes the margin that covers a consumer
which seeds from inside a range, replays part of one, or reads the end state
without replaying.

The within-range measurement says how thin that margin now is. Because ~92%
of the written nodes are actively read during the replay, such a consumer
would not fail occasionally — it would fail almost immediately. A reduced set
is a replay-from-the-start artifact, and should carry its own contract rather
than be offered as a drop-in replacement.

## Tools

* `crates/cli/examples/segment_read_set.rs` — measures one segment: stored
  against required, and writes against writes-read-back.
* `crates/cli/examples/segbuild_reads_only.rs` — builds a reduced copy of a
  whole set, in parallel, leaving the input untouched.

Both are read-only against the input and safe to run beside a live node.

## See also

* `segbuild-continuous-design.md` §2.1 — what a segment holds, as against
  what it would need to hold; §2.1a — the measurement method.
* `trie-segments-design.md` §6.9d — a segment cannot validate a read the
  builder never made.

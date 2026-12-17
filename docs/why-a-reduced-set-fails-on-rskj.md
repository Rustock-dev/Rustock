# Why a reduced segment set fails on rskj, and why the failure lies

17 of 117 chunks of segbuild-R + segbuild-LLW failed a full rskj replay. The
whole defect was **41 distinct trie nodes**. Finding that took most of a day,
because the failures are reported thousands of blocks away from their cause.

This document records the mechanism, the measurements, and -- at the end --
the three wrong answers, because each is the sort of thing that gets proposed
again.

## The flaw, in one sentence

A reduction built from *rustock's* read set deletes the nodes
`repair_chunk` had added for *rskj's* read set, and a chunk that is short of a
node does not fail: it answers "absent".

## 1. rskj reads a cell rustock does not

`BridgeSupport.save()` runs after every Bridge transaction and saves six
providers. Five guard against saving a value nobody touched --
`FeePerKbStorageProviderImpl`:

```java
private void saveFeePerKb() {
    if (feePerKb == null) { return; }   // untouched: no read, no write
    ...
}
```

`LockingCapStorageProviderImpl` has no such guard:

```java
public void save(ActivationConfig.ForBlock activations) {
    if (!activations.isActive(RSKIP134)) return;
    Coin currentLockingCap = getLockingCap(activations).orElse(null);  // reads storage
    bridgeStorageAccessor.saveToRepository(LOCKING_CAP.getKey(), currentLockingCap, ...);
}
```

`getLockingCap` calls `initializeLockingCap()` whenever its field is uncached,
which is a repository read. So **after RSKIP134, every Bridge transaction
reads `lockingCap` and writes the unchanged value back**, including
`updateCollections()`, which has nothing to do with the cap.

rustock reads that cell only where the cap is used -- `get_or_init_locking_cap`
and `locking_cap_would_allow` in `bridge/peg.rs`. For `updateCollections()` it
never walks there, so the path nodes never enter its read set.

## 2. The reduction deleted the repair

`repair_chunk.rs` exists for exactly this and says so:

> The build captured exactly the nodes *rustock* read. A client whose read set
> is a superset -- rskj reads storage version cells and precompile accounts
> that rustock never consults -- walks off the captured subtree and gets a
> wrong answer, not an error.

Commit `f9282fa` applied it to the RW chunks. `segbuild_reads_only.rs` then
built R by keeping what a **rustock** replay reads, and the repair nodes are
by construction the ones rustock never reads. The reduction removed them and
reinstated the bug.

**Any reduction of a segbuild set must be followed by `repair_chunk`.**

## 3. The failure lies about where it is

This is the part that cost the day. A missing node is **not** fatal.

Measured on `065-6543282-6583472`, watching one node through a strict replay:

```
1023 lookups of 711f26bd...   1023 MISS   0 hit
first miss  #6543282  (the chunk's first block)
fatal miss  #6549407  (6125 blocks later)
```

The replay absorbed **1022 silent misses** and only died on the 1023rd.

Two things make that possible:

* **The read is answered "absent".** The provider's `getLockingCap` returns
  `Optional.empty()` -- note it does *not* lazily initialize; only
  `LockingCapSupportImpl` does. `save()` then calls
  `saveToRepository(key, null, ...)`, and `getSerializedData` returns null for
  a null object, so it deletes a cell rskj already believes is absent. No
  change.
* **The state root still matches.** A Merkle root is computed from stored
  child *hashes*. A node that is never materialised still contributes its hash
  to its parent, so an unread subtree costs nothing as long as nothing
  modifies it.

rskj therefore believed the locking cap was unset for 6,125 blocks while
every state root matched. It died on the first read where the value was
actually *used*: a plain value transfer to `0x01000006` -- a peg-out -- in a
different transaction from the 1,022 benign ones.

**So the block, transaction and node in a `FAILED` line are where the
consequence surfaced, not where the defect is.** Do not reason backwards from
them. Use `-Dsegbuild.watch=<hash>`, which reports every lookup of a hash with
its block and whether it hit, or `-Dsegbuild.miss.stack`, which names the
caller.

It is fail-safe in the cases that matter: if a transaction *uses* a wrongly
absent value, the computed root diverges immediately. Only unused values stay
quiet.

## 4. The delta

Collected by replaying each failing chunk with `--fallbackSet` pointed at the
complete RW set and logging every node served (`RecordingFallbackStore`).
All 17 chunks then completed.

| | |
|---|---|
| chunks repaired | 17 of 17 |
| nodes served | 59 |
| distinct nodes | **41** |
| `lockingCap` | 39 |
| `feePerKb` | 2 |
| non-Bridge accounts | 7 distinct addresses |

For 11 of the 17, the first fetch is at *exactly* the offset where the strict
run failed. For the 6 `lockingCap` chunks it is far earlier -- offsets 0 to 8
-- which is the silent-miss window of §3 made visible.

## What is *not* the cause

**Not residency measurement.** LLW records how long a written node must be
kept. Rebuilding it to measure from a node's creation rather than its last
write is defensible on its own merits (+5.5% listing, removes a dependence on
re-emission) but changed nothing here: old and new listings fail identically,
at the same block, on the same node.

**Not the read pattern.** rustock carries its trie in memory and re-seeds
every 500 blocks, rskj every block, so rustock plausibly reads less. Replaying
with `--reroot 1`, which re-seeds every block, still gave 0 misses.

**Not the instrument.** Serving a miss from a fallback returns a `Trie` bound
to the fallback, whose children then resolve there unrecorded; rebinding to the
primary store fixes the under-count. Suspecting that rebind of perturbing the
measurement, it was reverted and the run repeated: identical fetches. The
rebind is still correct, and still wanted, but it was not the cause.

## See also

* `segment-derivability.md` -- why writes are droppable, and the measurements.
* `saved-flag-versus-reduced-segments.md` -- the retention window and
  re-emission.
* `a-missing-node-that-was-not.md` -- a missing node in the same family that
  was an instrument bug. Same symptom, unrelated cause.

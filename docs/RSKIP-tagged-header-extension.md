---
rskip: pull_request_number_here
title: Tagged header extension fields
created: 29-DEC-26
author: SDL (@SergioDemianLerner), Claude Opus 5
purpose: Sca
layer: Core
complexity: 1
status: Draft
description: Give every field of the RSKIP-351 header extension a numeric id, written in ascending order, so that a new field costs an id rather than a new extension version and a reader finds each field by name rather than by offset.
---

|RSKIP          |pull_request_number_here           |
| :------------ |:-------------|
|**Title**      |Tagged header extension fields |
|**Created**    |29-DEC-26 |
|**Author**     |SDL, Claude Opus 5 |
|**Purpose**    |Sca |
|**Layer**      |Core |
|**Complexity** |1 |
|**Status**     |Draft |

## Abstract

This RSKIP replaces the positional layout of the [RSKIP-351](./RSKIP351)
header extension with a tagged one. Each field in the extension body is
preceded by a one-byte id that names it; the ids in a body must ascend
strictly, and an id no field is assigned makes the block invalid.

A new extension version, 4, carries this layout. The four fields Rootstock
carries today are assigned ids 1 to 4: the logs bloom, the RSKIP-144 sublist
edges, the RSKIP-535 base event, and the RSKIP-MMR accumulator root.

The change is to how extension fields are written, not to what they mean.
Every field keeps its own encoding, its own size limits and its own
activation.

## Motivation

### The cost of a positional layout

RSKIP-351 moved the logs bloom out of the header and put a commitment in its
place, so that new fields could be added without changing the header format.
That solved the header. It left the extension body itself positional: a
reader knows which field is which by counting elements, and the count it
expects comes from the version byte.

Each new field has therefore cost a version. Version 1 carried the bloom and
the edges. Version 2 inserted the base event before the edges. A version
carrying an accumulator root inserts it before the base event. Three fields,
three versions, and the position of every field moved each time.

The cost is paid by every reader. A node that does not know the newest
version cannot read the fields it does know, because it cannot locate them:
their offsets depend on how many fields the versions above it added.

### A positional body read under the wrong version

The sharper problem is that reading a body under the wrong version does not
fail. A version-3 body read as a version-2 one yields three elements of the
right shapes in the wrong roles: the accumulator root is taken for the base
event, and the base event for the edges. Nothing about the result is
malformed. The reader gets values, carries on, and commits to them.

Positions mean something only to a reader who already knows the entire
layout. A body that says what each of its fields is can be read correctly by
a reader that knows some of them, and refused outright by one that does not.

## Specification

### The tagged body

From the activation height, the extension body is a list of alternating id
and value elements:

```
blockHeaderExtensionEncoded = RLP(id₁, value₁, id₂, value₂, …, idₙ, valueₙ)

blockHeaderExtensionHash    = keccak256(RLP(1, keccak256(logsBloom),
                                            id₂, value₂, …, idₙ, valueₙ))
```

Each `idᵢ` is a single byte, written as RLP writes a byte. Each `valueᵢ` is
the field's encoding, unchanged from the version that introduced it.

The hash substitutes `keccak256(logsBloom)` for the bloom exactly as versions
1 to 3 do, and for the same reason: a peer verifies the commitment without
being sent 256 bytes it may already hold. No other field is treated
specially.

### Field ids

| id | field | introduced by |
|----|-------|---------------|
| 1 | `logsBloom` | [RSKIP-351](./RSKIP351) |
| 2 | `edges` | [RSKIP-144](./RSKIP144) |
| 3 | `baseEvent` | [RSKIP-535](./RSKIP535) |
| 4 | `mmrRoot` | RSKIP-MMR |

Ids are assigned in the order the fields were introduced. That is a
convenience for readers of this table, not a rule: what consensus requires is
only that the ids in a body ascend.

Id 0 is not assigned and never will be. RLP writes a zero byte as the empty
string, so an id element of zero length denotes id 0 and is refused as any
other unassigned id is.

### The consensus rules

A node MUST refuse a block whose extension body breaks any of:

1. **The elements pair up.** A body with an odd number of elements is
   invalid.
2. **Each id is one byte.** An id element longer than one byte is invalid. A
   longer element is not a larger id; it is a body laid out some other way.
3. **The ids ascend strictly.** Each id must be greater than the one before
   it. Equal ids are invalid, as are descending ones.
4. **Every id is assigned.** An id this specification does not assign is
   invalid.
5. **The bloom is present.** A body without id 1 is invalid.

Each field keeps the constraints it already had. `baseEvent` may not exceed
`BASE_EVENT_MAX_SIZE`; `mmrRoot` is exactly 32 bytes. These are checked once
the field is located, as before.

### Absence and emptiness

A field a body does not carry is absent. There is no position held open for
it, so there is nothing to fill with an empty value.

This differs from version 2, which always emits a base event and writes an
empty one where the field is unset. Under a tagged body the two are distinct:
no id 3 means no base event, and id 3 with an empty value means an empty base
event. They encode differently and therefore commit differently.

### Activation

A new extension version, 4, denotes the tagged layout. From the activation
height every block header's extension version MUST be exactly 4, until a
later consensus change increments it.

Versions 1, 2 and 3 remain valid below the activation height. A node must
keep reading them to validate history.

### Strict ascent and the canonical encoding

Ascending ids give one set of fields exactly one encoding. Without that rule
a body could carry the same fields in any order, each ordering hashing
differently, and a block would have as many valid commitments as its fields
have permutations. Two nodes could then agree on every field of a block and
disagree on its hash.

Strictness, rather than mere ascent, is what excludes a repeated id. A body
carrying two blooms leaves which one counts to the reader, and two readers
may answer differently.

## Rationale

### Refusal rather than skipping

An unknown id could be skipped instead of refused, which is what a
forward-compatible format usually does. It must not be here.

A field some nodes read and others skip is a field two nodes commit to
differently. Because the extension is hashed into the header, the
disagreement surfaces as a hash mismatch rather than as a rule violation, and
nothing in either node's logs says which field caused it. Refusing an unknown
id turns a silent split into a rejected block.

This is the ordinary hard-fork discipline: a node that does not implement a
consensus change must reject the blocks it produces, not accept them with the
parts it understands.

### One byte for an id

A byte allows 255 assigned fields. The extension has accumulated four in the
years since RSKIP-351, and a field is a consensus change each time. A larger
id would cost a byte in every header for a range that will not be reached.

A later specification that needs more can assign a high id to mean "a wider
id follows", which costs nothing until it is used.

### The bloom's inherited asymmetry

Hashing the bloom and carrying every other field raw is inherited from
RSKIP-351 rather than reconsidered here. The asymmetry is justified by the
bloom's size: 256 bytes a verifier often already holds. No other field is
large enough for the substitution to pay for the preimage it forces the
verifier to obtain.

### The version byte's remaining role

The tagged layout could have replaced the version byte entirely, the ids
making the body self-describing. Keeping it costs one byte and buys a clean
refusal: a tagged body offered under version 2 does not parse as a version-2
body, and a positional body offered under version 4 does not parse as a
tagged one. Without the version byte the two layouts would have to be told
apart by inspection.

## Backwards compatibility

Requires a hard fork. All consensus nodes must be updated.

- The block header **format** is unchanged. The commitment rides in the
  RSKIP-351 extension, in the slot the logs bloom used to occupy.
- Federation HSMs need no firmware change, for the reason RSKIP-351 gives.
- Blocks below the activation height are unaffected and keep extension
  version 1, 2 or 3.
- A node that does not implement this RSKIP rejects post-activation blocks as
  having an unknown extension version, which is the intended behaviour for a
  hard fork.
- The fields themselves are unchanged, so a block's bloom, edges, base event
  and accumulator root mean after the fork exactly what they meant before it.

## Test cases

A conforming implementation should satisfy at least:

1. A body carrying all four fields round-trips, and its version is 4.
2. Every subset of the optional fields round-trips, the bloom always present.
3. An absent base event and an empty one encode differently and hash
   differently.
4. A body whose ids descend is refused.
5. A body repeating an id is refused.
6. A body naming an unassigned id is refused, including id 0 written as the
   empty string.
7. A body without the bloom is refused.
8. A body with an odd number of elements is refused.
9. A body whose id element is longer than one byte is refused.
10. An `mmrRoot` that is not 32 bytes, and a `baseEvent` past its maximum,
    are refused once located by id.
11. A tagged body and a positional body carrying the same field values hash
    differently.
12. A tagged body does not parse under versions 1, 2 or 3.

## Reference implementation

rustock implements this in `crates/core/src/types/header_extension.rs`, as
`BlockHeaderExtension::V4` with `ExtensionFieldId`. Cases 1 to 12 are covered
by the tests in that module.

## Unresolved questions

1. **The activation height.** Not proposed here.
2. **Whether version 3 ships at all.** If tagged extensions activate at or
   below the height RSKIP-MMR would, the positional version-3 layout is never
   used on a live chain and could be dropped from implementations rather than
   maintained.
3. **The extension version byte.** This proposal assumes version 4 follows
   version 3. If RSKIP-MMR does not ship, the tagged layout is version 3.

## References

- [RSKIP-351](./RSKIP351): block header extension
- [RSKIP-144](./RSKIP144): parallel transaction execution, which introduced the edges
- [RSKIP-535](./RSKIP535): the base event
- RSKIP-MMR: the accumulator root

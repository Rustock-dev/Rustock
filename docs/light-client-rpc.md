# The light-client RPC methods

Four methods a client can check for itself, and the one rule they share.

They exist because the ordinary JSON-RPC surface answers every question with
a number the node asserts. `eth_getBalance` returns a balance.
`eth_estimateGas` returns an estimate. A client that cannot execute anything
has no way to tell a correct answer from a fabricated one, and for a wallet
that is the whole problem: the node it talks to is chosen by a URL in a
config file.

| method | question | rskj |
| --- | --- | --- |
| [`rsk_getStorageNodes`](#rsk_getstoragenodes) | what is in this contract's slots? | no |
| [`rsk_getStateNodes`](#rsk_getstatenodes) | what is under these raw trie keys? | no |
| [`rsk_getTrieValues`](#rsk_gettrievalues) | what are the bytes behind this hash? | no |
| [`rsk_callWithProof`](#rsk_callwithproof) | what does this call return, and what will it cost? | no |

rskj implements none of them. They are additive — no rskj method changes
behaviour or shape — so a client written against rskj keeps working, and one
written against these degrades to method-not-found, which reads as "answers
are unproved here".

Each is implemented at `crates/rpc/src/proof.rs` (the first two) and
`crates/rpc/src/call_proof.rs` (the last two).

---

## The rule they share

**A unitrie node is addressed by the hash of its own message.**

That one fact is the entire security construction. A client holding a header
it validated knows the state root. It indexes the returned nodes by hashing
each one, starts at the root, and follows only references it has already
verified. A node the server invented hashes to something nothing points at,
so it is unreachable; a node the server altered hashes to the wrong thing, so
the reference misses. There is nothing left for a server to lie about except
staying silent.

So **no Merkle branches accompany any of these responses**. The nodes are the
proof. Supplying branches would supply the same nodes twice.

This is not invented here. rskj's `rsk_getTransactionReceiptNodesByHash`
already answers with `HexUtils.toUnformattedJsonHex(node.toMessage())` for
each node of `Trie.getNodes(...)`, so a hex array of node messages is RSK's
established shape for a Merkle proof. These methods reuse it.

### Three outcomes, not two

A client verifying one of these walks must distinguish:

- **present** — the walk reaches the key and it holds a value;
- **absent** — the walk reaches a node that shows, on its own terms, that the
  key is not below it. This is a *proof*, as good as an inclusion proof, and
  a new wallet's first balance query is for an address that has never been
  used, so it is the common case rather than the edge one;
- **incomplete** — the walk cannot continue, because a node it needs is not
  in the response.

Collapsing the last two is how a light client gets fooled: if a missing node
read as an absence, any node could deny any account by staying quiet.
`rustock_trie::proof::verify_path` keeps them apart —
`Outcome::Value`, `Outcome::Absent`, `ProofError::Incomplete` — and so does
the server, which answers an incomplete walk with a JSON-RPC error naming the
node it could not produce, never with a result.

### What the trie holds, and where

RSK has no Merkle-Patricia trie and no separate storage tries. One binary
radix trie with path compression holds accounts, code and storage together,
which is why one node set can cover all three.

| thing | key |
| --- | --- |
| account record | `0x00 ‖ keccak(addr)[0:10] ‖ addr` (31 bytes) |
| code | `account_key ‖ 0x80` |
| storage prefix | `account_key ‖ 0x00` |
| storage slot | `account_key ‖ 0x00 ‖ keccak(slot)[0:10] ‖ strip_leading_zeros(slot)` |

The account record is `(nonce, balance, stateFlags)`. It contains **no**
`codeHash` and **no** `storageRoot` — unlike Ethereum's, where proving the
record proves both. On RSK they are separate keys and need separate walks.
This is the single sharpest difference for anyone porting a verifier, and
`eth_getProof` here will not send either field unless you ask for its proof
too, precisely so that an unprovable value never sits next to a real proof
looking checked.

---

## `rsk_getStorageNodes`

```
rsk_getStorageNodes(address, [slots], block)
```

For each slot: whether it is held, its value, and the unitrie nodes from the
slot's key — or from where the key leaves the trie — up to the block's state
root.

The convenience layer. It takes an address and slot numbers rather than trie
keys, and it hands back the value beside the walk so a caller that trusts the
node does not have to decode anything. A caller that does not trust it
ignores the value and recomputes it from the nodes.

Storage values are stored stripped of leading zeros, so they are at most 32
bytes and always sit inside their node. This method is therefore unaffected
by the long-value gap below.

---

## `rsk_getStateNodes`

```
rsk_getStateNodes(blockHash, [keys])
```

For each **raw trie key**, the nodes from where its walk ends up to the state
root of that block; or null if this node does not hold the header, or the
state at its state root. At most 64 keys, each at most 128 bytes.

The general form. Because the keys are the trie's own, one call can prove a
contract's code and several of its slots together, and a client that
understands the key layout above needs nothing else.

A **block hash**, not a number and not a tag. A client verifies against a
state root, and it holds state roots only for headers it has. A number would
make it trust the node's own mapping from number to hash.

> ⚠️ **Known defect — [#461](https://github.com/Rustock-dev/Rustock/issues/461).**
> This returns node *messages* only. A node whose value is over 32 bytes
> carries `keccak(value)` and a length in place of the bytes, so a walk to a
> code key arrives with the code missing and `verify_path` answers
> `Outcome::Absent` — *this contract has no code*. Every real contract on
> mainnet has code over 32 bytes. Not yet fixed: the response shape is
> rskj's, whose own `rsk_getTransactionReceiptNodesByHash` has the same gap,
> so changing it is a compatibility decision pending a cross-check with the
> rskj developers. `eth_getProof` with `includeCode` is affected the same
> way.

---

## `rsk_getTrieValues`

```
rsk_getTrieValues([valueHashes]) -> [value | null]
```

The bytes stored under each hash, positionally, or `null` where this node
does not hold them. At most 64 hashes.

### Why it is a separate method

A value over 32 bytes does not fit in its node, so the node commits to it by
hash and the bytes live beside the trie. For the calls a wallet makes, one
kind of value crosses that line: **contract code**. Account records are a
short RLP; storage slots are stored stripped. So in practice this method
fetches code.

It cannot be replaced by `rsk_getStateNodes`, for three reasons:

1. `rsk_getStateNodes` does not return long values at all (#461 above).
2. Wrong key. A client that has just verified a node holds a **value hash**.
   `rsk_getStateNodes` wants a **trie key**, which is a different thing and
   requires already knowing whose code it is.
3. Cacheability, which is the point of the method.

### No block parameter, on purpose

A trie value is content addressed. The bytes whose keccak is `h` are the same
bytes at every block, on every node, forever. So the request needs nothing to
anchor it, the answer never changes, and it can be cached permanently — by
the client, by a proxy, or by a CDN, with `Cache-Control: immutable` and no
code at all. A fetch keyed `(blockHash, key)` would be a different request at
every block for bytes that never changed, and could not be cached past one.

No trust is involved either way: the client checks `keccak(blob) == h` and
discards anything that fails, so a lying server can only fail to answer. An
unheld hash is `null` rather than an error, because the node cannot tell a
pruned value from a fabricated hash and neither can the client.

Node messages and long values share one key space and one keccak, so asking
for a node's hash returns that node's message. There is no flag separating
them and no need for one — the caller knows what it asked for, and verifies
the same way either way.

---

## `rsk_callWithProof`

```
rsk_callWithProof(callObject, blockHash [, options])
```

A local call, what it costs, and every unitrie node the execution read.

```json
{
  "gasEstimate": "0x91ec",
  "derivation": {
    "peak": "0x91ec",
    "gasUsedPlusRefund": "0x91ec",
    "usedFallback": false,
    "callWithValue": false
  },
  "stateRoot": "0x…",
  "nodes": ["0x…", "…"],
  "valueHashes": ["0x…"],
  "values": ["0x…"],

  "output": "0x…",          // only with includeOutput
  "success": true           // only with includeOutput
}
```

`stateRoot` is repeated for convenience and is **not evidence**. A client
that reads the root out of the response rather than out of its own header has
verified nothing.

### Why it is not named after gas

It was `rsk_estimateGasWithNodes` while the estimate was all it answered. One
execution establishes more than that, and all of it is already paid for: the
gas, the derivation the estimator used, the program's output, and the witness
that proves any of them. Naming the method after one of its outputs would
mean a second, near-identical method the first time a caller wanted another —
with its own witness, its own execution, and the two free to disagree. So it
is named for what it does: it performs a call and proves it. The gas estimate
is the first service, not the definition.

### Verifying one

1. Take the state root **from your header**.
2. Index `nodes` by the keccak of each message.
3. Index `values`, and your cache, by the keccak of each blob.
4. Re-execute the call against a store backed by nothing but those two
   indexes, at the same gas cap. **A lookup neither index can answer aborts
   verification.** It is never an absent key — and a long value you neither
   received nor had cached is such a lookup: fetch it with
   `rsk_getTrieValues` and start again, or fail.
5. Recompute the estimate and compare.

Step 4 is the security property; step 5 is where implementations differ.

### Why one execution is enough

RSK's estimator is single-pass (`crates/execution/src/gas_estimator.rs`).
Binary search would read a different node set per probe, and the response
would have to carry one set per probe together with an argument about why the
search converged. One execution means one node set and no such argument.

`derivation` publishes the three quantities the estimator used, so a verifier
can check *which* rule produced the number:

- **`peak`** — the high-water mark of the transaction's own program, counting
  a callee's whole allowance from the moment it is handed over. A contract
  calling out with a generous fixed stipend needs the peak, not the total, or
  the transaction runs out of gas at the estimate.
- **`gasUsedPlusRefund`** — what was spent before the end-of-transaction
  refund.
- **`usedFallback`** — some call was handed every unit its caller had left,
  so the peak is an artefact of the cap and `gasUsedPlusRefund` is the answer
  instead. Reachable only on RSK, which never adopted EIP-150's 63/64
  retention.
- **`callWithValue`** — a CALL transferred value, so the callee's 2,300-gas
  stipend is covered.

### Long values and caching

Measured on mainnet at **#9,238,111**:

| call | estimate | nodes + values | witness bytes |
| --- | ---: | ---: | ---: |
| rBTC transfer to a fresh address | 21,000 | 37 | **2,605** |
| RIF `transfer`, recipient holds some | 37,292 | 120 | **46,674** |
| RIF `transfer`, fresh recipient | 52,292 | 118 | **46,546** |

Three things these settle.

**It is shippable.** Under 50 KB for a token transfer, against the ~15 GB of
state a client would otherwise need.

**Code is the witness.** 38,542 of the RIF transfer's 46,674 bytes are two
code blobs — the token's own 16,400 plus a 22,142-byte implementation,
because RIF is a proxy. Every trie node together is about 8 KB. Witness size
is governed by how much *bytecode* a call touches, not by how much state it
reads.

**Absence is cheaper.** The fresh-recipient transfer reads *fewer* nodes
(118 against 120) while costing 15,000 more gas. The intuition that proving
absence needs extra material is wrong.

Since code never changes, `options` lets a client stop paying for it twice:

| field | default | effect |
| --- | --- | --- |
| `includeLongValues` | `true` | send the blobs |
| `knownValueHashes` | `[]` | omit these; at most 64 |
| `includeOutput` | `false` | add `output` and `success` — see [The output](#the-output) |

Every field in `options` governs **what travels, never what runs.** None of
them can move `gasEstimate`, `derivation`, `nodes` or `valueHashes` by a
byte, and the tests pin that. An answer that varied with what the client
asked to be sent would be an answer the client cannot check against its own
re-execution.

- **`knownValueHashes`** — the client lists what it has cached. One round
  trip, and in the steady state no blob bytes at all: the RIF transfer drops
  from 46,674 bytes to **8,132**. It must know the hashes in advance, which
  after its first call for a given token it does.
- **`includeLongValues: false`** — take none, read `valueHashes` from the
  response, fetch the misses with `rsk_getTrieValues`. Two round trips on a
  miss, but nothing to predict, which suits a cache too large to enumerate.

Neither is required; a request with no `options` is self-contained. And
neither changes the estimate: `gasEstimate`, `derivation`, `nodes` and
`valueHashes` are identical whichever way the blobs travel, and only `values`
differs. An answer that moved with what the client claimed to have cached
would be an answer the client cannot check.

### The output

`includeOutput: true` adds two fields: `output`, what the program returned,
and `success`, whether it ended well.

Off unless asked for. The output is free to *produce* — the execution made it
either way — but not free to transmit, and a verifying client recomputes it
from the witness as a side effect of checking the gas. A wallet that wants
the bytes without a second round trip through `eth_call` asks for them.

> ⚠️ **It runs at a different gas limit than `eth_call`.** This method runs
> at `rpc.gasEstimationCap`'s **6,800,000**, because its first job is the
> estimate and that is where rskj's estimator runs. `eth_call` defaults to
> `rpc.callGasCap`'s **10,000,000**. A program that reads `GAS` sees a
> different number under each, and its output differs accordingly. Equalise
> the limit before comparing the two.

`success` travels with the output because the estimate alone does not say
whether the program ended well: one that fails *without* reverting is still
estimated — at everything it was given — and its output is whatever it had
produced by then.

A REVERT never reaches this path. It is answered as `eth_call` and
`eth_estimateGas` answer one, with the `-32015` execution error carrying the
revert data, because a caller reading a result object rather than an error
would otherwise take a gas figure for a transaction that cannot be sent.

### Calls to the Bridge are refused

The Bridge reads Bitcoin headers through a bounded in-memory cache, and **on
a cache hit the trie is not touched**. The witness would then omit precisely
the state the execution depended on — and worse, two nodes with differently
warmed caches would answer the same call with different witnesses, which
breaks the method's whole claim that the witness determines the answer.

Serving the Bridge from the trie instead is correct and is also an unmetered
invitation: a Bridge method that walks the header chain reads thousands of
nodes, and an attacker picks the method. Refusing is the conservative
direction, and Bridge gas is near-constant per method anyway.

Only the **recipient** is checked. A contract that calls the Bridge itself is
not caught, and is an open question — the fix is to detect the Bridge at
`CALL` dispatch and abort. Until then, such a call still cannot produce a
*verifiable* wrong answer, only an unverifiable one: the client aborts on the
missing node rather than accepting a bad estimate.

### A missing node is an error

If the store cannot produce a node the execution asked for, the method fails
rather than answering with the estimate it happened to reach. The miss is
read **before** the execution's own result, because a hole in the state
arrives two ways — the database notices and aborts, or the walk stops early,
calls the key absent, and returns a confident wrong number — and only
checking first gives both the same answer.

---

## Where this lives

| piece | file |
| --- | --- |
| `rsk_getStateNodes`, `rsk_getStorageNodes`, `eth_getProof` | `crates/rpc/src/proof.rs` |
| `rsk_callWithProof`, `rsk_getTrieValues`, the recording store | `crates/rpc/src/call_proof.rs` |
| verification (`verify_path`, `verify_node_at`, `Outcome`) | `crates/trie/src/proof.rs` |
| the divergence walk | `TrieNode::try_nodes_toward`, `crates/trie/src/node.rs` |
| the single-pass estimator | `crates/execution/src/gas_estimator.rs` |
| key layout | `crates/trie/src/key_mapper.rs` |
| the `rsk/64` wire equivalents | `crates/networking/src/protocol/rsk.rs` |

The wider story — what a wallet needs, what it cannot get, and what it should
refuse to display — is in [serving-an-spv-wallet.md](serving-an-spv-wallet.md).

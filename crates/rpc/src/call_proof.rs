//! `rsk_callWithProof` and `rsk_getTrieValues`: a local call a client can
//! check for itself.
//!
//! # What the method adds
//!
//! `eth_call` returns some bytes and `eth_estimateGas` returns a number. A
//! client that cannot execute the transaction — a light client holding only
//! headers — has no way to tell either from a fabrication, and gas
//! estimation in particular is where a hostile node profits from lying: too
//! low and the transaction runs out of gas, burning the fee; too high and
//! the user overpays.
//!
//! This method runs the same call and also returns **every unitrie node the
//! execution read**. The nodes are self-proving: each is
//! addressed by the hash of its own message, so a client that holds a header
//! it validated can start at that header's state root, walk only references
//! it has already verified, re-execute the call locally, and recompute the
//! estimate. A node that returns a wrong estimate cannot also return a node
//! set that both hashes to the root and reproduces that estimate.
//!
//! No Merkle branches accompany the nodes, for the same reason
//! `rsk_getStateNodes` sends none: content addressing *is* the proof, and
//! branches would be the same nodes a second time.
//!
//! # Why the name is not about gas
//!
//! The method was `rsk_estimateGasWithNodes` while the estimate was all it
//! answered. One execution establishes more than that, and all of it is
//! already paid for: the gas, the derivation the estimator used, the
//! program's output, and the witness that proves any of them. Naming it
//! after one of its outputs would mean a second, near-identical method the
//! first time a caller wanted another — with its own witness, its own
//! execution, and the two free to disagree.
//!
//! So: `rsk_callWithProof`. It performs a local call and proves it. The gas
//! estimate is the first service, not the definition.
//!
//! # One execution, one node set
//!
//! This rests on RSK's estimator being single-pass
//! (`rustock_execution::gas_estimator`). Were the estimate found by binary
//! search, each probe would read its own nodes and the response would have to
//! carry a set per probe, together with an argument about why the search
//! converged. One execution means one node set and no such argument. The
//! `derivation` field publishes the three quantities the estimator used, so a
//! verifier can check *which* rule produced the number rather than
//! rediscovering it.
//!
//! # Long values are code, and code is cacheable
//!
//! "Long value" is a property of the trie, not of the EVM: a value over 32
//! bytes does not fit in its node, so the node carries `keccak(value)` and
//! the length, and the bytes live under that hash as a second store entry.
//! For the calls this method serves, one kind of value crosses that line —
//! contract code. Account records are a short RLP; storage slots are stored
//! stripped of leading zeros, so at most 32 bytes.
//!
//! Measured on mainnet at #9,238,111, a RIF token transfer's witness is
//! 46,674 bytes, of which 38,542 — 83% — are two code blobs: the token's own
//! 16,400 bytes plus a 22,142-byte implementation, because RIF is a proxy.
//! Every trie node together comes to about 8 KB.
//!
//! Those bytes do not change. The same token transferred tomorrow runs the
//! same code, so a client that keeps it pays once. Hence the two controls in
//! `options`:
//!
//! - `knownValueHashes` — the client lists what it has; the server omits
//!   those blobs. One round trip, and in the steady state no blob bytes at
//!   all. It drops the RIF transfer from 46,674 bytes to 8,132.
//! - `includeLongValues: false` — take no blobs, read `valueHashes` from the
//!   response, and fetch the misses with [`rsk_get_trie_values`]. Two round
//!   trips on a miss, but the client predicts nothing, which suits a cache
//!   too large to enumerate into a request.
//!
//! Neither is required. A request with no `options` is self-contained.
//!
//! **Neither changes the estimate.** `gasEstimate`, `derivation`, `nodes` and
//! `valueHashes` are identical whichever way the blobs are carried; only
//! `values` differs. A server whose answer depended on what the client
//! claimed to have cached would be a server whose answer the client cannot
//! check.
//!
//! # The output, and the gas limit it was produced at
//!
//! `includeOutput` adds what the program returned. It is off unless asked
//! for: the output is free to *produce*, since the execution made it either
//! way, but not free to transmit, and a verifying client recomputes it from
//! the witness as a side effect of checking the gas. A wallet that wants the
//! bytes without a second round trip through `eth_call` asks for them.
//!
//! One caveat, and it is not theoretical. This method runs at
//! `rpc.gasEstimationCap`'s 6,800,000, because its first job is the estimate
//! and that is where rskj's estimator runs. `eth_call` defaults to
//! `rpc.callGasCap`'s 10,000,000. A program that reads `GAS` therefore sees
//! a different number under each, and the outputs differ accordingly. A
//! caller comparing the two has to equalise the limit; a caller using this
//! one alone has the limit it ran at, which is the one the estimate
//! describes.
//!
//! `success` travels with the output because the estimate alone does not say
//! whether the program ended well: one that fails without reverting is still
//! estimated, at everything it was given, and its output is whatever it had
//! produced by then. A REVERT is different again and never reaches this
//! path -- it is answered as `eth_call` and `eth_estimateGas` answer one,
//! with the `-32015` error carrying the revert data, because a caller
//! reading a result object rather than an error would otherwise take a gas
//! figure for a transaction that cannot be sent.
//!
//! # Why the Bridge is excluded
//!
//! A call whose recipient is the Bridge is refused before it executes.
//!
//! The Bridge reads Bitcoin headers through
//! `rustock_execution::bridge::btc_block_cache`, a bounded in-memory cache of
//! `StoredBlock`s. **On a cache hit the trie is not touched**, so the
//! recording below sees nothing, and the witness would be missing precisely
//! the state the execution depended on. A client re-executing it would abort
//! on a node the server never sent — or, far worse, a different node with a
//! warmer or colder cache would produce a *different* witness for the same
//! call, and the method's whole claim is that the witness determines the
//! answer.
//!
//! The alternative is to disable the cache for the estimate and serve Bridge
//! calls from the trie. That is correct and is also an unmetered invitation:
//! a Bridge method that walks the header chain reads thousands of nodes, and
//! an attacker picks the method. Refusing is the conservative direction, and
//! Bridge gas is in any case near-constant per method and not what a wallet
//! needs estimated.
//!
//! Only the recipient is checked here. A contract that calls the Bridge
//! itself is not caught, and is the open question the RSKIP records; the fix
//! is to detect the Bridge at `CALL` dispatch and abort, which fails closed.
//! Until then a caller must treat an estimate for a contract that may reach
//! the Bridge as unproved — though note that such a call still cannot produce
//! a *verifiable* wrong answer, only an unverifiable one: the client aborts
//! on the missing node rather than accepting a bad estimate.
//!
//! # A missing node is an error, never an absence
//!
//! If the store cannot produce a node the execution asked for, this method
//! fails. It does not answer with the estimate it happened to reach. An
//! incomplete trie makes a walk return the wrong answer rather than no
//! answer — the walk simply stops early and reports the key absent — so an
//! estimate computed over a pruned store is a confident wrong number, and the
//! node set proving it would be a node set proving something false. This is
//! the same line `rsk_getStateNodes` draws.

use crate::server::RpcState;
use crate::types::*;

use alloy_primitives::{keccak256, B256, U256};
use rustock_execution::GasEstimate;
use rustock_trie::{TrieNode, TrieStore};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The most value hashes one `rsk_getTrieValues` call fetches, and the most a
/// request may list in `knownValueHashes`. Matches
/// [`crate::proof::MAX_STATE_KEYS`] for the same reason: one request is one
/// bounded unit of work.
pub const MAX_VALUE_HASHES: usize = 64;

/// A trie store that remembers what was read through it, and sends writes
/// nowhere.
///
/// Two jobs, and they are separable only in principle. The recording is the
/// witness: what the estimator reads is exactly what a verifier must be
/// given, so there is no second pass that works out the node set from the
/// call — the execution tells us.
///
/// The writes have to be caught because an estimate computes a new trie and
/// computing a trie means writing its nodes. Those writes must not reach the
/// real store, and reads that hit them must **not** be recorded: the verifier
/// recomputes those nodes itself, from state it already has, so shipping them
/// would be padding and a client that rejects unreferenced nodes would
/// rightly reject the response.
struct Recording {
    inner: Arc<dyn TrieStore>,
    /// Keys read from `inner`, with the bytes that came back.
    read: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
    /// Keys `inner` could not answer. One is enough to invalidate the whole
    /// estimate; see the module docs.
    missed: Mutex<Vec<Vec<u8>>>,
    /// Writes the execution made, readable back but going no further.
    wrote: Mutex<HashMap<Vec<u8>, Vec<u8>>>,
}

impl Recording {
    fn new(inner: Arc<dyn TrieStore>) -> Self {
        Self {
            inner,
            read: Mutex::new(HashMap::new()),
            missed: Mutex::new(Vec::new()),
            wrote: Mutex::new(HashMap::new()),
        }
    }
}

impl TrieStore for Recording {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        if let Some(value) = self.wrote.lock().unwrap().get(key) {
            return Some(value.clone());
        }
        match self.inner.get(key) {
            Some(value) => {
                self.read.lock().unwrap().insert(key.to_vec(), value.clone());
                Some(value)
            }
            None => {
                self.missed.lock().unwrap().push(key.to_vec());
                None
            }
        }
    }

    fn put(&self, key: &[u8], value: &[u8]) {
        self.wrote.lock().unwrap().insert(key.to_vec(), value.to_vec());
    }

    /// Nothing buffered here belongs anywhere, so there is nothing to flush.
    fn flush(&self) {}

    /// Inherited, so a node missing because the real store collected it is
    /// still judged against the height it collected below.
    fn collected_below(&self) -> Option<u64> {
        self.inner.collected_below()
    }
}

/// A store that holds nothing, for decoding a node message without following
/// it anywhere.
///
/// `TrieNode::try_from_message` loads a long value from the store as it
/// decodes. Classifying recorded bytes must not do that — it would read the
/// real store again, and recursively — and it does not need to: a node whose
/// value is absent still reports `has_long_value()` and the hash, because
/// both come from the message itself.
struct NoStore;

impl TrieStore for NoStore {
    fn get(&self, _key: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn put(&self, _key: &[u8], _value: &[u8]) {}
}

/// Split what was recorded into node messages and long-value blobs.
///
/// There is no flag to read: both live in one key space, both are keyed by
/// the keccak of their bytes, and `TrieStore::get` is the same call for
/// either. What distinguishes them is reference — a blob is a long value
/// because some node names it as one. So decode every recorded entry that
/// parses as a node message, collect the long-value hashes those nodes
/// declare, and a recorded key in that set is a value.
///
/// A code blob that happens to parse as a node message and declares some
/// hash is harmless: the hash it declares is not a key that was recorded, so
/// nothing is reclassified, and the blob itself is still published either
/// way. Misfiling could only cost a client a wasted hash check.
///
/// **Embedded children have to be walked.** A node small enough to fit in its
/// parent's message is not a store entry of its own, and a node with a long
/// value can be such a node: the message carries the value's 32-byte hash
/// rather than the value, so the node stays short while the value it names is
/// arbitrarily long. Contract code is exactly that case, which is why
/// inspecting only the top-level node declared no long values at all and
/// filed every contract's code as if it were a node message.
fn classify(read: &HashMap<Vec<u8>, Vec<u8>>) -> (Vec<Vec<u8>>, Vec<(B256, Vec<u8>)>) {
    fn declare(node: &TrieNode, into: &mut HashSet<B256>) {
        if let Some(hash) = node.long_value_hash() {
            into.insert(hash);
        }
        for child in [&node.left, &node.right] {
            if let rustock_trie::NodeRef::Node(child) = child {
                declare(child, into);
            }
        }
    }

    let mut declared: HashSet<B256> = HashSet::new();
    for bytes in read.values() {
        if let Some(node) = TrieNode::try_from_message(bytes, &NoStore) {
            declare(&node, &mut declared);
        }
    }

    let mut nodes = Vec::new();
    let mut values = Vec::new();
    for (key, bytes) in read {
        let as_hash = (key.len() == 32).then(|| B256::from_slice(key));
        match as_hash.filter(|h| declared.contains(h)) {
            Some(hash) => values.push((hash, bytes.clone())),
            None => nodes.push(bytes.clone()),
        }
    }
    // Deterministic output. The order carries no meaning -- a client indexes
    // by hash -- but two calls for the same thing answering byte-identically
    // is worth having, for caches and for tests.
    nodes.sort_unstable();
    values.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    (nodes, values)
}

/// What `options` asked for.
///
/// Everything here is about *what travels*, never about what is executed.
/// None of these fields can move `gasEstimate`, `derivation`, `nodes` or
/// `valueHashes` by a byte, and the tests pin that: an answer that varied
/// with what the client asked to be sent would be an answer the client
/// cannot check against its own re-execution.
struct ProofOptions {
    include: bool,
    known: HashSet<B256>,
    /// Send what the program returned.
    ///
    /// Off unless asked for, which is the one default here that is not
    /// simply "everything". The output is free to *produce* -- the execution
    /// made it either way -- but not free to transmit, and a verifying
    /// client recomputes it from the witness as a side effect of checking
    /// the gas, so for that client it is redundant. A wallet that wants the
    /// bytes and not a second round trip through `eth_call` asks for them.
    include_output: bool,
}

impl ProofOptions {
    /// The default: every blob travels, and the response stands alone.
    fn everything() -> Self {
        Self { include: true, known: HashSet::new(), include_output: false }
    }

    fn read(options: Option<&Value>) -> Result<Self, String> {
        let Some(options) = options else {
            return Ok(Self::everything());
        };
        if options.is_null() {
            return Ok(Self::everything());
        }
        let Some(map) = options.as_object() else {
            return Err("options must be an object".to_string());
        };
        let include_output = match map.get("includeOutput") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("includeOutput must be a boolean".to_string()),
        };
        let include = match map.get("includeLongValues") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("includeLongValues must be a boolean".to_string()),
        };
        let mut known = HashSet::new();
        match map.get("knownValueHashes") {
            None | Some(Value::Null) => {}
            Some(Value::Array(listed)) => {
                if listed.len() > MAX_VALUE_HASHES {
                    // Rejected rather than truncated. Keeping a blob the
                    // client said it had wastes bytes; dropping one it did
                    // not costs it a round trip it cannot predict, and a
                    // silent truncation is how that happens.
                    return Err(format!(
                        "At most {MAX_VALUE_HASHES} entries in knownValueHashes"
                    ));
                }
                for entry in listed {
                    match entry.as_str().and_then(crate::helpers::parse_b256) {
                        Some(hash) => {
                            known.insert(hash);
                        }
                        None => {
                            return Err(format!("Invalid value hash: {entry}"));
                        }
                    }
                }
            }
            Some(_) => return Err("knownValueHashes must be an array".to_string()),
        }
        Ok(Self { include, known, include_output })
    }

    /// Whether the blob under `hash` travels with the response.
    fn carries(&self, hash: &B256) -> bool {
        self.include && !self.known.contains(hash)
    }
}

/// `rsk_callWithProof(callObject, blockHash[, options])`: a local call, what
/// it costs, and the unitrie nodes that prove both.
///
/// Named for the call rather than the estimate because one execution
/// establishes several things at once and they must not be allowed to come
/// from separate executions. See "Why the name is not about gas".
///
/// The second parameter is a **block hash**, not a number and not a tag. A
/// client verifies the nodes against a state root, and it holds state roots
/// only for headers it has. A number would make it trust this node's mapping
/// from number to hash, and `latest` names no fixed root at all.
/// `rsk_getStateNodes` takes a block hash for the same reason.
///
/// A node that does not hold the header, or the state at its state root,
/// answers null. It does not substitute a nearby block.
pub fn rsk_call_with_proof(id: Value, params: &Value, state: &RpcState) -> JsonRpcResponse {
    let refuse = |id: Value, message: String| JsonRpcResponse::error(id, INVALID_PARAMS, message);

    let arguments = match crate::call::call_arguments(params) {
        Ok(arguments) => arguments,
        Err((code, message)) => return JsonRpcResponse::error(id, code, message),
    };
    let Some(block_hash) = params
        .get(1)
        .and_then(|v| v.as_str())
        .and_then(crate::helpers::parse_b256)
    else {
        return refuse(id, "Missing or invalid block hash".to_string());
    };
    let options = match ProofOptions::read(params.get(2)) {
        Ok(options) => options,
        Err(message) => return refuse(id, message),
    };

    let call_req = match arguments
        .ok_or_else(crate::params::uncaught)
        .and_then(crate::dto::CallArguments::estimate_request)
    {
        Ok(request) => request,
        Err((code, message)) => return JsonRpcResponse::error(id, code, message),
    };

    // Before anything is read, let alone executed. See "Why the Bridge is
    // excluded".
    if call_req.to == Some(rustock_execution::precompiles::BRIDGE_ADDR) {
        return JsonRpcResponse::error(
            id,
            INVALID_PARAMS,
            "rsk_callWithProof does not run calls to the Bridge: the Bridge \
             serves Bitcoin headers from an in-memory cache, so an execution \
             that hits it reads state the node set cannot carry. Use \
             eth_call or eth_estimateGas, whose answers are unproved.",
        );
    }

    let Some((trie_store, hardfork_cfg)) =
        state.trie_store.clone().zip(state.hardfork_cfg.clone())
    else {
        return JsonRpcResponse::error(id, INTERNAL_ERROR, "Execution engine not available");
    };

    let header = match state.store.header(block_hash) {
        Ok(Some(header)) => header,
        Ok(None) => return JsonRpcResponse::success(id, Value::Null),
        Err(e) => {
            return JsonRpcResponse::error(
                id,
                INTERNAL_ERROR,
                format!("Failed to read the header: {e}"),
            )
        }
    };

    // The witness hangs from the header's own state root and no other, since
    // that is what the client checks it against.
    let recording = Arc::new(Recording::new(trie_store));
    let Some(root_message) = recording.get(header.state_root.as_slice()) else {
        return JsonRpcResponse::success(id, Value::Null);
    };
    let root = TrieNode::from_message(&root_message, &*recording);

    let gas_cap = crate::call::GAS_ESTIMATION_CAP;
    let mut tx = crate::call::build_call_tx(&call_req, &root, state);
    tx.gas_limit = U256::from(gas_cap);

    let executor = state.executor(hardfork_cfg);
    let recorded: Arc<dyn TrieStore> = recording.clone();
    let outcome = executor.estimate_gas_exact_reported(
        &header,
        &tx,
        call_req.from,
        &root,
        recorded,
        gas_cap,
    );

    // Checked before the execution's own result, and so before any Err it
    // raised. A hole in the state reaches the caller two ways: the database
    // notices and aborts, or the walk stops early, calls the key absent, and
    // produces a confident wrong number. Reading the misses first gives both
    // the same answer -- this estimate cannot be proved -- rather than an
    // `evm error: MissingTrieNode` for one and a plausible estimate for the
    // other.
    if let Some(missing) = recording.missed.lock().unwrap().first() {
        return JsonRpcResponse::error(
            id,
            INTERNAL_ERROR,
            format!(
                "The state is incomplete here: node 0x{} is missing, so this \
                 estimate cannot be proved",
                hex::encode(missing)
            ),
        );
    }

    let reported = match outcome {
        Ok(reported) => reported,
        Err(e) => {
            return JsonRpcResponse::error(id, INTERNAL_ERROR, format!("Execution failed: {e}"))
        }
    };
    let telemetry = reported.telemetry;

    let gas = match reported.estimate {
        GasEstimate::Gas(gas) => gas,
        // A REVERT is answered as `eth_call` and `eth_estimateGas` answer
        // one -- the -32015 error carrying the revert data -- rather than as
        // a success with a witness. The proof would be sound, but a caller
        // that reads a result object and not an error would take the gas
        // figure for a transaction that cannot be sent.
        GasEstimate::Reverted(output) => return crate::revert::answer(id, &output),
    };

    let read = recording.read.lock().unwrap();
    let (nodes, values) = classify(&read);

    let value_hashes: Vec<String> =
        values.iter().map(|(h, _)| format!("{h:#x}")).collect();
    let carried: Vec<String> = values
        .iter()
        .filter(|(h, _)| options.carries(h))
        .map(|(_, bytes)| format!("0x{}", hex::encode(bytes)))
        .collect();

    let mut answer = json!({
            "gasEstimate": crate::helpers::to_hex_u64(gas),
            "derivation": {
                "peak": crate::helpers::to_hex_u64(telemetry.max_gas_used),
                "gasUsedPlusRefund": crate::helpers::to_hex_u64(telemetry.gas_used),
                "usedFallback": telemetry.moved_all_to_child,
                "callWithValue": telemetry.call_with_value,
            },
            // Repeated for convenience and *not* evidence: a client that
            // reads the root out of the response instead of out of its own
            // header has verified nothing at all.
            "stateRoot": format!("{:#x}", header.state_root),
            "nodes": nodes
                .iter()
                .map(|n| format!("0x{}", hex::encode(n)))
                .collect::<Vec<_>>(),
            "valueHashes": value_hashes,
            "values": carried,
    });

    if options.include_output {
        // Beside the output because the estimate alone does not say which
        // happened: a program that fails without reverting is still
        // estimated, at everything it was given, and its output is whatever
        // it had produced by then. A caller reading `output` as a return
        // value needs to know it is one.
        answer["output"] = json!(crate::helpers::to_hex_bytes(&reported.output));
        answer["success"] = json!(reported.success);
    }

    JsonRpcResponse::success(id, answer)
}

/// `rsk_getTrieValues([hashes])`: the bytes stored under each hash, or null.
///
/// **No block parameter, on purpose.** A trie value is content addressed: the
/// bytes whose keccak is `h` are the same bytes at every block, on every
/// node, forever. So the answer never changes, the request needs no block to
/// anchor it, and the result can be cached permanently — by the client, by a
/// proxy, or by a CDN. That is what makes omitting code from an estimate
/// response worth doing: the fetch that replaces it is the one shape of read
/// a cache can serve without understanding anything.
///
/// No trust is involved in either direction. The client checks
/// `keccak(blob) == h` and discards anything that fails, so a lying node can
/// only fail to answer.
///
/// A hash this node does not hold is `null` in that position, not an error
/// for the batch. The node cannot tell a pruned value from a fabricated hash,
/// and neither can the client, so there is nothing to report but absence.
///
/// Node messages and long values share one key space and one keccak, so this
/// will equally return a node message asked for by its hash. There is no flag
/// that would distinguish them and no need for one: the caller knows what it
/// asked for, and either way it verifies the same way.
pub fn rsk_get_trie_values(id: Value, params: &Value, state: &RpcState) -> JsonRpcResponse {
    let Some(listed) = params.get(0).and_then(|v| v.as_array()) else {
        return JsonRpcResponse::error(id, INVALID_PARAMS, "Missing hash array");
    };
    if listed.len() > MAX_VALUE_HASHES {
        return JsonRpcResponse::error(
            id,
            INVALID_PARAMS,
            format!("At most {MAX_VALUE_HASHES} hashes at a time"),
        );
    }
    let mut hashes = Vec::with_capacity(listed.len());
    for entry in listed {
        match entry.as_str().and_then(crate::helpers::parse_b256) {
            Some(hash) => hashes.push(hash),
            None => {
                return JsonRpcResponse::error(
                    id,
                    INVALID_PARAMS,
                    format!("Invalid value hash: {entry}"),
                )
            }
        }
    }
    let Some(trie_store) = state.trie_store.clone() else {
        return JsonRpcResponse::success(id, Value::Null);
    };

    let answers: Vec<Value> = hashes
        .iter()
        .map(|hash| match trie_store.get(hash.as_slice()) {
            // The store is keyed by keccak, so this should never fire. It is
            // here because the one thing worse than not holding a value is
            // handing back bytes that are not it, and a client that trusted
            // the hash it asked under would never look.
            Some(bytes) if keccak256(&bytes) != *hash => Value::Null,
            Some(bytes) => json!(format!("0x{}", hex::encode(bytes))),
            None => Value::Null,
        })
        .collect();

    JsonRpcResponse::success(id, json!(answers))
}

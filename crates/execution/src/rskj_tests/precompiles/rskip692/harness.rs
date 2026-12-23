//! What the ported RSKIP692 tests share: a transaction of its own that calls
//! a precompiled contract and fails there, on a chain with the rule and on
//! one without it.
//!
//! rskj's tests inject a test-only `FailingTestPrecompile` into the
//! precompiled-contract set. rustock has no such hook, and it needs none for
//! most of them: rskj's own cases send `0xdeadbeef` to the Bridge, which
//! matches no Bridge method, declares 23,000 gas for it and then throws. That
//! is the failing direct call the rule is about, and it is a real one.

use alloy_primitives::{Address, Bytes, U256};
use rustock_core::Transaction;

use crate::hardfork::{all_active_before_cardamom, RskHardforkConfig};
use crate::precompiles::BRIDGE_ADDR;
use crate::rskj_tests::vm::harness::Chain;

/// rskj's sender, and the balance it is given: 6,000,000 wei.
pub(super) const SENDER: Address = Address::repeat_byte(0xa1);
pub(super) const SENDER_BALANCE: U256 = U256::from_limbs([6_000_000, 0, 0, 0]);

/// The data of rskj's failing direct call. It matches no Bridge method, so
/// the Bridge declares 23,000 gas for it and throws.
pub(super) const DEADBEEF: [u8; 4] = [0xde, 0xad, 0xbe, 0xef];

/// The Bridge's `getGasForData` for data that matches no method.
pub(super) const UNKNOWN_METHOD_GAS: u64 = 23_000;
/// 21,000 and 16 for each of `0xdeadbeef`'s four non-zero bytes.
pub(super) const DEADBEEF_INTRINSIC: u64 = 21_000 + 4 * 16;

/// Every upgrade, with RSKIP692 (cardamom1000) or with the rung below it on
/// top. rskj flips the single consensus rule; here the rule is the upgrade.
pub(super) fn ladder(rskip692: bool) -> RskHardforkConfig {
    if rskip692 {
        RskHardforkConfig::all_active(33)
    } else {
        all_active_before_cardamom(33)
    }
}

/// A transaction at a gas price of 1, as rskj's RSKIP692 tests price theirs:
/// the fee it pays is the gas it is charged.
pub(super) fn priced_call(nonce: u64, to: Address, gas_limit: u64, data: &[u8]) -> Transaction {
    Transaction {
        nonce,
        gas_price: U256::from(1),
        gas_limit: U256::from(gas_limit),
        to: Bytes::copy_from_slice(to.as_slice()),
        value: U256::ZERO,
        input: Bytes::copy_from_slice(data),
        v: 0,
        r: U256::ZERO,
        s: U256::ZERO,
        cached_rlp: None,
    }
}

/// A chain of `ladder`'s rules whose first block is #1, with rskj's sender
/// funded.
pub(super) fn chain(rskip692: bool) -> Chain {
    let mut chain = Chain::new(ladder(rskip692), 1);
    chain.put(SENDER, 0, SENDER_BALANCE, &[]);
    chain
}

/// rskj's failing direct call: `0xdeadbeef` to the Bridge with `gas_limit`.
pub(super) fn failing_bridge_call(gas_limit: u64) -> Transaction {
    priced_call(0, BRIDGE_ADDR, gas_limit, &DEADBEEF)
}

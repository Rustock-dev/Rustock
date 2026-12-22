//! rskj's `co.rsk.core.bc.transactionexecutor.Rskip692BlockCrossingTest`: the
//! same failing direct Bridge call in the block before RSKIP692 and in the
//! activation block, and what a node without the rule makes of the second.

use alloy_primitives::U256;

use super::harness::{
    priced_call, DEADBEEF, DEADBEEF_INTRINSIC, SENDER, UNKNOWN_METHOD_GAS,
};
use crate::hardfork::{all_active_before_cardamom, RskNetworkUpgrade};
use crate::precompiles::BRIDGE_ADDR;
use crate::rskj_tests::vm::harness::Chain;

/// The height RSKIP692 activates at in this test.
const ACTIVATION: u64 = 2;
const GAS_LIMIT: u64 = 100_000;
const GAS_PRICE: u64 = 2;
const INITIAL_BALANCE: u64 = 1_000_000_000;

/// The failing direct Bridge call, at rskj's price.
fn bridge_call(nonce: u64) -> rustock_core::Transaction {
    let mut tx = priced_call(nonce, BRIDGE_ADDR, GAS_LIMIT, &DEADBEEF);
    tx.gas_price = U256::from(GAS_PRICE);
    tx
}

/// A chain whose RSKIP692 activates at `activation`, or never for `None`,
/// with the sender funded and standing at block #1.
fn crossing_chain(activation: Option<u64>) -> Chain {
    let config = all_active_before_cardamom(33)
        .with_hardfork(RskNetworkUpgrade::Cardamom1000, activation);
    let mut chain = Chain::new(config, 1);
    chain.put(SENDER, 0, U256::from(INITIAL_BALANCE), &[]);
    chain
}

/// The call in #1 keeps the legacy success and reports 44,064 though the
/// sender pays the whole limit; the same call in #2, the activation block,
/// fails and reports the limit it was always charged.
#[test]
fn a_failing_bridge_call_changes_receipt_and_fee_at_activation() {
    let mut chain = crossing_chain(Some(ACTIVATION));
    let initial = chain.balance(SENDER);

    let before = chain.block(&[(bridge_call(0), SENDER)]);
    let after_pre = chain.balance(SENDER);
    assert!(
        before.tx_results[0].success,
        "before RSKIP692 the failing Bridge call keeps the legacy success"
    );
    assert_eq!(
        before.tx_results[0].gas_used,
        DEADBEEF_INTRINSIC + UNKNOWN_METHOD_GAS
    );
    assert_eq!(
        initial - after_pre,
        U256::from(GAS_LIMIT * GAS_PRICE),
        "the sender pays the whole limit, not the gas the receipt reports"
    );

    assert_eq!(chain.number, ACTIVATION, "the next block activates the rule");
    let at = chain.block(&[(bridge_call(1), SENDER)]);
    let after_at = chain.balance(SENDER);
    assert!(
        !at.tx_results[0].success,
        "from RSKIP692 the failing Bridge call is a failed transaction"
    );
    assert_eq!(at.tx_results[0].gas_used, GAS_LIMIT);
    assert_eq!(
        after_pre - after_at,
        U256::from(GAS_LIMIT * GAS_PRICE),
        "and the sender pays the gas the receipt now reports"
    );
}

/// What a node without RSKIP692 makes of the activation block: the same
/// state, because both sides charge the whole limit, and a different
/// receipt, which is what would fail the block for it.
#[test]
fn a_node_without_the_rule_reads_the_same_state_and_a_different_receipt() {
    let mut with_rule = crossing_chain(Some(ACTIVATION));
    let mut without = crossing_chain(None);
    for chain in [&mut with_rule, &mut without] {
        chain.block(&[(bridge_call(0), SENDER)]);
    }
    assert_eq!(
        with_rule.state_root(),
        without.state_root(),
        "the blocks before activation agree"
    );

    let at = with_rule.block(&[(bridge_call(1), SENDER)]);
    let read_without = without.block(&[(bridge_call(1), SENDER)]);
    assert_eq!(
        with_rule.state_root(),
        without.state_root(),
        "the activation changes the receipt, not the state"
    );
    assert!(!at.tx_results[0].success);
    assert!(
        read_without.tx_results[0].success,
        "the node without the rule writes a successful receipt, and so a \
         receipts root the activation block does not carry"
    );
    assert_ne!(
        at.tx_results[0].gas_used,
        read_without.tx_results[0].gas_used,
        "and a different cumulative gas with it"
    );
}

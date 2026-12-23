//! rskj's `co.rsk.core.bc.transactionexecutor.PrecompiledContractExceptionActivationTest`:
//! what a failing direct call to a precompiled contract comes to on either
//! side of RSKIP692, beside the exceptional halts and the revert the rule
//! leaves alone.

use alloy_primitives::U256;

use super::harness::{
    chain, failing_bridge_call, priced_call, DEADBEEF_INTRINSIC, SENDER, SENDER_BALANCE,
    UNKNOWN_METHOD_GAS,
};
use crate::precompiles::BRIDGE_ADDR;
use crate::rskj_tests::vm::harness::{compile, CONTRACT};

/// RSKIP-692 test case 1. `0xdeadbeef` to the Bridge with a 200,000 limit.
/// Before the rule the throw is invisible: the receipt records success and
/// 44,064 gas, the 23,000 the Bridge declared and the intrinsic cost. From
/// the rule it is an exceptional halt: failure, and the whole limit. The fee
/// is the whole limit either way -- that is what the rule makes visible.
#[test]
fn a_bridge_call_that_throws_behaves_per_activation() {
    for rskip692 in [false, true] {
        let mut chain = chain(rskip692);
        let result = chain.block(&[(failing_bridge_call(200_000), SENDER)]);
        let tx = &result.tx_results[0];
        assert_eq!(
            result.paid_fees,
            U256::from(200_000),
            "the fee is the full gas limit in both cases (rskip692={rskip692})"
        );
        if rskip692 {
            assert!(!tx.success, "the halt fails the receipt");
            assert_eq!(tx.gas_used, 200_000);
        } else {
            assert!(tx.success, "pre-activation the legacy SUCCESS status stands");
            assert_eq!(tx.gas_used, UNKNOWN_METHOD_GAS + DEADBEEF_INTRINSIC);
        }
    }
}

/// RSKIP-692 test case 8. The same call with a 40,000 limit, which covers
/// the intrinsic 21,064 but not the 23,000 the Bridge then declares, so the
/// Bridge never runs. Status 0, the whole limit charged, nothing written and
/// no log, on either side of the rule.
#[test]
fn a_direct_call_without_enough_gas_charges_the_limit_either_way() {
    for rskip692 in [false, true] {
        let mut chain = chain(rskip692);
        let result = chain.block(&[(failing_bridge_call(40_000), SENDER)]);
        let tx = &result.tx_results[0];
        assert!(!tx.success, "rskip692={rskip692}");
        assert_eq!(tx.gas_used, 40_000, "rskip692={rskip692}");
        assert_eq!(result.paid_fees, U256::from(40_000), "rskip692={rskip692}");
        assert!(tx.logs.is_empty(), "rskip692={rskip692}");
        assert_eq!(
            chain.balance(SENDER),
            SENDER_BALANCE - U256::from(40_000),
            "rskip692={rskip692}"
        );
        assert_eq!(
            chain.account(SENDER).expect("the sender").nonce,
            U256::from(1),
            "the nonce moves on (rskip692={rskip692})"
        );
        assert!(
            chain.account(BRIDGE_ADDR).is_none(),
            "the Bridge's account is never created (rskip692={rskip692})"
        );
    }
}

/// RSKIP-692 test case 3. An exceptional halt of a program, which the rule
/// leaves alone: the invalid opcode charges the whole limit on either side.
#[test]
fn an_invalid_opcode_charges_the_full_limit_either_way() {
    for rskip692 in [false, true] {
        let mut chain = chain(rskip692);
        chain.put(CONTRACT, 1, U256::ZERO, &compile("0xfe"));
        let result = chain.block(&[(priced_call(0, CONTRACT, 200_000, &[]), SENDER)]);
        let tx = &result.tx_results[0];
        assert!(!tx.success, "rskip692={rskip692}");
        assert_eq!(tx.gas_used, 200_000, "rskip692={rskip692}");
        assert_eq!(result.paid_fees, U256::from(200_000), "rskip692={rskip692}");
    }
}

/// A program that loops until it runs out of gas: an exceptional halt too,
/// and the whole limit, on either side of the rule.
#[test]
fn an_out_of_gas_loop_charges_the_full_limit_either_way() {
    // JUMPDEST, then a jump back to it: the gas runs out in the loop.
    let code = compile("loop: PUSH1 0x00 POP @loop JUMP");
    for rskip692 in [false, true] {
        let mut chain = chain(rskip692);
        chain.put(CONTRACT, 1, U256::ZERO, &code);
        let result = chain.block(&[(priced_call(0, CONTRACT, 200_000, &[]), SENDER)]);
        let tx = &result.tx_results[0];
        assert!(!tx.success, "rskip692={rskip692}");
        assert_eq!(tx.gas_used, 200_000, "rskip692={rskip692}");
    }
}

/// RSKIP-692 test case 4. A REVERT, which the rule leaves alone: the
/// unused gas comes back on either side.
#[test]
fn a_revert_returns_the_unused_gas_either_way() {
    // PUSH1 0 PUSH1 0 REVERT: 3 + 3 for the pushes, nothing for REVERT.
    let code = compile("PUSH1 0x00 PUSH1 0x00 REVERT");
    for rskip692 in [false, true] {
        let mut chain = chain(rskip692);
        chain.put(CONTRACT, 1, U256::ZERO, &code);
        let result = chain.block(&[(priced_call(0, CONTRACT, 200_000, &[]), SENDER)]);
        let tx = &result.tx_results[0];
        assert!(!tx.success, "rskip692={rskip692}");
        assert_eq!(tx.gas_used, 21_000 + 6, "rskip692={rskip692}");
        assert_eq!(
            result.paid_fees,
            U256::from(21_006),
            "rskip692={rskip692}"
        );
    }
}

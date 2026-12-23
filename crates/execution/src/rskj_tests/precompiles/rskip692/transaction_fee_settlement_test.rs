//! rskj's `co.rsk.core.bc.transactionexecutor.TransactionFeeSettlementTest`:
//! what a transaction is charged, and where the fee goes, for each way a
//! transaction can end -- on either side of RSKIP692, which changes none of
//! them but the failing direct call's receipt.

use alloy_primitives::{Address, U256};

use super::harness::{chain, priced_call, DEADBEEF, SENDER};
use crate::precompiles::{BRIDGE_ADDR, REMASC_ADDR};
use crate::rskj_tests::vm::harness::{compile, Chain, CONTRACT};

/// rskj's gas price here.
const GAS_PRICE: u64 = 2;
const INITIAL_BALANCE: u64 = 10_000_000;
/// The block's coinbase in [`Chain::header`].
const COINBASE: Address = Address::repeat_byte(0x01);

/// What one transaction's settlement looks like from outside.
struct Settlement {
    paid_fees: U256,
    sender_balance: U256,
    remasc_credit: U256,
    coinbase_credit: U256,
    success: bool,
    reverted: bool,
}

impl Settlement {
    /// rskj's `assertCharged`: the fee is `gas_used` at the gas price, the
    /// sender pays exactly it, REMASC is credited exactly it, and the
    /// coinbase gets nothing.
    fn assert_charged(&self, gas_used: u64, note: &str) {
        let fee = U256::from(gas_used * GAS_PRICE);
        assert_eq!(self.paid_fees, fee, "paid fees ({note})");
        assert_eq!(
            self.sender_balance,
            U256::from(INITIAL_BALANCE) - fee,
            "sender balance ({note})"
        );
        assert_eq!(self.remasc_credit, fee, "REMASC credit ({note})");
        assert_eq!(self.coinbase_credit, U256::ZERO, "coinbase credit ({note})");
    }
}

/// Runs one transaction of gas price 2 from a sender holding 10,000,000, in
/// a chain prepared by `prepare`.
fn settle(
    rskip692: bool,
    prepare: impl FnOnce(&mut Chain),
    to: Address,
    data: &[u8],
    gas_limit: u64,
) -> Settlement {
    let mut chain = chain(rskip692);
    chain.put(SENDER, 0, U256::from(INITIAL_BALANCE), &[]);
    prepare(&mut chain);
    let remasc_before = chain.balance(REMASC_ADDR);
    let coinbase_before = chain.balance(COINBASE);
    let mut tx = priced_call(0, to, gas_limit, data);
    tx.gas_price = U256::from(GAS_PRICE);
    let result = chain.block(&[(tx, SENDER)]);
    Settlement {
        paid_fees: result.paid_fees,
        sender_balance: chain.balance(SENDER),
        remasc_credit: chain.balance(REMASC_ADDR) - remasc_before,
        coinbase_credit: chain.balance(COINBASE) - coinbase_before,
        success: result.tx_results[0].success,
        reverted: result.tx_results[0].reverted,
    }
}

/// `code` as the contract's, with slot 0 set to 1 where `slot_zero_set`.
fn against_contract(
    rskip692: bool,
    code: &str,
    slot_zero_set: bool,
    gas_limit: u64,
) -> Settlement {
    let code = compile(code);
    settle(
        rskip692,
        |chain| {
            chain.put(CONTRACT, 1, U256::ZERO, &code);
            if slot_zero_set {
                chain.put_storage_bytes(CONTRACT, U256::ZERO, &[1]);
            }
        },
        CONTRACT,
        &[],
        gas_limit,
    )
}

/// Intrinsic 21,000, four PUSH1s at 3, a clearing SSTORE at 5,000 and a
/// setting one at 20,000: 46,012. The clear earns 15,000, under the cap of
/// half of 46,012, so 31,012 is charged.
#[test]
fn a_success_with_a_refund_below_the_cap_returns_the_refund() {
    for rskip692 in [false, true] {
        let settlement = against_contract(
            rskip692,
            "PUSH1 0x00 PUSH1 0x00 SSTORE PUSH1 0x01 PUSH1 0x01 SSTORE STOP",
            true,
            100_000,
        );
        assert!(settlement.success, "rskip692={rskip692}");
        settlement.assert_charged(31_012, &format!("rskip692={rskip692}"));
    }
}

/// Intrinsic 21,000, two PUSH1s and a clearing SSTORE: 26,006. The 15,000
/// refund is capped at half of it, so 13,003 is charged.
#[test]
fn a_success_with_a_refund_above_the_cap_returns_the_capped_refund() {
    for rskip692 in [false, true] {
        let settlement =
            against_contract(rskip692, "PUSH1 0x00 PUSH1 0x00 SSTORE STOP", true, 100_000);
        assert!(settlement.success, "rskip692={rskip692}");
        settlement.assert_charged(13_003, &format!("rskip692={rskip692}"));
    }
}

/// A REVERT returns the rest of the limit, on either side of the rule.
#[test]
fn a_revert_returns_the_unused_gas() {
    for rskip692 in [false, true] {
        let settlement =
            against_contract(rskip692, "PUSH1 0x00 PUSH1 0x00 REVERT", false, 100_000);
        assert!(settlement.reverted, "rskip692={rskip692}");
        settlement.assert_charged(21_006, &format!("rskip692={rskip692}"));
    }
}

/// A clearing SSTORE earns its refund and INVALID then discards it: the
/// whole limit is charged, on either side of the rule.
#[test]
fn an_exceptional_halt_charges_the_gas_limit() {
    for rskip692 in [false, true] {
        let settlement = against_contract(
            rskip692,
            "PUSH1 0x00 PUSH1 0x00 SSTORE 0xfe",
            true,
            100_000,
        );
        assert!(!settlement.success, "rskip692={rskip692}");
        settlement.assert_charged(100_000, &format!("rskip692={rskip692}"));
    }
}

/// The failing direct call to the Bridge with gas to spare: the whole limit
/// is charged on either side of the rule. What changes is the receipt, which
/// `precompiled_contract_exception_activation_test` answers for.
#[test]
fn a_failing_precompile_with_enough_gas_charges_the_gas_limit() {
    for rskip692 in [false, true] {
        let settlement = settle(rskip692, |_| {}, BRIDGE_ADDR, &DEADBEEF, 200_000);
        assert!(!settlement.reverted, "a throw is not a revert");
        settlement.assert_charged(200_000, &format!("rskip692={rskip692}"));
    }
}

/// The same call short of the 44,064 it would need: the Bridge never runs
/// and the whole 40,000 limit is charged, on either side of the rule.
#[test]
fn a_precompile_without_enough_gas_charges_the_gas_limit() {
    for rskip692 in [false, true] {
        let settlement = settle(rskip692, |_| {}, BRIDGE_ADDR, &DEADBEEF, 40_000);
        assert!(!settlement.success, "the call is out of gas");
        settlement.assert_charged(40_000, &format!("rskip692={rskip692}"));
    }
}

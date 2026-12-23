//! rskj's `co.rsk.core.bc.transactionexecutor.PrecompiledContractBlockGasTrackingTest`:
//! the gas a failing direct call consumes is the block's gas too, so from
//! RSKIP692 one such call fills a block another transaction used to fit in.

use alloy_primitives::{Address, U256};

use super::harness::{
    chain, failing_bridge_call, priced_call, DEADBEEF_INTRINSIC, SENDER, UNKNOWN_METHOD_GAS,
};

/// RSKIP-692 test case 2. A 250,000 block, a failing direct call to the
/// Bridge with a 200,000 limit, and a 100,000 transfer after it. Before the
/// rule the call costs 44,064 and both fit, for 65,064 of block gas. From
/// the rule the call costs its whole limit and the transfer no longer fits:
/// one transaction, and 200,000 of block gas.
///
/// rskj runs this with RSKIP144 on and off and reads the same answer both
/// times; the gas a transaction takes is the gas it takes in either shape of
/// the block.
#[test]
fn the_gas_of_a_failed_precompile_decides_whether_the_next_transaction_fits() {
    let receiver = Address::repeat_byte(0xa2);
    for (rskip692, transactions, block_gas) in [
        (false, 2, DEADBEEF_INTRINSIC + UNKNOWN_METHOD_GAS + 21_000),
        (true, 1, 200_000),
    ] {
        let mut chain = chain(rskip692);
        chain.gas_limit = 250_000;
        let mut transfer = priced_call(1, receiver, 100_000, &[]);
        transfer.value = U256::from(1);
        let (result, drops) = chain
            .mine(&[
                (failing_bridge_call(200_000), SENDER),
                (transfer, SENDER),
            ])
            .expect("the template builds");
        assert_eq!(
            result.tx_results.len(),
            transactions,
            "rskip692={rskip692}"
        );
        assert_eq!(result.gas_used, block_gas, "rskip692={rskip692}");
        if transactions == 1 {
            assert_eq!(
                drops.unfitting,
                vec![1],
                "the transfer is kept for a later block"
            );
        }
    }
}

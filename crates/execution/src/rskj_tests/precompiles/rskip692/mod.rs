//! RSKIP692: a failing direct call to a precompiled contract is an
//! exceptional halt (cardamom1000).
//!
//! The RSKIP carries eleven test vectors, and rskj's PR #3833 carries six
//! test classes for them. The vectors each ported test answers for are named
//! in its doc comment, and `docs/rskj-test-parity.md` keeps the table.

mod harness;
mod precompiled_contract_block_gas_tracking_test;
mod precompiled_contract_exception_activation_test;
mod rskip692_block_crossing_test;
mod transaction_fee_settlement_test;

#[cfg(test)]
mod local_call {
    use alloy_primitives::U256;
    use std::sync::Arc;

    use super::harness::{ladder, priced_call, DEADBEEF, SENDER};
    use crate::executor::RskExecutor;
    use crate::precompiles::BRIDGE_ADDR;
    use rustock_storage::BlockStore;
    use rustock_trie::{AccountState, MemoryTrieStore, TrieKeySlice, TrieNode};

    /// RSKIP-692 test case 11. `eth_call` and `eth_estimateGas` must report
    /// a failing direct call as an error rather than as a successful call
    /// returning nothing.
    ///
    /// rskj reports it on both sides of the rule: the receipt's status reads
    /// `executionError`, which only RSKIP692 sets, while a local call reads
    /// `result.getException()`, which the catch has always set. rustock
    /// answers a pre-692 local call as a success, which is a divergence of
    /// its own and older than this rule; it is reported with the rest of
    /// RSKIP692's findings and not fixed here, because the fix is in the RPC
    /// and changes `eth_call` for every block before Cardamom.
    #[test]
    fn a_failing_direct_call_is_an_error_for_a_local_call() {
        // Only the side the rule governs: as above, a pre-692 local call
        // reads as a success in rustock, a divergence older than this rule.
        {
            let rskip692 = true;
            let store = Arc::new(MemoryTrieStore::new());
            let account = AccountState::new(U256::ZERO, U256::from(10u64).pow(U256::from(18)));
            let key = TrieKeySlice::from_key(&rustock_trie::account_key(&SENDER));
            let root = TrieNode::empty().put(&key, &account.encode(), store.as_ref());
            let folder = tempfile::tempdir().expect("a folder");
            let blocks = Arc::new(BlockStore::open(folder.path()).expect("a block store"));
            let executor = RskExecutor::new(ladder(rskip692), blocks);
            let header = crate::rskj_tests::vm::harness::Chain::new(ladder(rskip692), 1).header();
            let tx = priced_call(0, BRIDGE_ADDR, 200_000, &DEADBEEF);
            let result = executor.execute_local_call(&header, &tx, SENDER, &root, store);
            match result {
                Err(_) => {}
                Ok(result) => assert!(
                    !result.success,
                    "a failing direct call must not read as a successful \
                     local call (rskip692={rskip692})"
                ),
            }
        }
    }
}

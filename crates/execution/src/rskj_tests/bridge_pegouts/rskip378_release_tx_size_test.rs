//! RSKIP378 (cardamom1000), from rskj's `ReleaseTransactionBuilderTest`: a
//! release transaction whose estimated virtual size is over 90,000 vbytes is
//! refused where it is built.
//!
//! Before the rule the only ceiling was bitcoinj's own 100,000 bytes, read
//! inside `Wallet.completeTx` -- which for a P2SH-P2WSH federation runs
//! before the inputs carry anything, so the witness the transaction will need
//! is not counted at all. A migration of 2,437 inputs passed it. RSKIP378
//! sizes what the transaction will actually weigh, and the same migration
//! stops at 183.
//!
//! rskj's numbers are the UTXO counts either side of each boundary, and they
//! are what these tests assert. The federation is
//! `P2shP2wshErpFederationBuilder`'s default: twenty members, eleven
//! signatures, mainnet's emergency keys and delay.

use crate::bridge::constants::BridgeConstants;
use crate::bridge::peg;
use crate::bridge::release_tx::{build_pegout_tx, PegoutOutput};
use crate::bridge::storage::BridgeUtxo;
use crate::hardfork::RskHardforkConfig;

use super::support;

/// bitcoinj `BtcTransaction.DEFAULT_TX_FEE`, which rskj's test sets.
const DEFAULT_TX_FEE: u64 = 50_000;
/// One bitcoin, the value of each UTXO rskj's test builds.
const COIN: u64 = 100_000_000;
/// rskj's `THOUSAND_SATOSHIS`, taken off each request so the change output
/// stays.
const THOUSAND_SATOSHIS: u64 = 1_000;
/// bitcoinj's minimum non-dust value for a P2SH output, which rskj's
/// "almost exceeding" cases take off each request instead, so the change
/// output clears dust and stays.
const MIN_NON_DUST_P2SH: u64 = 3 * 5_000 * (8 + 1 + 23 + 148) / 1_000;

/// rskj's test pays each peg-out request a P2PKH address
/// (`BtcECKey.toAddress`), 25 bytes where a federation's P2SH is 23.
fn p2pkh(hash: &[u8; 20]) -> bitcoin::ScriptBuf {
    let mut script = vec![0x76, 0xa9, 0x14];
    script.extend_from_slice(hash);
    script.extend_from_slice(&[0x88, 0xac]);
    bitcoin::ScriptBuf::from_bytes(script)
}

fn p2sh(hash: &[u8; 20]) -> bitcoin::ScriptBuf {
    let mut script = vec![0xa9, 0x14];
    script.extend_from_slice(hash);
    script.push(0x87);
    bitcoin::ScriptBuf::from_bytes(script)
}

/// The redeem script of `P2shP2wshErpFederationBuilder`'s default federation
/// and the P2SH script its address pays, with the flyover prefix where one is
/// asked for.
fn federation(flyover: bool) -> (Vec<u8>, bitcoin::ScriptBuf) {
    let mainnet = BridgeConstants::mainnet();
    let cfg = RskHardforkConfig::mainnet();
    let keys = support::keys(1, 20);
    let mut redeem =
        peg::federation_redeem_for_format_pub(&keys, 4000, &mainnet, &cfg, 6_000_000);
    if flyover {
        // `PUSH32 <derivation hash> OP_DROP` ahead of the federation's.
        let mut prefixed = vec![0x20];
        prefixed.extend_from_slice(&[0x5f; 32]);
        prefixed.push(0x75); // OP_DROP
        prefixed.extend_from_slice(&redeem);
        redeem = prefixed;
    }
    let script = p2sh(&peg::federation_output_hash160(&redeem, 4000));
    (redeem, script)
}

/// Builds a batched peg-out of `utxos` UTXOs of a bitcoin each, paying
/// `requests` recipients, as rskj's test does: each request takes an equal
/// share of the total less `taken`, so a change output is left. A migration
/// pays the new federation's P2SH address instead; `to_federation` says so.
///
/// Answers whether the build succeeded.
fn built(
    utxos: usize,
    requests: usize,
    taken: u64,
    flyover: bool,
    to_federation: bool,
    rskip378: bool,
) -> bool {
    let (redeem, script) = federation(flyover);
    let available: Vec<BridgeUtxo> = (0..utxos)
        .map(|i| BridgeUtxo {
            tx_hash: {
                let mut hash = [0u8; 32];
                hash[..8].copy_from_slice(&(i as u64 + 1).to_be_bytes());
                hash
            },
            vout: 0,
            value_satoshis: COIN,
            height: 1,
            script: script.to_bytes(),
            coinbase: false,
        })
        .collect();
    let total = COIN * utxos as u64;
    let each = total / requests as u64 - taken;
    let outputs: Vec<PegoutOutput> = (0..requests)
        .map(|i| PegoutOutput {
            script: if to_federation {
                p2sh(&[i as u8 + 1; 20])
            } else {
                p2pkh(&[i as u8 + 1; 20])
            },
            amount_satoshis: each,
        })
        .collect();
    build_pegout_tx(
        &available,
        &outputs,
        &script,
        |_: &BridgeUtxo| &redeem[..],
        DEFAULT_TX_FEE,
        2,
        true,
        rskip378,
    )
    .expect("the inputs can be sized")
    .is_ok()
}

/// rskj's `buildBatchedPegouts_whenTxExceedsMaxTxSizeAllowed_preRSKIP378_...`
/// and its `...IsAlmostExceeding...` twin: bitcoinj's 100,000 bytes, read
/// before the inputs are filled, lets a P2SH-P2WSH release of 2,437 inputs
/// through and stops it one input later. Each further recipient costs one
/// input's room.
#[test]
fn before_rskip378_a_batched_pegout_stops_at_bitcoinjs_own_size() {
    for (utxos, requests) in [(2438, 1), (2437, 2), (2436, 3)] {
        assert!(
            !built(utxos, requests, THOUSAND_SATOSHIS, false, false, false),
            "{utxos} UTXOs and {requests} requests must be over the size"
        );
    }
    for (utxos, requests) in [(2437, 1), (2436, 2), (2435, 3)] {
        assert!(
            built(utxos, requests, MIN_NON_DUST_P2SH, false, false, false),
            "{utxos} UTXOs and {requests} requests must build"
        );
    }
}

/// rskj's `buildBatchedPegouts_whenTxExceedsMaxTxSizeAllowed_...` from
/// activation: the 90,000-vbyte ceiling, which counts the witness each input
/// will carry, stops the same federation two thousand inputs earlier.
#[test]
fn from_rskip378_a_batched_pegout_stops_at_ninety_thousand_vbytes() {
    for (utxos, requests) in [(184, 1), (183, 14), (182, 29), (181, 43), (180, 58)] {
        assert!(
            !built(utxos, requests, THOUSAND_SATOSHIS, false, false, true),
            "{utxos} UTXOs and {requests} requests must be over the size"
        );
    }
    for (utxos, requests) in [(183, 13), (182, 28), (181, 42), (180, 56)] {
        assert!(
            built(utxos, requests, MIN_NON_DUST_P2SH, false, false, true),
            "{utxos} UTXOs and {requests} requests must build"
        );
    }
}

/// rskj's `buildMigrationTransaction_whenTxExceedMaxTxSizeAllowed_...`: a
/// migration pays one output, and the boundary moves with it -- 2,437 inputs
/// before the rule, 183 from it.
#[test]
fn a_migrations_single_output_moves_the_boundary() {
    for (rskip378, last, first_over) in [(false, 2_437, 2_438), (true, 183, 184)] {
        assert!(
            built(last, 1, MIN_NON_DUST_P2SH, false, true, rskip378),
            "rskip378={rskip378}: {last} inputs must build"
        );
        assert!(
            !built(first_over, 1, THOUSAND_SATOSHIS, false, true, rskip378),
            "rskip378={rskip378}: {first_over} inputs must not"
        );
    }
}

/// rskj's `buildMigrationTransaction_whenTxWithFlyoverUtxos...`: a flyover
/// redeem script carries its 34-byte prefix into every input's witness, and
/// the boundary drops by three inputs.
#[test]
fn a_flyover_redeem_costs_three_inputs_of_room() {
    assert!(
        built(180, 1, MIN_NON_DUST_P2SH, true, true, true),
        "180 flyover inputs must build"
    );
    assert!(
        !built(181, 1, THOUSAND_SATOSHIS, true, true, true),
        "181 flyover inputs must not"
    );
}

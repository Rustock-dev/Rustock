//! rskj's `BridgeUtilsTest.CalculateMigrationTransactionOutputsValuesTest` and
//! `BridgeSupportProcessFundsMigrationTest`: RSKIP455 (cardamom1000), the
//! migration with multiple UTXOs.
//!
//! Three things change at once. The migration may take 150 inputs rather
//! than the peg-out's fifty; it pays the active federation in outputs of
//! twenty bitcoin rather than one output of everything; and a migration that
//! cannot be built is no longer an error -- the round creates nothing, and
//! the retiring federation is kept until a round past the migration age
//! creates nothing at all.

use super::support::*;

/// `migrationValueForMultipleOutputs` (T), twenty bitcoin.
const T: u64 = 20 * BTC;
/// `maxOutputsPerMigrationTransaction`.
const MAX_OUTPUTS: usize = 50;
/// bitcoinj's `Coin.SATOSHI`.
const SATOSHI: u64 = 1;

fn split(value: u64) -> Vec<u64> {
    crate::bridge::peg::migration_output_values(value, &BridgeConstants::mainnet())
}

/// rskj's `WithValueBelowMTMUThreshold`: under twice T the migration still
/// pays one output of everything.
#[test]
fn a_value_below_twice_the_multiple_outputs_value_is_one_output() {
    for value in [T - SATOSHI, T, 2 * T - SATOSHI] {
        assert_eq!(split(value), vec![value], "{value}");
    }
}

/// rskj's `WithValueBetweenMTMUAndLargeMTMUThreshold`: outputs of exactly T,
/// with whatever is left over added to the last of them.
#[test]
fn a_value_between_the_two_thresholds_is_outputs_of_the_multiple_outputs_value() {
    assert_eq!(split(2 * T), vec![T, T]);
    assert_eq!(split(2 * T + SATOSHI), vec![T, T + SATOSHI]);
    assert_eq!(split(3 * T - SATOSHI), vec![T, 2 * T - SATOSHI]);
    assert_eq!(split(3 * T), vec![T, T, T]);
    assert_eq!(split(3 * T + SATOSHI), vec![T, T, T + SATOSHI]);

    // Just below fifty T: forty-nine outputs, the last holding two T less a
    // satoshi (the forty-eighth T could not be paid in full).
    let just_below_large = MAX_OUTPUTS as u64 * T - SATOSHI;
    let outputs = split(just_below_large);
    assert_eq!(outputs.len(), MAX_OUTPUTS - 1);
    assert!(outputs[..MAX_OUTPUTS - 2].iter().all(|&v| v == T));
    assert_eq!(outputs[MAX_OUTPUTS - 2], 2 * T - SATOSHI);
}

/// rskj's `WithValueAboveLargeMTMUThreshold`: from fifty T the balance is
/// split evenly in fifty outputs, the last carrying the remainder.
#[test]
fn a_value_at_fifty_times_the_multiple_outputs_value_is_fifty_even_outputs() {
    let large = MAX_OUTPUTS as u64 * T;
    assert_eq!(split(large), vec![T; MAX_OUTPUTS]);

    let outputs = split(large + SATOSHI);
    assert_eq!(outputs.len(), MAX_OUTPUTS);
    assert!(outputs[..MAX_OUTPUTS - 1].iter().all(|&v| v == T));
    assert_eq!(outputs[MAX_OUTPUTS - 1], T + SATOSHI);

    assert_eq!(split(2 * large), vec![2 * T; MAX_OUTPUTS]);

    let outputs = split(2 * large + SATOSHI);
    assert_eq!(outputs.len(), MAX_OUTPUTS);
    assert!(outputs[..MAX_OUTPUTS - 1].iter().all(|&v| v == 2 * T));
    assert_eq!(outputs[MAX_OUTPUTS - 1], 2 * T + SATOSHI);
}

/// rskj's `BridgeSupportProcessFundsMigrationTest.FEE_PER_KB`, 8,000
/// satoshis, which is what its figures are built on.
const FEE_PER_KB: u64 = 8_000;

/// rskj's `P2shP2wshErpFederationBuilder` default: twenty members, which the
/// sizes here depend on -- a migration of 150 of its inputs is about 73,500
/// vbytes, inside RSKIP378's ceiling of 90,000, and a single one costs more
/// than rskj's below-the-threshold balance can pay in fees.
fn segwit_federation() -> Vec<[u8; 33]> {
    keys(1, 20)
}

/// Mainnet's Bridge at `number`, its P2SH-P2WSH retiring federation of
/// twenty members holding one UTXO of each value in `values`, inside the
/// migration's window or past its age.
fn migrating_with(number: u64, values: &[u64], past: bool) -> Collections {
    let age = activation_age(number) + if past { MIGRATION_AGE_END } else { 1 };
    let mut collections = Collections::mainnet_at(number);
    put_named(
        &mut collections.bridge.ctx,
        "feePerKb",
        &rlp_encode_element(&FEE_PER_KB.to_be_bytes()[6..]),
    );
    collections.active(number - age, 10);

    let members = segwit_federation();
    store_federation(
        &mut collections.bridge.ctx,
        OLD_FEDERATION,
        &members,
        1,
        P2SH_P2WSH_ERP,
    );
    let script = address_of(&members);
    let utxos: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, &satoshis)| utxo((i as u8).wrapping_add(0x80), satoshis, script.clone()))
        .collect();
    crate::bridge::storage::store_old_federation_utxos(&mut collections.bridge.ctx, &utxos);
    collections
}

/// What is left of the retiring federation's UTXOs.
fn retiring_utxos(collections: &mut Collections) -> usize {
    crate::bridge::storage::load_old_federation_utxos(&mut collections.bridge.ctx).len()
}

/// Whether the retiring federation is still stored.
fn retiring_federation(collections: &mut Collections) -> bool {
    named(&mut collections.bridge.ctx, "oldFederation").is_some_and(|stored| !stored.is_empty())
}

/// The outputs of the only migration transaction waiting, and how many
/// inputs it spends.
fn only_migration(collections: &mut Collections) -> (usize, Vec<u64>) {
    let waiting = collections.waiting();
    assert_eq!(waiting.len(), 1, "one migration transaction");
    let tx = &waiting[0];
    (
        tx.input.len(),
        tx.output.iter().map(|o| o.value.to_sat()).collect(),
    )
}

/// rskj's `WithUtxosSumBelowMTMUThreshold.updateCollections_duringMigration_withOneUtxoBelowMTMUThresholdValue_shouldCreateMigrationTx`:
/// below twice T the migration still pays the active federation once.
#[test]
fn a_balance_below_the_threshold_migrates_in_one_output() {
    let mut collections = migrating_with(MAINNET_CARDAMOM1000, &[2 * T - SATOSHI], false);
    collections.update();
    let (inputs, outputs) = only_migration(&mut collections);
    assert_eq!(inputs, 1);
    assert_eq!(outputs.len(), 1);
    assert!(outputs[0] < 2 * T, "the fee comes out of the output");
    assert!(retiring_federation(&mut collections));
}

/// rskj's `WithUtxosSumBetweenMTMUAndLargeMTMUThreshold.updateCollections_duringMigration_withOneUtxoExactlyMTMUThresholdValue_shouldCreateMigrationTxWithMultipleOutputs`.
#[test]
fn a_balance_at_the_threshold_migrates_in_two_outputs() {
    let mut collections = migrating_with(MAINNET_CARDAMOM1000, &[2 * T], false);
    collections.update();
    let (inputs, outputs) = only_migration(&mut collections);
    assert_eq!(inputs, 1);
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs.iter().sum::<u64>(), 2 * T - fee_paid(&outputs, 2 * T));
}

/// The fee a migration of `balance` paid, read back from its outputs.
fn fee_paid(outputs: &[u64], balance: u64) -> u64 {
    balance - outputs.iter().sum::<u64>()
}

/// rskj's `WithUtxosSumAboveLargeMTMUThreshold.updateCollections_duringMigration_withOneUtxoExactlyAtLargeMTMUThreshold_shouldCreateMigrationTxWithMaxOutputs`.
#[test]
fn a_balance_at_fifty_times_the_value_migrates_in_fifty_outputs() {
    let mut collections =
        migrating_with(MAINNET_CARDAMOM1000, &[MAX_OUTPUTS as u64 * T], false);
    collections.update();
    let (inputs, outputs) = only_migration(&mut collections);
    assert_eq!(inputs, 1);
    assert_eq!(outputs.len(), MAX_OUTPUTS);
}

/// rskj's `updateCollections_duringMigration_preRSKIP455_withMoreUtxosThanMaxInputs_shouldCreateAMigrationTxEachTime`
/// against its post-RSKIP455 reading: the cap on a migration's inputs is
/// fifty below the rule and 150 from it.
#[test]
fn rskip455_raises_the_inputs_a_migration_takes_to_a_hundred_and_fifty() {
    for (number, inputs_taken, outputs) in [
        (MAINNET_VETIVER900, 50usize, 1usize),
        // 150 bitcoin is between the two thresholds, so seven outputs: six
        // of twenty bitcoin and a last one of thirty.
        (MAINNET_CARDAMOM1000, 150usize, 7usize),
    ] {
        let mut collections = migrating_with(number, &[BTC; 151], false);
        collections.update();
        let (inputs, out) = only_migration(&mut collections);
        assert_eq!(inputs, inputs_taken, "{number}");
        assert_eq!(out.len(), outputs, "{number}");
        assert_eq!(retiring_utxos(&mut collections), 151 - inputs_taken, "{number}");
        assert!(retiring_federation(&mut collections), "{number}");
    }
}

/// rskj's `updateCollections_duringMigration_preRSKIP455_withManyMinNonDustRetiringUtxos_whenMigrationBuildFails_shouldThrowIllegalStateException`
/// against
/// `updateCollections_duringMigration_postRSKIP455_withManyMinNonDustRetiringUtxos_shouldNotCreateMigrationTx`:
/// a wallet that holds nothing but dust fails the call below the rule and is
/// quietly left alone from it.
#[test]
fn rskip455_stops_a_migration_that_cannot_be_built_from_failing_the_call() {
    for (number, fails) in [(MAINNET_VETIVER900, true), (MAINNET_CARDAMOM1000, false)] {
        let mut collections = migrating_with(number, &[2_730; 5], false);
        assert_eq!(collections.try_update().is_err(), fails, "{number}");
        assert!(collections.waiting().is_empty(), "{number}");
        assert!(retiring_federation(&mut collections), "{number}");
        assert_eq!(retiring_utxos(&mut collections), 5, "{number}");
    }
}

/// rskj's `updateCollections_pastMigrationAge_preRSKIP455_withMoreUtxosThanMaxInputs_shouldCreateLastMigrationTxWithMaxInputsAndClearRetiringFedEvenIfUtxosRemain`
/// against
/// `updateCollections_pastMigrationAge_aboveMaxInputsPerPegoutTx_...shouldCreateMigrationTxWithMultipleOutputsAndClearRetiringFedOnceAllSpendableFundsAreMigrated`:
/// past the migration's age the federation was forgotten with its UTXOs
/// still unspent; from RSKIP455 it lives until a round creates nothing.
#[test]
fn rskip455_keeps_the_retiring_federation_until_a_round_creates_nothing() {
    let mut before = migrating_with(MAINNET_VETIVER900, &[BTC; 151], true);
    before.update();
    assert_eq!(retiring_utxos(&mut before), 101);
    assert!(!retiring_federation(&mut before), "the federation is forgotten");

    let mut after = migrating_with(MAINNET_CARDAMOM1000, &[BTC; 151], true);
    after.update();
    assert_eq!(retiring_utxos(&mut after), 1);
    assert!(
        retiring_federation(&mut after),
        "a round that created a migration keeps the federation"
    );

    // The next round moves the last UTXO, and still keeps the federation.
    after.at_block(MAINNET_CARDAMOM1000 + 1);
    after.update();
    assert_eq!(after.waiting().len(), 2);
    assert_eq!(retiring_utxos(&mut after), 0);
    assert!(retiring_federation(&mut after));

    // The round after that has nothing to move, and forgets it.
    after.at_block(MAINNET_CARDAMOM1000 + 2);
    after.update();
    assert_eq!(after.waiting().len(), 2);
    assert!(!retiring_federation(&mut after));
}

/// rskj's `updateCollections_duringMigration_preRSKIP455_withBalanceBelowMigrationCreationThreshold_shouldNotCreateMigrationTx`
/// and its post-RSKIP455 twin: below the rule a balance under half the fee
/// per kilobyte is not even tried, and from it any positive balance is --
/// and here builds nothing all the same, so neither creates a migration.
#[test]
fn a_balance_under_half_the_fee_per_kilobyte_migrates_nothing_either_way() {
    for number in [MAINNET_VETIVER900, MAINNET_CARDAMOM1000] {
        // `Collections::mainnet_at` sets the fee per kilobyte to a millicoin.
        let mut collections = migrating_with(number, &[FEE_PER_KB / 2], false);
        assert!(collections.try_update().is_ok(), "{number}");
        assert!(collections.waiting().is_empty(), "{number}");
        assert!(retiring_federation(&mut collections), "{number}");
    }
}

/// Where RSKIP455 meets RSKIP378: the 150 inputs the rule allows a migration
/// have to fit the 90,000-vbyte ceiling the same fork brings, and for the
/// twenty-member P2SH-P2WSH federation rskj sizes its own tests on, they do
/// -- 73,585 vbytes, with room to spare. The two rules ship together, so a
/// migration that
/// took its full cap and was then refused for its size would move nothing
/// at all, round after round.
#[test]
fn the_largest_migration_rskip455_allows_fits_inside_rskip378s_ceiling() {
    let mut collections = migrating_with(MAINNET_CARDAMOM1000, &[BTC; 151], false);
    collections.update();
    let (inputs, _) = only_migration(&mut collections);
    assert_eq!(inputs, 150);

    let tx = collections.waiting().remove(0);
    let redeem = crate::bridge::peg::federation_redeem_for_format_pub(
        &segwit_federation(),
        P2SH_P2WSH_ERP,
        &BridgeConstants::mainnet(),
        &RskHardforkConfig::mainnet(),
        MAINNET_CARDAMOM1000,
    );
    let vsize = crate::bridge::release_tx::unsigned_segwit_vsize(
        &tx,
        std::iter::repeat_n(&redeem[..], inputs),
        11,
    );
    assert!(
        vsize <= crate::bridge::release_tx::MAX_RELEASE_TX_VSIZE,
        "a full migration is {vsize} vbytes"
    );
}

/// What RSKIP378 leaves RSKIP455: a migration paying the fifty outputs the
/// rule allows tops out at **180** inputs, not the 199 RSKIP455's rationale
/// counts on. The spec argues 150 is a safe margin below a maximum of 199
/// inputs, but that maximum is bitcoin's own standardness limit, and the
/// same fork brings a tighter one of its own -- 90,000 vbytes. 150 inputs
/// are 75,111 vbytes and still comfortable; a cap raised past 180 would
/// build migrations the Bridge then refuses.
#[test]
fn rskip378_leaves_a_fifty_output_migration_a_hundred_and_eighty_inputs() {
    let redeem = crate::bridge::peg::federation_redeem_for_format_pub(
        &segwit_federation(),
        P2SH_P2WSH_ERP,
        &BridgeConstants::mainnet(),
        &RskHardforkConfig::mainnet(),
        MAINNET_CARDAMOM1000,
    );
    let script = bitcoin::ScriptBuf::from_bytes(p2sh(
        &crate::bridge::peg::federation_output_hash160(&redeem, P2SH_P2WSH_ERP),
    ));
    // The transaction `ReleaseTransactionBuilder` hands the estimator: each
    // input carries the 36 placeholder bytes a segwit-compatible scriptSig
    // takes, and no witness yet.
    let sized = |inputs: usize| {
        let tx = bitcoin::Transaction {
            version: bitcoin::transaction::Version(2),
            lock_time: bitcoin::absolute::LockTime::ZERO,
            input: (0..inputs)
                .map(|i| bitcoin::TxIn {
                    previous_output: bitcoin::OutPoint {
                        txid: bitcoin::hashes::Hash::from_byte_array([i as u8; 32]),
                        vout: 0,
                    },
                    script_sig: bitcoin::ScriptBuf::from_bytes(vec![0u8; 36]),
                    sequence: bitcoin::Sequence::MAX,
                    witness: bitcoin::Witness::new(),
                })
                .collect(),
            output: (0..MAX_OUTPUTS)
                .map(|_| bitcoin::TxOut {
                    value: bitcoin::Amount::from_sat(T),
                    script_pubkey: script.clone(),
                })
                .collect(),
        };
        crate::bridge::release_tx::unsigned_segwit_vsize(
            &tx,
            std::iter::repeat_n(&redeem[..], inputs),
            11,
        )
    };
    const CEILING: usize = crate::bridge::release_tx::MAX_RELEASE_TX_VSIZE;
    assert_eq!(sized(150), 75_111);
    assert_eq!(sized(180), 89_811);
    assert!(sized(180) <= CEILING);
    assert!(sized(181) > CEILING);
}

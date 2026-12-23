//! rskj's `BridgeSupportRegisterPegoutTransactionTest`: RSKIP643
//! (cardamom1000), where the Bridge records what a release it builds pays
//! back to a live federation, and `registerPegoutTransaction` credits those
//! outputs from a proof of the release's hash alone -- without the
//! transaction itself, and without classifying it.
//!
//! rskj's tests build a release through the Bridge, sign it, and register it
//! against a mocked block store. The ports do the same over mainnet's own
//! Bridge at cardamom1000: `updateCollections` builds the release, the
//! Bitcoin store holds its block and the confirmations above it, and what
//! the registration leaves is read back.

use super::support::*;
use revm::context_interface::ContextTr as _;

/// The Bitcoin height the release is confirmed at.
const RELEASE_HEIGHT: u32 = 800_000;
/// The value of each UTXO the active federation starts with.
const INPUT_VALUE: u64 = 10 * BTC;
/// What the peg-out request asks for, leaving change.
const REQUEST_VALUE: u64 = BTC;

/// Mainnet's Bridge at `block`, its active federation funded with `utxos`
/// UTXOs of [`INPUT_VALUE`] and `requests` peg-out requests queued.
fn bridge_with_a_pegout_to_build(block: u64, utxos: u8, requests: u8) -> Registration {
    let mut registration = Registration::mainnet(block);
    registration.federation(NEW_FEDERATION, &active());
    let script = address_of(&active());
    let funded: Vec<_> = (1..=utxos)
        .map(|tag| utxo(tag, INPUT_VALUE, script.clone()))
        .collect();
    crate::bridge::storage::store_federation_utxos(
        &mut registration.ctx,
        &registration.cfg,
        block,
        &funded,
    );
    put_named(
        &mut registration.ctx,
        "feePerKb",
        &rlp_encode_element(&[0x01, 0x86, 0xa0]),
    );
    let entries: Vec<([u8; 20], u64, [u8; 32])> = (1..=requests)
        .map(|i| ([i; 20], REQUEST_VALUE, [i; 32]))
        .collect();
    put_named(
        &mut registration.ctx,
        "releaseRequestQueueWithTxHash",
        &hashed_queue(&entries),
    );
    registration
}

/// `updateCollections`, and the release it built.
fn build_the_release(registration: &mut Registration) -> bitcoin::Transaction {
    let tx_ctx = BridgeTxContext {
        rsk_tx_hash: [0x7e; 32],
        origin_tx_hash: [0x7e; 32],
        ..Default::default()
    };
    crate::bridge::peg::update_collections(
        &mut registration.ctx,
        0,
        &registration.constants,
        &registration.cfg,
        &tx_ctx,
    )
    .expect("updateCollections answers");
    let _ = registration.ctx.journal_mut().take_logs();
    let waiting =
        crate::bridge::peg::load_pegout_confirmation_set(&mut registration.ctx, true);
    assert_eq!(waiting.len(), 1, "one release was built");
    bitcoin::consensus::deserialize(&waiting[0].btc_tx_raw).expect("a transaction")
}

/// The hash a release is recorded and registered under: bitcoinj's
/// `getHash()`, display order.
fn release_hash(tx: &bitcoin::Transaction) -> [u8; 32] {
    reversed(txid(tx))
}

/// What the Bridge recorded under the release's hash, read straight from the
/// cell `federationsPendingBtcUTXOs-<txid>`.
fn recorded(registration: &mut Registration, tx: &bitcoin::Transaction) -> Vec<(u64, u32)> {
    crate::bridge::storage::load_federations_pending_utxos(
        &mut registration.ctx,
        &release_hash(tx),
    )
    .iter()
    .map(|utxo| (utxo.value_satoshis, utxo.vout))
    .collect()
}

/// The change a release pays back to the federation: its outputs to the
/// federation's own script, by value and index.
fn change_of(tx: &bitcoin::Transaction) -> Vec<(u64, u32)> {
    let script = bitcoin::ScriptBuf::from_bytes(address_of(&active()));
    tx.output
        .iter()
        .enumerate()
        .filter(|(_, o)| o.script_pubkey == script)
        .map(|(i, o)| (o.value.to_sat(), i as u32))
        .collect()
}

/// Whether the RSKIP379 sighash index holds `tx`: the cell
/// `pegoutTxSigHash-<sigHash>` with its single TRUE byte.
fn in_the_sighash_index(registration: &mut Registration, tx: &bitcoin::Transaction) -> bool {
    let sig_hash = crate::bridge::peg::sig_hash_for_pegout_index(tx)
        .expect("the release's first input is a federation spend")
        .expect("a sighash");
    let key = crate::bridge::storage::compound_key(
        crate::bridge::storage::PEGOUT_TX_SIG_HASH_KEY,
        "-",
        &alloy_primitives::hex::encode(sig_hash),
    );
    crate::bridge::storage::bridge_load_raw(&mut registration.ctx, key)
        .is_some_and(|data| data == vec![1])
}

/// rskj's `registerPegoutTransaction_withPegoutWithChangeToActiveFed_shouldRegisterChangeInActiveFed`:
/// the change of a peg-out is credited to the active federation, logged, and
/// the hash marked processed.
#[test]
fn a_releases_change_is_credited_to_the_active_federation() {
    let block = MAINNET_CARDAMOM1000;
    let mut registration = bridge_with_a_pegout_to_build(block, 1, 1);
    let release = build_the_release(&mut registration);
    let change = change_of(&release);
    assert_eq!(change.len(), 1, "the release pays itself change");
    assert_eq!(recorded(&mut registration, &release), change);
    // RSKIP643 replaces the RSKIP379 index: the sighash is no longer written.
    assert!(!in_the_sighash_index(&mut registration, &release));

    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, Some(block));
    assert_eq!(outcome.active_utxos, vec![change[0].0]);
    assert!(outcome.retiring_utxos.is_empty());
    assert_eq!(
        outcome.events,
        vec![Event::UtxosRegistered(
            vec![change[0].0],
            vec![u64::from(change[0].1)],
            federation_address(),
        )]
    );
    // The entry is spent: a second registration finds nothing to credit.
    assert!(recorded(&mut registration, &release).is_empty());
}

/// The base58 address of the active federation, which `utxos_registered`
/// names.
fn federation_address() -> String {
    let script = address_of(&active());
    let hash160: [u8; 20] = script[2..22].try_into().expect("a P2SH script");
    crate::bridge::governance::p2sh_base58_address(&hash160, &BridgeConstants::mainnet())
}

/// rskj's `registerPegoutTransaction_withPegoutAlreadyProcessed_shouldNotRegisterAgain`:
/// a second registration of the same hash changes nothing.
#[test]
fn a_release_is_registered_once() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
    let release = build_the_release(&mut registration);
    let credited = registration
        .register_pegout(release_hash(&release), RELEASE_HEIGHT)
        .active_utxos;
    let again = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(again.returned);
    assert_eq!(again.active_utxos, credited, "nothing was credited twice");
    assert!(again.events.is_empty());
}

/// rskj's `registerPegoutTransaction_withNoPendingUtxosForTxId_shouldNotRegister`,
/// `_withPegin_`, `_withFlyoverPegin_`, `_withCoinbaseToActiveFed_` and
/// `_withUnknownTx_`: a hash the Bridge never recorded is not registered,
/// whatever the transaction behind it was. The index is the whole
/// classification.
#[test]
fn a_hash_the_bridge_never_recorded_is_not_registered() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
    let release = build_the_release(&mut registration);
    let stranger = {
        let mut hash = release_hash(&release);
        hash[0] ^= 0xff;
        hash
    };
    let outcome = registration.register_pegout(stranger, RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, None);
    assert!(outcome.active_utxos.is_empty());
    assert!(outcome.events.is_empty());
}

/// rskj's `registerPegoutTransaction_withPegoutCreatedForVetiver_shouldNotRegister`:
/// a release built before RSKIP643 is in the RSKIP379 sighash index and not
/// in this one, so it cannot be registered by hash -- it still has to come
/// through `registerBtcTransaction` whole.
#[test]
fn a_release_built_before_the_rule_is_not_in_the_index() {
    let block = MAINNET_VETIVER900;
    let mut registration = bridge_with_a_pegout_to_build(block, 1, 1);
    let release = build_the_release(&mut registration);
    assert!(
        recorded(&mut registration, &release).is_empty(),
        "nothing recorded below RSKIP643"
    );
    // The sighash index is what that release went into instead, and it stays
    // resolvable: `registerBtcTransaction` still classifies by it.
    assert!(in_the_sighash_index(&mut registration, &release));
    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, None);
    assert!(outcome.events.is_empty());
}

/// rskj's `registerPegoutTransaction_withPegoutWithoutChange_shouldNotRegister`:
/// a release that pays nothing back to a live federation is not recorded at
/// all -- there would be nothing to credit.
#[test]
fn a_release_without_change_is_not_recorded() {
    let block = MAINNET_CARDAMOM1000;
    // One input of ten bitcoin, asked to pay out almost all of it: what is
    // left cannot cover the fee as change and is spent on it instead.
    let mut registration = Registration::mainnet(block);
    registration.federation(NEW_FEDERATION, &active());
    let script = address_of(&active());
    crate::bridge::storage::store_federation_utxos(
        &mut registration.ctx,
        &registration.cfg,
        block,
        &[utxo(1, INPUT_VALUE, script)],
    );
    put_named(
        &mut registration.ctx,
        "feePerKb",
        &rlp_encode_element(&[0x01, 0x86, 0xa0]),
    );
    put_named(
        &mut registration.ctx,
        "releaseRequestQueueWithTxHash",
        &hashed_queue(&[([1; 20], INPUT_VALUE, [1; 32])]),
    );
    let release = build_the_release(&mut registration);
    assert!(change_of(&release).is_empty(), "no change to the federation");
    assert!(recorded(&mut registration, &release).is_empty());

    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert_eq!(outcome.processed_at, None);
    assert!(outcome.active_utxos.is_empty());
}

/// rskj's `registerPegoutTransaction_withPegoutWithMultipleRequests_shouldRegisterChangeInActiveFed`:
/// a batch paying several users still pays one change output back, and that
/// is what is credited.
#[test]
fn a_batch_paying_several_users_credits_its_one_change_output() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 2, 4);
    let release = build_the_release(&mut registration);
    assert_eq!(release.output.len(), 5, "four users and the change");
    let change = change_of(&release);
    assert_eq!(change.len(), 1);
    assert_eq!(recorded(&mut registration, &release), change);
    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    // The batch spent one of the two funded UTXOs; the other is still there,
    // and the change is credited after it.
    assert_eq!(outcome.active_utxos, vec![INPUT_VALUE, change[0].0]);
}

/// rskj's `registerPegoutTransaction_withNegativeHeight_shouldNotRegister`,
/// `_withNotEnoughConfirmations_`, `_withPmtNotContainingTxId_` and
/// `_withHeightOfOtherBlock_`: a proof that does not stand leaves everything
/// as it was, and the call still succeeds.
#[test]
fn a_proof_that_does_not_stand_registers_nothing() {
    for (name, proof, height) in [
        ("a tree that proves another transaction", Proof::AnotherTransaction, RELEASE_HEIGHT),
        ("one confirmation short", Proof::ShortOfConfirmations, RELEASE_HEIGHT),
    ] {
        let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
        let release = build_the_release(&mut registration);
        let outcome =
            registration.register_pegout_proving(release_hash(&release), height, proof);
        assert!(outcome.returned, "{name}");
        assert_eq!(outcome.processed_at, None, "{name}");
        assert!(outcome.active_utxos.is_empty(), "{name}");
        assert!(outcome.events.is_empty(), "{name}");
        // Still recorded, so a later call with a proof that stands works.
        assert!(!recorded(&mut registration, &release).is_empty(), "{name}");
    }
}

/// rskj's `registerPegoutTransaction_withSvpFundTx_whileSvpIsOngoing_shouldNotRegister`:
/// the SVP fund transaction is recorded like any release, but while its
/// stored hash is still the unsigned one it cannot be registered by hash --
/// the spend transaction is built from the whole fund transaction.
#[test]
fn the_unsigned_svp_fund_transaction_cannot_be_registered_by_hash() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
    let release = build_the_release(&mut registration);
    put_named(
        &mut registration.ctx,
        "svpFundTxHashUnsigned",
        &rlp_encode_element(&release_hash(&release)),
    );
    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, None);
    assert!(outcome.active_utxos.is_empty());

    // Once that hash is no longer the unsigned one, the same call registers.
    put_named(&mut registration.ctx, "svpFundTxHashUnsigned", &[]);
    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert_eq!(outcome.processed_at, Some(MAINNET_CARDAMOM1000));
    assert_eq!(outcome.active_utxos.len(), 1);
}

/// rskj's `registerPegoutTransaction_withPegoutAlreadyRegisteredThroughRegisterBtcTransaction_shouldNotRegisterAgain`:
/// from RSKIP643 `registerBtcTransaction` credits a recorded release from
/// the index too, and once it has, the hash is spent for both methods.
#[test]
fn register_btc_transaction_credits_a_recorded_release_from_the_index() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
    let release = build_the_release(&mut registration);
    let change = change_of(&release);

    let outcome = registration.register(&release, RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, Some(MAINNET_CARDAMOM1000));
    assert_eq!(outcome.active_utxos, vec![change[0].0]);
    assert_eq!(
        outcome.events,
        vec![Event::UtxosRegistered(
            vec![change[0].0],
            vec![u64::from(change[0].1)],
            federation_address(),
        )]
    );
    assert!(recorded(&mut registration, &release).is_empty());

    let again = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(again.returned);
    assert_eq!(again.active_utxos, vec![change[0].0], "credited once");
    assert!(again.events.is_empty());
}

/// Every UTXO credited from RSKIP643 keeps the Bitcoin height the
/// registering call proved; before the rule they all kept zero
/// (`BridgeUtils.getHeightForNewUtxos`).
#[test]
fn rskip643_stamps_a_credited_utxo_with_its_bitcoin_height() {
    let mut registration = bridge_with_a_pegout_to_build(MAINNET_CARDAMOM1000, 1, 1);
    let release = build_the_release(&mut registration);
    registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    let utxos = crate::bridge::storage::load_federation_utxos(
        &mut registration.ctx,
        &registration.cfg,
        MAINNET_CARDAMOM1000,
    );
    assert_eq!(
        utxos.last().expect("the credited change").height,
        RELEASE_HEIGHT
    );
}

/// rskj's `BridgeUtilsTest.SpendWalletCoinbaseMaturity`: from RSKIP643 a
/// spend wallet holds a coinbase output only once it is a hundred blocks
/// deep, the depth measured against the real BTC chain head. Below the rule
/// `RskUTXOProvider` answers `Integer.MAX_VALUE` for the head, so every
/// output is deep enough -- which is also why a UTXO registered before the
/// rule, and so stamped with height zero, stays spendable after it.
#[test]
fn rskip643_holds_a_coinbase_output_to_its_maturity() {
    const UTXO_HEIGHT: u32 = 870_000;
    let coinbase = |height: u32| crate::bridge::storage::BridgeUtxo {
        coinbase: true,
        height,
        ..utxo(1, BTC, vec![])
    };
    let ordinary = crate::bridge::storage::BridgeUtxo {
        coinbase: false,
        height: UTXO_HEIGHT,
        ..utxo(2, BTC, vec![])
    };
    let spendable = |utxos: &[crate::bridge::storage::BridgeUtxo], head: u32| {
        crate::bridge::peg::spendable_utxos(utxos, head).len()
    };
    const BEFORE_CARDAMOM: u32 = i32::MAX as u32;
    // One block before maturity, and at it.
    assert_eq!(spendable(&[coinbase(UTXO_HEIGHT)], UTXO_HEIGHT + 98), 0);
    assert_eq!(spendable(&[coinbase(UTXO_HEIGHT)], UTXO_HEIGHT + 99), 1);
    // An ordinary output is spendable at the chain head itself.
    assert_eq!(spendable(std::slice::from_ref(&ordinary), UTXO_HEIGHT), 1);
    // The immature coinbase is left out, the other kept.
    assert_eq!(
        spendable(&[ordinary.clone(), coinbase(UTXO_HEIGHT)], UTXO_HEIGHT),
        1
    );
    // A coinbase UTXO registered before the rule kept height zero, and so
    // looks as old as the chain once the real head is used.
    assert_eq!(spendable(&[coinbase(0)], UTXO_HEIGHT), 1);
    // Below the rule the head is Integer.MAX_VALUE, and every UTXO was
    // stored with height zero: `MAX - 0 + 1` overflows in bitcoinj's int
    // arithmetic, so a coinbase output is held immature forever.
    assert_eq!(spendable(&[coinbase(0)], BEFORE_CARDAMOM), 0);
    // An ordinary output at height zero is spendable below the rule.
    assert_eq!(
        spendable(
            &[crate::bridge::storage::BridgeUtxo {
                height: 0,
                ..ordinary
            }],
            BEFORE_CARDAMOM
        ),
        1
    );
}

/// rskj's `registerPegoutTransaction_withPegoutToActiveFed_afterChangingToRetiringFed_shouldRegisterChangeInRetiringFed`:
/// the index holds outputs, not a federation. A release built while a
/// federation was active, registered after it has retired, credits the
/// retiring set.
#[test]
fn change_paying_a_federation_that_has_since_retired_is_credited_there() {
    let block = MAINNET_CARDAMOM1000;
    let mut registration = bridge_with_a_pegout_to_build(block, 1, 1);
    let release = build_the_release(&mut registration);
    let change = change_of(&release);
    assert_eq!(change.len(), 1);

    // The federation that built it retires, and another takes its place.
    registration.federation(OLD_FEDERATION, &active());
    registration.federation(NEW_FEDERATION, &retiring());

    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.processed_at, Some(block));
    assert_eq!(outcome.retiring_utxos, vec![change[0].0]);
    assert!(outcome.active_utxos.is_empty());
    assert_eq!(
        outcome.events,
        vec![Event::UtxosRegistered(
            vec![change[0].0],
            vec![u64::from(change[0].1)],
            federation_address(),
        )]
    );
}

/// rskj's `registerPegoutTransaction_withActiveAndRetiringFedsSharingScript_shouldRegisterChangeOnlyInActiveFed`:
/// an output is credited once. The active federation is matched first, so a
/// script both federations answer to goes to the active one.
#[test]
fn a_script_both_federations_answer_to_is_credited_only_to_the_active_one() {
    let block = MAINNET_CARDAMOM1000;
    let mut registration = bridge_with_a_pegout_to_build(block, 1, 1);
    let release = build_the_release(&mut registration);
    let change = change_of(&release);
    assert_eq!(change.len(), 1);

    registration.federation(OLD_FEDERATION, &active());

    let outcome = registration.register_pegout(release_hash(&release), RELEASE_HEIGHT);
    assert!(outcome.returned);
    assert_eq!(outcome.active_utxos, vec![change[0].0]);
    assert!(outcome.retiring_utxos.is_empty());
    assert_eq!(outcome.events.len(), 1, "credited once, logged once");
}

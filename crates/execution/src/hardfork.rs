/// RSK hardfork configuration and mapping to revm SpecId.
///
/// RSK activates EVM features individually via RSKIPs rather than bundling
/// them into Ethereum-style hardforks. We map each RSK network upgrade to
/// the closest Ethereum SpecId that captures the same EVM semantics:
///
/// **The SpecId is an aside, not the rule.** Rootstock gates each opcode on its
/// own RSKIP, so the Ethereum fork label never decides what is available: the
/// column below records which gates fire, and `upgrade_to_spec_id` and
/// `rsk_instructions::install` are what actually bind.
///
/// This table previously credited BYZANTIUM with `STATICCALL` from genesis and
/// put the shift opcodes and `CREATE2` at `papyrus200`. Both were wrong, and
/// wrong in the direction a re-implementer would copy -- `STATICCALL` is
/// replaced by the invalid-opcode handler below `orchid` (RSKIP-91), and the
/// shifts and `CREATE2` arrive at `wasabi100` (RSKIP-120/125), which is also
/// where PETERSBURG begins.
///
/// | RSK Upgrade      | Height    | Closest SpecId    | Gates that fire here                 |
/// |------------------|-----------|-------------------|--------------------------------------|
/// | genesis–orchid   | 0–728999  | BYZANTIUM         | REVERT, RETURNDATASIZE. NO STATICCALL |
/// | orchid           | 729000    | BYZANTIUM         | STATICCALL (RSKIP-91), 7 operands until orchid060 |
/// | wasabi100        | 1591000   | PETERSBURG        | SHL/SHR/SAR (RSKIP-120), CREATE2 (RSKIP-125) |
/// | papyrus200       | 2392700   | PETERSBURG        | EXTCODEHASH (RSKIP-140), CHAINID/SELFBALANCE (RSKIP-152/151) |
/// | iris300          | 3614800   | PETERSBURG        | (RSK-specific fixes)                 |
/// | hop400           | 4598500   | PETERSBURG        | (RSK-specific fixes)                 |
/// | fingerroot500    | 5468000   | PETERSBURG        | (RSK-specific fixes)                 |
/// | arrowhead600     | 6223700   | ISTANBUL          | Calldata cost reduction (RSKIP400)   |
/// | lovell700        | 7338024   | SHANGHAI          | Initcode metering (RSKIP438), PUSH0  |
/// | reed800          | 8052200   | SHANGHAI          | (RSK-specific fixes)                 |
use revm::primitives::hardfork::SpecId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RskNetworkUpgrade {
    Genesis,
    Orchid,
    Wasabi100,
    /// rskj "twoToThree" (mainnet 2,018,000): RSKIP150 only.
    TwoToThree,
    Papyrus200,
    Iris300,
    Hop400,
    Fingerroot500,
    Arrowhead600,
    Arrowhead631,
    Lovell700,
    Reed800,
    /// Testnet-only on mainnet config (height -1 in rskj main.conf).
    Reed810,
    Vetiver900,
    /// rskj `cardamom1000`: RSKIP378, RSKIP455, RSKIP559, RSKIP643 and
    /// RSKIP692. Unscheduled on mainnet and testnet (`-1` in rskj's
    /// `main.conf` and `testnet.conf`), block 0 on its regtest.
    ///
    /// rskj reached this name by renaming: `tbd1000` held RSKIP559 while the
    /// fork was unnamed, and upstream now has no `tbd1000` at all.
    Cardamom1000,
}

pub const RSK_MAINNET_CHAIN_ID: u64 = 30;
pub const RSK_TESTNET_CHAIN_ID: u64 = 31;
/// rskj `Constants.REGTEST_CHAIN_ID`: its regtest's, and rustock's own.
pub const RSK_REGTEST_CHAIN_ID: u64 = 33;

/// Mainnet activation heights.
pub const MAINNET_ACTIVATIONS: &[(u64, RskNetworkUpgrade)] = &[
    (0, RskNetworkUpgrade::Genesis),
    (729_000, RskNetworkUpgrade::Orchid),
    (1_591_000, RskNetworkUpgrade::Wasabi100),
    (2_018_000, RskNetworkUpgrade::TwoToThree),
    (2_392_700, RskNetworkUpgrade::Papyrus200),
    (3_614_800, RskNetworkUpgrade::Iris300),
    (4_598_500, RskNetworkUpgrade::Hop400),
    (5_468_000, RskNetworkUpgrade::Fingerroot500),
    (6_223_700, RskNetworkUpgrade::Arrowhead600),
    (6_549_300, RskNetworkUpgrade::Arrowhead631),
    (7_338_024, RskNetworkUpgrade::Lovell700),
    (8_052_200, RskNetworkUpgrade::Reed800),
    // reed810 = -1 on mainnet (testnet-only); vetiver900 skips over it.
    (8_804_200, RskNetworkUpgrade::Vetiver900),
    (9_583_600, RskNetworkUpgrade::Cardamom1000),
];

/// Testnet activation heights.
///
/// Ground truth is rskj `rskj-core/src/main/resources/config/testnet.conf`
/// (rskj's release VETIVER-9.0.4). Testnet starts already on wasabi100:
/// bahamas, orchid, orchid060 and wasabi100 are all height 0 there, unlike
/// mainnet.
pub const TESTNET_ACTIVATIONS: &[(u64, RskNetworkUpgrade)] = &[
    (0, RskNetworkUpgrade::Genesis),
    (0, RskNetworkUpgrade::Orchid),
    (0, RskNetworkUpgrade::Wasabi100),
    (504_000, RskNetworkUpgrade::TwoToThree),
    (863_000, RskNetworkUpgrade::Papyrus200),
    (2_060_500, RskNetworkUpgrade::Iris300),
    (3_103_000, RskNetworkUpgrade::Hop400),
    (4_015_800, RskNetworkUpgrade::Fingerroot500),
    (4_927_100, RskNetworkUpgrade::Arrowhead600),
    // arrowhead631 = -1 on testnet (rskj testnet.conf)
    (6_110_487, RskNetworkUpgrade::Lovell700),
    (6_835_700, RskNetworkUpgrade::Reed800),
    (7_139_600, RskNetworkUpgrade::Reed810),
    (7_604_200, RskNetworkUpgrade::Vetiver900),
    (8_479_600, RskNetworkUpgrade::Cardamom1000),
];

/// A consensus rule rskj can schedule apart from the upgrade that carries it
/// (`blockchain.config.consensusRules`). Only the rules this ladder reads
/// by name are here; every other rule follows its upgrade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsensusRule {
    Rskip103,
    Rskip136,
    Rskip144,
    Rskip351,
    Rskip535,
    Rskip536,
}

impl ConsensusRule {
    /// The rule rskj calls `name` in `consensusRules`.
    pub fn from_rskj_name(name: &str) -> Option<Self> {
        Some(match name {
            "rskip103" => Self::Rskip103,
            "rskip136" => Self::Rskip136,
            "rskip144" => Self::Rskip144,
            "rskip351" => Self::Rskip351,
            "rskip535" => Self::Rskip535,
            "rskip536" => Self::Rskip536,
            _ => return None,
        })
    }
}

impl RskNetworkUpgrade {
    /// The upgrades of rskj's `hardforkActivationHeights` that are rungs of
    /// this ladder, in their order.
    /// `pub(crate)` so that fixtures build their ladders from the one list
    /// rather than a copy: a hardcoded copy silently keeps the newest rung on
    /// when a test asks for a chain that ends below it.
    pub(crate) const SCHEDULED: [Self; 14] = [
        Self::Orchid,
        Self::Wasabi100,
        Self::TwoToThree,
        Self::Papyrus200,
        Self::Iris300,
        Self::Hop400,
        Self::Fingerroot500,
        Self::Arrowhead600,
        Self::Arrowhead631,
        Self::Lovell700,
        Self::Reed800,
        Self::Reed810,
        Self::Vetiver900,
        Self::Cardamom1000,
    ];

    /// The upgrade rskj calls `name` in `hardforkActivationHeights`, for the
    /// upgrades this ladder models. `bahamas`, `afterBridgeSync`, `orchid060`,
    /// `hop401` and `tbd1000` are rskj names too, but not rungs here; see
    /// [`RskHardforkConfig::with_rskj_overrides`].
    pub fn from_rskj_name(name: &str) -> Option<Self> {
        Some(match name {
            "orchid" => Self::Orchid,
            "wasabi100" => Self::Wasabi100,
            "twoToThree" => Self::TwoToThree,
            "papyrus200" => Self::Papyrus200,
            "iris300" => Self::Iris300,
            "hop400" => Self::Hop400,
            "fingerroot500" => Self::Fingerroot500,
            "arrowhead600" => Self::Arrowhead600,
            "arrowhead631" => Self::Arrowhead631,
            "lovell700" => Self::Lovell700,
            "reed800" => Self::Reed800,
            "reed810" => Self::Reed810,
            "vetiver900" => Self::Vetiver900,
            "cardamom1000" => Self::Cardamom1000,
            _ => return None,
        })
    }

    /// rskj's name for the upgrade in `hardforkActivationHeights`.
    pub fn rskj_name(self) -> &'static str {
        match self {
            Self::Genesis => "genesis",
            Self::Orchid => "orchid",
            Self::Wasabi100 => "wasabi100",
            Self::TwoToThree => "twoToThree",
            Self::Papyrus200 => "papyrus200",
            Self::Iris300 => "iris300",
            Self::Hop400 => "hop400",
            Self::Fingerroot500 => "fingerroot500",
            Self::Arrowhead600 => "arrowhead600",
            Self::Arrowhead631 => "arrowhead631",
            Self::Lovell700 => "lovell700",
            Self::Reed800 => "reed800",
            Self::Reed810 => "reed810",
            Self::Vetiver900 => "vetiver900",
            Self::Cardamom1000 => "cardamom1000",
        }
    }

    /// Whether the ladder reads this upgrade's rules at the upgrade's own
    /// height, as rskj reads every rule, and not from the upgrade in force.
    /// The two upgrades a network leaves out are read so: reed810, which
    /// mainnet never schedules (RSKIP144, RSKIP351, RSKIP502, RSKIP529 and
    /// RSKIP536), and arrowhead631, which testnet never does (RSKIP434).
    fn is_read_at_its_own_height(self) -> bool {
        matches!(self, Self::Arrowhead631 | Self::Reed810)
    }
}

/// Configuration that determines which RSK features are active at a given block.
#[derive(Debug, Clone)]
pub struct RskHardforkConfig {
    activations: Vec<(u64, RskNetworkUpgrade)>,
    pub chain_id: u64,
    /// Rules scheduled apart from their upgrade (`consensusRules`). `None`
    /// is rskj's `-1`: never. Mainnet has RSKIP536 here, as `main.conf` has
    /// it, and rskj's regtest the three `regtest.conf` moves; the ladders
    /// without reed810 that have RSKIP536 all the same hold it here too.
    rule_overrides: Vec<(ConsensusRule, Option<u64>)>,
    /// rskj's `afterBridgeSync`, where `areBridgeTxsPaid` activates: before
    /// it, the federators' and authorizers' Bridge transactions cost nothing
    /// (`BridgeUtils.isFreeBridgeTx`). `None` is rskj's `-1`, as on rskj's
    /// regtest, where they stay free.
    after_bridge_sync: Option<u64>,
}

impl RskHardforkConfig {
    pub fn mainnet() -> Self {
        Self {
            activations: MAINNET_ACTIVATIONS.to_vec(),
            chain_id: RSK_MAINNET_CHAIN_ID,
            // main.conf's `consensusRules`: `rskip536 = 8804200`, a height of
            // its own where `reference.conf` has reed810.
            rule_overrides: vec![(ConsensusRule::Rskip536, Some(8_804_200))],
            after_bridge_sync: Self::after_bridge_sync_for(RSK_MAINNET_CHAIN_ID),
        }
    }

    pub fn testnet() -> Self {
        Self {
            activations: TESTNET_ACTIVATIONS.to_vec(),
            chain_id: RSK_TESTNET_CHAIN_ID,
            rule_overrides: Vec::new(),
            after_bridge_sync: Self::after_bridge_sync_for(RSK_TESTNET_CHAIN_ID),
        }
    }

    /// rustock's own regtest: every upgrade on the ladder from block 0, with
    /// RSKIP535 from block 1 and every Bridge transaction paid from block 0.
    /// It schedules neither reed810 nor arrowhead631, so its blocks run as
    /// one list and the union Bridge's methods stay closed; RSKIP536, which
    /// rskj has at reed810, it has from block 0 all the same. A chain started
    /// from an rskj genesis file is rskj's regtest, [`Self::rskj_regtest`].
    pub fn regtest() -> Self {
        Self {
            activations: Self::from_genesis_without(&[
                RskNetworkUpgrade::Arrowhead631,
                RskNetworkUpgrade::Reed810,
            ]),
            chain_id: RSK_REGTEST_CHAIN_ID,
            rule_overrides: vec![(ConsensusRule::Rskip536, Some(0))],
            after_bridge_sync: Self::after_bridge_sync_for(RSK_REGTEST_CHAIN_ID),
        }
    }

    /// rskj's regtest, as its `regtest.conf` schedules it: every upgrade on
    /// the ladder from block 0 but arrowhead631, which it never schedules;
    /// RSKIP144, RSKIP351 and RSKIP535 from block 1, so blocks run as their
    /// sublists from there; and `afterBridgeSync` never, so the federators'
    /// and authorizers' Bridge transactions stay free. A chain started from
    /// an rskj genesis file runs on it. `regtest.conf` schedules cardamom1000
    /// at block 0 too.
    pub fn rskj_regtest() -> Self {
        Self {
            activations: Self::from_genesis_without(&[RskNetworkUpgrade::Arrowhead631]),
            chain_id: RSK_REGTEST_CHAIN_ID,
            rule_overrides: vec![
                (ConsensusRule::Rskip144, Some(1)),
                (ConsensusRule::Rskip351, Some(1)),
                (ConsensusRule::Rskip535, Some(1)),
            ],
            after_bridge_sync: None,
        }
    }

    pub fn for_network(network_id: u64) -> Self {
        match network_id {
            30 => Self::mainnet(),
            31 => Self::testnet(),
            _ => Self::regtest(),
        }
    }

    /// Creates a config where all upgrades are active from genesis (useful for testing).
    ///
    /// Note what this does **not** turn on: RSKIP-144 and RSKIP-351 are
    /// gated on `reed810` being *scheduled*, and naming Vetiver900 alone
    /// does not schedule it -- see `has_rskip144`. A test that wants
    /// parallel sublists wants [`RskHardforkConfig::all_active_parallel`].
    ///
    /// Arrowhead631 is named for the same reason: testnet never schedules
    /// it, so RSKIP-434 asks whether it is scheduled, not whether a later
    /// upgrade is active. RSKIP536 is on without reed810, as on mainnet.
    pub fn all_active(chain_id: u64) -> Self {
        Self {
            activations: vec![
                (0, RskNetworkUpgrade::Arrowhead631),
                (0, RskNetworkUpgrade::Cardamom1000),
            ],
            chain_id,
            rule_overrides: vec![(ConsensusRule::Rskip536, Some(0))],
            after_bridge_sync: Self::after_bridge_sync_for(chain_id),
        }
    }

    /// `all_active`, and RSKIP-144 with it.
    ///
    /// Scheduling reed810 at zero is what mainnet does not do, so this is
    /// the shape of a chain that partitions its blocks: everything on, and
    /// the parallel sublists among it.
    pub fn all_active_parallel(chain_id: u64) -> Self {
        Self {
            activations: vec![
                (0, RskNetworkUpgrade::Reed810),
                (0, RskNetworkUpgrade::Vetiver900),
            ],
            chain_id,
            rule_overrides: Vec::new(),
            after_bridge_sync: Self::after_bridge_sync_for(chain_id),
        }
    }

    /// First block at which `upgrade` activates, if it activates on this network.
    ///
    /// `None` is rskj's activation height of `-1`: the upgrade is not
    /// scheduled here at all. The distinction matters for any upgrade a
    /// network skips, because an ordinal `active_upgrade() >= X` reads a
    /// *later* upgrade as implying `X` -- right for a chain that passed
    /// through `X`, wrong for one that never scheduled it. See
    /// `has_rskip144`.
    pub fn activation_height(&self, upgrade: RskNetworkUpgrade) -> Option<u64> {
        self.activations.iter().find(|(_, u)| *u == upgrade).map(|(h, _)| *h)
    }

    /// Every upgrade at block 0 but `unscheduled`, which stay at rskj's `-1`.
    fn from_genesis_without(unscheduled: &[RskNetworkUpgrade]) -> Vec<(u64, RskNetworkUpgrade)> {
        RskNetworkUpgrade::SCHEDULED
            .into_iter()
            .filter(|upgrade| !unscheduled.contains(upgrade))
            .map(|upgrade| (0, upgrade))
            .collect()
    }

    /// The first block `active_upgrade` is at `upgrade` or past it: the
    /// lowest height of that rung or a later one, or `None` where the
    /// ladder has none of them.
    fn in_force_from(&self, upgrade: RskNetworkUpgrade) -> Option<u64> {
        self.activations
            .iter()
            .filter(|(_, rung)| *rung >= upgrade)
            .map(|(height, _)| *height)
            .min()
    }

    /// The first block this ladder has `upgrade`'s rules in force, or `None`
    /// where it never has: the upgrade's own height for the two read that
    /// way ([`RskNetworkUpgrade::is_read_at_its_own_height`]), and for every
    /// other the lowest height of it or a later rung, as `active_upgrade`
    /// reads it.
    fn rules_in_force_from(&self, upgrade: RskNetworkUpgrade) -> Option<u64> {
        if upgrade.is_read_at_its_own_height() {
            self.activation_height(upgrade)
        } else {
            self.in_force_from(upgrade)
        }
    }

    /// RSKIP252 (fingerroot500): the first block whose transactions' gas
    /// prices are capped, or `u64::MAX` where none is. The block rule, the
    /// miner's selection and the pool's cap all read it.
    pub fn rskip252_height(&self) -> u64 {
        self.in_force_from(RskNetworkUpgrade::Fingerroot500)
            .unwrap_or(u64::MAX)
    }

    /// RSKIP110 (wasabi100): the first block whose fork detection data is
    /// checked, or `u64::MAX` where none is.
    pub fn rskip110_height(&self) -> u64 {
        self.in_force_from(RskNetworkUpgrade::Wasabi100)
            .unwrap_or(u64::MAX)
    }

    /// rskj `ActivationConfig.ForBlock.isActivating`: the upgrade activates
    /// exactly at this block.
    pub fn is_activating(&self, upgrade: RskNetworkUpgrade, block_number: u64) -> bool {
        self.activation_height(upgrade) == Some(block_number)
    }

    /// Returns the active RSK network upgrade at the given block height: the
    /// highest rung scheduled at or below it.
    ///
    /// The built-in tables are ordered by height and by rung alike, so this
    /// is the last rung reached. An overridden ladder can schedule a lower
    /// rung above a higher one (reed810 above vetiver900, say), and then the
    /// highest rung reached is still the one that names the rules in force.
    pub fn active_upgrade(&self, block_number: u64) -> RskNetworkUpgrade {
        self.activations
            .iter()
            .filter(|(height, _)| block_number >= *height)
            .map(|(_, upgrade)| *upgrade)
            .max()
            .unwrap_or(RskNetworkUpgrade::Genesis)
    }

    /// Schedule `upgrade` at `height`, or take it off the ladder with `None`.
    /// Activations stay ordered by height.
    ///
    /// Off the ladder is rskj's `-1` only for a rung with no later rung
    /// scheduled, and for reed810 and arrowhead631: every other rung's rules
    /// are read from the upgrade in force, so a later rung still turns them
    /// on. [`Self::with_rskj_overrides`], which takes rskj's own schedule,
    /// refuses what this would read otherwise than rskj.
    pub fn with_hardfork(mut self, upgrade: RskNetworkUpgrade, height: Option<u64>) -> Self {
        self.activations.retain(|(_, u)| *u != upgrade);
        if let Some(h) = height {
            self.activations.push((h, upgrade));
            self.activations.sort_by_key(|(h, _)| *h);
        }
        self
    }

    /// Schedule `rule` apart from its upgrade, at `height` or never
    /// (`None`), as rskj's `consensusRules` does.
    pub fn with_consensus_rule(mut self, rule: ConsensusRule, height: Option<u64>) -> Self {
        self.rule_overrides.retain(|(r, _)| *r != rule);
        self.rule_overrides.push((rule, height));
        self
    }

    fn rule_override(&self, rule: ConsensusRule) -> Option<Option<u64>> {
        self.rule_overrides.iter().find(|(r, _)| *r == rule).map(|(_, h)| *h)
    }

    /// A rung this ladder does not model as such but reads at one height
    /// per chain: rskj's `bahamas`, `orchid060` and `hop401`.
    fn fixed_rskj_height(&self, name: &str) -> Option<u64> {
        let (mainnet, testnet) = match name {
            "bahamas" => (3_397, 0),
            "orchid060" => (1_052_700, 0),
            "hop401" => (4_976_300, 3_362_200),
            _ => return None,
        };
        Some(match self.chain_id {
            RSK_MAINNET_CHAIN_ID => mainnet,
            RSK_TESTNET_CHAIN_ID => testnet,
            _ => 0,
        })
    }

    /// rskj's `afterBridgeSync` on the chain `chain_id` names: `main.conf`'s
    /// and `testnet.conf`'s heights, and block 0 elsewhere, as rustock's own
    /// regtest has it. rskj's regtest never reaches it
    /// ([`Self::rskj_regtest`]).
    fn after_bridge_sync_for(chain_id: u64) -> Option<u64> {
        Some(match chain_id {
            RSK_MAINNET_CHAIN_ID => 370_000,
            RSK_TESTNET_CHAIN_ID => 114_000,
            _ => 0,
        })
    }

    /// Apply rskj's `hardforkActivationHeights` and `consensusRules`, by
    /// rskj's names, with `None` for `-1`. For replaying blocks mined on a
    /// copy of a chain under rules it has not activated.
    ///
    /// What each name does here:
    ///
    /// - A rung of this ladder (`orchid` to `vetiver900`): scheduled at the
    ///   height, or removed. Refused where the ladder would then read some
    ///   upgrade's rules from another height than rskj does
    ///   ([`Self::reads_as_rskj_does`]): with an upgrade left out below a
    ///   scheduled one, or scheduled out of its order.
    /// - `afterBridgeSync`: where the federators' and authorizers' Bridge
    ///   transactions start to be paid, or never.
    /// - `bahamas`, `orchid060`, `hop401`: read at one fixed height per chain,
    ///   so they are accepted at that height and refused at any other.
    /// - `tbd1000`: nothing here reads it. It is rskj's upgrade for RSKIP559,
    ///   which no network schedules and this node doesn't implement. Accepted
    ///   and reported as such. Any other name is refused, as rskj's
    ///   `NetworkUpgrade.named` refuses it.
    /// - `rskip103`, `rskip136`, `rskip144`, `rskip351`, `rskip535` and
    ///   `rskip536`: scheduled apart from their upgrade.
    /// - `rskipUMM`: accepted at any height. Only a header's layout reads it,
    ///   from the chain's activation heights, which the caller moves.
    ///
    /// Returns the names that were accepted without effect, for the log.
    pub fn with_rskj_overrides(
        mut self,
        hardforks: &[(String, Option<u64>)],
        rules: &[(String, Option<u64>)],
    ) -> Result<(Self, Vec<String>), String> {
        let mut unmodelled = Vec::new();
        // Where rskj reads each upgrade's rules from: where this ladder has
        // them in force, until an override names another height.
        let mut rskj_heights = RskNetworkUpgrade::SCHEDULED
            .map(|upgrade| (upgrade, self.rules_in_force_from(upgrade)));
        for (name, height) in hardforks {
            if let Some(upgrade) = RskNetworkUpgrade::from_rskj_name(name) {
                self = self.with_hardfork(upgrade, *height);
                for named in rskj_heights.iter_mut().filter(|(rung, _)| *rung == upgrade) {
                    named.1 = *height;
                }
            } else if name == "afterBridgeSync" {
                self.after_bridge_sync = *height;
            } else if let Some(fixed) = self.fixed_rskj_height(name) {
                if *height != Some(fixed) {
                    return Err(format!(
                        "hardfork {name}: this node reads it at #{fixed} on this chain and \
                         cannot move it"
                    ));
                }
            } else if name == "tbd1000" {
                unmodelled.push(name.clone());
            } else {
                return Err(format!("hardfork {name}: not an rskj upgrade name"));
            }
        }
        self.reads_as_rskj_does(&rskj_heights)?;
        for (name, height) in rules {
            if let Some(rule) = ConsensusRule::from_rskj_name(name) {
                self = self.with_consensus_rule(rule, *height);
            } else if name == "rskipUMM" {
                // Nothing on the ladder reads it.
            } else {
                return Err(format!(
                    "consensus rule {name}: not one this node schedules on its own \
                     (rskip103, rskip136, rskip144, rskip351, rskip535, rskip536, rskipUMM)"
                ));
            }
        }
        Ok((self, unmodelled))
    }

    /// Whether this ladder has every upgrade's rules in force from the height
    /// rskj reads them at, which `rskj_heights` gives for each.
    ///
    /// rskj reads each rule at the height of its own upgrade
    /// (`ActivationConfig.isActive`): an upgrade at `-1` has its rules off for
    /// good, whatever is scheduled after it, and one scheduled above a later
    /// upgrade has them off until its own height. This ladder reads a rule
    /// from the upgrade in force (`active_upgrade() >= X`), and has it on from
    /// the later upgrade's height in both cases; and an upgrade scheduled
    /// below an earlier one brings the earlier one's rules down with it. The
    /// networks leave out only reed810 and arrowhead631, whose rules are read
    /// at their own heights here as well; rskj's own tests leave out others.
    /// A schedule this ladder would read otherwise than rskj is refused, not
    /// run.
    fn reads_as_rskj_does(
        &self,
        rskj_heights: &[(RskNetworkUpgrade, Option<u64>)],
    ) -> Result<(), String> {
        let from = |height: Option<u64>| match height {
            Some(height) => format!("from #{height}"),
            None => "never".to_string(),
        };
        for (upgrade, rskj) in rskj_heights {
            let here = self.rules_in_force_from(*upgrade);
            if here != *rskj {
                return Err(format!(
                    "hardfork overrides: rskj reads {name}'s rules {rskj}, and this node would \
                     read them {here}. It reads a rule from the upgrade in force, so no upgrade \
                     but reed810 and arrowhead631 can be left out below a scheduled one, or \
                     scheduled out of its order",
                    name = upgrade.rskj_name(),
                    rskj = from(*rskj),
                    here = from(here),
                ));
            }
        }
        Ok(())
    }

    /// Maps the RSK network upgrade to the closest revm SpecId.
    pub fn spec_id(&self, block_number: u64) -> SpecId {
        upgrade_to_spec_id(self.active_upgrade(block_number))
    }

    /// Whether the Unitrie state root is used in headers (RSKIP126, Wasabi100).
    /// Before this, headers contain a legacy Ethereum-style state root that
    /// doesn't match the Unitrie hash.
    pub fn has_unitrie_state_root(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Wasabi100
    }

    /// Whether CHAINID opcode is available (RSKIP152, activated at Papyrus200).
    pub fn has_chainid(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Papyrus200
    }

    /// Whether calldata cost is reduced from 68 to 16 (RSKIP400, Arrowhead600).
    pub fn has_reduced_calldata_cost(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// Whether the PUSH0 opcode (0x5f) is available (RSKIP398, Arrowhead600).
    /// rskj enables PUSH0 at arrowhead600, NOT at the Shanghai-equivalent
    /// lovell700; revm only bundles PUSH0 into SHANGHAI, so arrowhead600..
    /// lovell700 needs it installed explicitly (see rsk_instructions::install).
    pub fn has_push0(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// RSKIP91 (Orchid, mainnet #729,000): the STATICCALL opcode (0xfa).
    /// rskj's `VM.java` OP_STATICCALL throws `invalidOpCode` while RSKIP91 is
    /// inactive (`reference.conf`: `rskip91 = orchid`). rustock maps Genesis to
    /// `SpecId::BYZANTIUM`, where revm already has STATICCALL, so it must be
    /// disabled explicitly before Orchid.
    pub fn has_rskip91(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Orchid
    }

    /// Whether the BASEFEE opcode (0x48) is available (RSKIP412, Arrowhead600).
    /// rskj gates it on RSKIP412 (`reference.conf`: `rskip412 = arrowhead600`)
    /// and pushes `program.getMinimumGasPrice()` (`VM.doBASEFEE`). revm bundles
    /// BASEFEE into LONDON, and arrowhead600..lovell700 maps to ISTANBUL, so it
    /// must be installed explicitly (see `rsk_instructions::install`).
    pub fn has_basefee(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// Whether initcode metering is active (RSKIP438, Lovell700).
    pub fn has_initcode_metering(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP428 (Lovell700): the Bridge emits `pegout_transaction_created` for
    /// every settled release (BridgeSupport.processReleaseTransactionInfo).
    pub fn has_rskip428(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP445 (Lovell700): the MCOPY opcode (0x5e, EIP-5656). revm gates it on
    /// the CANCUN spec, but lovell700 maps to SHANGHAI, so it is installed
    /// explicitly (see `rsk_instructions::install`).
    pub fn has_rskip445(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP446 (Lovell700): transient storage TLOAD/TSTORE (0x5c/0x5d,
    /// EIP-1153). Same SHANGHAI-vs-CANCUN gap as MCOPY — installed explicitly.
    pub fn has_rskip446(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// Whether StoredBlock V2 format is active (RSKIP454, Lovell700).
    pub fn has_stored_block_v2(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP87: unlimited lock whitelist entries (Orchid, mainnet 729_000).
    pub fn has_rskip87(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Orchid
    }

    /// RSKIP88: invalid Bridge calldata throws instead of silently returning
    /// null (Orchid, mainnet 729_000).
    pub fn has_rskip88(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Orchid
    }

    /// RSKIP85 (orchid): REMASC holds back a reward, and a federator's share,
    /// that comes to less than the executing block's minimum gas price times
    /// its minimum payable gas. rskj reads it at the executing block
    /// (`Remasc.activations`).
    pub fn has_rskip85(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Orchid
    }

    /// RSKIP123: multikey federation members; disables the single-key "add"
    /// federation-change function (Wasabi100).
    pub fn has_rskip123(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Wasabi100
    }

    /// RSKIP125 (wasabi): a contract created by the CREATE/CREATE2 opcode has
    /// its nonce initialized to 1.
    pub fn has_rskip125(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Wasabi100
    }

    /// RSKIP140 (papyrus): the EXTCODEHASH opcode becomes available.
    pub fn has_rskip140(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Papyrus200
    }

    /// RSKIP150 (twoToThree, mainnet 2_018_000): a precompile's return value
    /// is written to the caller's memory bounded by the CALL's outSize.
    /// Before it, rskj `Program.memorySave` writes the FULL output at
    /// outOffs, silently (gas-free) extending the caller's memory.
    pub fn has_rskip150(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::TwoToThree
    }

    /// RSKIP90 (orchid): EXTCODESIZE of an active precompile reports 2^256-1
    /// (and EXTCODEHASH the empty-code hash post-RSKIP140).
    pub fn has_rskip90(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Orchid
    }

    /// RSKIP383: longer federation activation age (Fingerroot500).
    pub fn has_rskip383(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP146: release request queue stores RSK tx hash (Papyrus200, mainnet 2_392_700).
    pub fn has_rskip146(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Papyrus200
    }

    /// RSKIP176: use updateCollections tx hash as pegouts-waiting-for-signatures key (Iris300).
    pub fn has_rskip176(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP199: BTC main-chain height -> hash index in bridge storage (Iris300).
    pub fn has_rskip199(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP200: singular `receiveHeader` + `receiveHeaders` becomes
    /// federation-only (`receiveHeadersIsPublic` flips false) (Iris300).
    pub fn has_rskip200(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP134: per-hash processed-peg-in entries replace the single
    /// btcTxHashesAP map (Papyrus200).
    pub fn has_rskip134(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Papyrus200
    }

    /// RSKIP143: segwit/P2SH peg-in sender types become processable
    /// (Papyrus200).
    pub fn has_rskip143(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Papyrus200
    }

    /// RSKIP185: peg-out refund to sender on rejection (Iris300).
    pub fn has_rskip185(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP191: DUPN, SWAPN and TXINDEX, RSK's own opcodes, are removed
    /// (Iris300). Before it rskj's VM runs them (`VM.executeOpcode`).
    pub fn has_rskip191(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP197: a failing precompile CALL is handled (push 0, refund the
    /// surplus, continue) instead of propagating an exception that aborts the
    /// calling frame and burns all its gas (Iris300). Post-197 a failed
    /// precompile costs exactly its `getGasForData` requiredGas.
    pub fn has_rskip197(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP417 (Arrowhead600): the Bridge refuses a method reached by a kind
    /// of call it does not accept (`Bridge.validateCallMessageType`), and a
    /// method with nothing to return answers an empty array where it
    /// answered null (`Bridge.calculateVoidReturnValue`).
    pub fn has_rskip417(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// RSKIP219: updated minimum peg-in tx value (Iris300).
    pub fn has_rskip219(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP218 (iris300): REMASC pays the Core Developers Fund at its new
    /// address (`Remasc.getRskLabsAddress`), read at the executing block.
    pub fn has_rskip218(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP201: peg-out BTC transactions use version 2 (Iris300).
    pub fn has_rskip201(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP271: peg-out batching and nextPegoutHeight tracking (Hop400, mainnet 4_598_500).
    pub fn has_rskip271(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Hop400
    }

    /// RSKIP284: BTC address-with-version serialization uses a single version
    /// byte instead of `BigInteger.toByteArray()` (Hop400, mainnet 4_598_500).
    ///
    /// Testnet moves it: `testnet.conf` sets `rskip284 = 2581800`, 521,200
    /// blocks before testnet's hop400. Among other things it switches
    /// testnet's ERP redeem script off the hard-coded one
    /// (`NonStandardErpRedeemScriptBuilderFactory`).
    pub fn has_rskip284(&self, block_number: u64) -> bool {
        if self.chain_id == RSK_TESTNET_CHAIN_ID {
            return block_number >= 2_581_800;
        }
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Hop400
    }

    /// RSKIP293: flyover peg-ins also credit the retiring federation, and the
    /// per-UTXO minimum applies to flyover value validation (Hop400).
    pub fn has_rskip293(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Hop400
    }

    /// RSKIP294: the retiring/active federation spend wallet caps its UTXO set
    /// to `maxInputsPerPegoutTransaction` (mainnet 50), so funds migration and
    /// pegouts only ever see the first N UTXOs (Hop400, mainnet 4_598_500).
    pub fn has_rskip294(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Hop400
    }

    /// RSKIP353: committed federations become P2SH-ERP federations instead of
    /// non-standard ERP (mainnet hop401 = 4,976,300; testnet 3,362,200;
    /// regtest 0). rustock collapses hop401 into Hop400 in the upgrade ladder,
    /// so this consensus boundary needs an explicit per-chain height.
    pub fn has_rskip353(&self, block_number: u64) -> bool {
        let height = match self.chain_id {
            RSK_MAINNET_CHAIN_ID => 4_976_300,
            RSK_TESTNET_CHAIN_ID => 3_362_200,
            _ => 0,
        };
        block_number >= height
    }

    /// RSKIP357: the funds-migration window end takes its special-case value
    /// (mainnet 172,800 instead of 10,585). Activates at hop401 (same height as
    /// RSKIP353); the special case applies only while RSKIP357 is active and
    /// RSKIP374 is not (i.e. hop401 .. fingerroot500).
    pub fn has_rskip357(&self, block_number: u64) -> bool {
        let height = match self.chain_id {
            RSK_MAINNET_CHAIN_ID => 4_976_300,
            RSK_TESTNET_CHAIN_ID => 3_362_200,
            _ => 0,
        };
        block_number >= height
    }

    /// RSKIP374: ends the special-case funds-migration window, restoring the
    /// normal `fundsMigrationAgeSinceActivationEnd` (Fingerroot500).
    pub fn has_rskip374(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP385 (fingerroot500): `getEstimatedFeesForNextPegOutEvent` stops
    /// short-circuiting to zero when the peg-out queue is empty
    /// (`BridgeSupport.shouldReturnZeroEstimatedFees`).
    pub fn has_rskip385(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP305: committed federations become P2SH-P2WSH-ERP federations
    /// instead of P2SH-ERP (Reed800: mainnet 8,052,200; testnet 6,835,700;
    /// regtest 0).
    pub fn has_rskip305(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Reed800
    }

    /// RSKIP516 (Reed800): the secp256k1 addition and multiplication
    /// contracts, and a contract's input to a precompile cut to what the
    /// precompile reads (`Program.getInputLength`).
    pub fn has_rskip516(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Reed800
    }

    /// RSKIP375: pegouts-waiting-for-signatures keyed by the pegout creation
    /// RSK tx hash again (Fingerroot500).
    pub fn has_rskip375(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP453: internal creates with an unpayable code deposit (or
    /// over-max-size code) FAIL instead of deploying with empty code
    /// (Lovell700).
    pub fn has_rskip453(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP434: lifts the BTC chainwork-overflow header block (Arrowhead631).
    ///
    /// Whether arrowhead631 is scheduled, not an ordinal comparison: testnet
    /// never schedules it (`arrowhead631 = -1` in `testnet.conf`, and in
    /// `regtest.conf`), and its lovell700 outranks it, so `>= Arrowhead631`
    /// turned this on at testnet #6,110,487. Inert there so far, since the
    /// guard it lifts only applies to Bitcoin mainnet, but it is the trap
    /// `has_rskip144` describes.
    pub fn has_rskip434(&self, block_number: u64) -> bool {
        self.activation_height(RskNetworkUpgrade::Arrowhead631)
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP415: the `add_signature` event's `federatorRskAddress` topic is
    /// derived from the federation member's RSK public key instead of its BTC
    /// public key (Arrowhead600). rskj `BridgeEventLoggerImpl.getFederatorRskPublicKey`.
    pub fn has_rskip415(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// RSKIP170: pegin_btc event replaces lock_btc (Iris300).
    pub fn has_rskip170(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP186: on a federation handover, persist
    /// `nextFederationCreationBlockHeight` and `lastRetiredFederationP2SHScript`
    /// (Iris300). Enables the funds-migration / active-federation-block-height
    /// bookkeeping read on later blocks.
    pub fn has_rskip186(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP181: peg-in rejection events rejected_pegin / unrefundable_pegin
    /// (Iris300).
    pub fn has_rskip181(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP171: a CALL that opens no new frame resets the caller's
    /// returnDataBuffer (canonical EIP-211), instead of preserving the prior
    /// call's output as pre-iris rskj did (Iris300). Only rskj's call paths
    /// run that clean-up (`Program.cleanReturnDataBuffer`): a creation that
    /// runs no init code leaves the buffer as it was at every height.
    pub fn has_rskip171(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP169: EXTCODEHASH of a contract whose code key holds nothing
    /// answers `keccak256("")` (rskj `getCodeHashStandard`), where before it
    /// answered 0 (`getCodeHashNonStandard`) (Iris300).
    pub fn has_rskip169(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP174: a top-level contract creation carries over the balance an
    /// address already held, instead of destroying it (Iris300).
    ///
    /// rskj `TransactionExecutor.create`:
    ///
    /// ```java
    /// cacheTrack.createAccount(newContractAddress,
    ///     activations.isActive(RSKIP174) && cacheTrack.isExist(newContractAddress));
    /// ```
    ///
    /// `createAccount(addr, false)` writes a fresh `AccountState` over
    /// whatever was there, so before this activation a deployment onto a
    /// pre-funded address silently burns the funds.
    pub fn has_rskip174(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Iris300
    }

    /// RSKIP326: add_signature is only logged when a signature is actually
    /// applied (Fingerroot500).
    pub fn has_rskip326(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP377: on a federation handover the retiring federation's
    /// `lastRetiredFederationP2SHScript` is stored as its members' P2SH script —
    /// for an ERP federation this is the *default* (standard multisig branch)
    /// P2SH, not the full ERP P2SH (Fingerroot500). See
    /// `FederationSupportImpl.getFederationMembersP2SHScript`.
    pub fn has_rskip377(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Fingerroot500
    }

    /// RSKIP379 (Arrowhead600): the peg-in evaluation moves to
    /// `PegUtils.evaluatePegin`. Among other changes it INVERTS the empty
    /// fed-output edge case of `allUTXOsToFedAreAboveMinimumPeginValue`: an empty
    /// set is explicitly NOT all-above-minimum (`if (fedUtxos.isEmpty()) return
    /// false;`), so it is rejected as INVALID_AMOUNT — the opposite of the
    /// pre-379 legacy `!isAnyUTXOAmountBelowMinimum` (vacuously true on empty).
    pub fn has_rskip379(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// RSKIP376 (Arrowhead600): segwit-compatible (P2SH-P2WSH) federations. As a
    /// side effect it also drops the `buildMigrationTransaction` version override:
    /// once RSKIP201 set the default release-tx version to 2, only migration txs
    /// were forced back to version 1; from RSKIP376 on they stay version 2 like
    /// every other pegout (ReleaseTransactionBuilder.buildMigrationTransaction).
    pub fn has_rskip376(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Arrowhead600
    }

    /// RSKIP427: the RSKIP185 peg-out event amounts (release_request_received,
    /// release_request_rejected) switch from satoshis to full wei (Lovell700).
    pub fn has_rskip427(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP419 (Lovell700): the Sign Validation Protocol (SVP) for federation
    /// changes. `commitFederation` no longer rotates the active/retiring
    /// federations immediately; it stores a *proposed* federation that must
    /// prove it can sign (an on-chain SVP fund tx + spend tx) within
    /// `validationPeriodDurationInBlocks`. Only after the spend tx is registered
    /// is the proposed federation promoted (`commitProposedFederation`).
    pub fn has_rskip419(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP460 (Lovell700): the Bridge reads a Bitcoin output's script bytes
    /// as they are when it looks for a coinbase's witness commitment. Before
    /// it, it parsed each script first, and one bitcoinj can't parse threw.
    pub fn has_rskip460(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP459: mark rejected non-refundable peg-ins as processed (Lovell700).
    /// Disabled again by RSKIP551 at Vetiver900.
    pub fn has_rskip459(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Lovell700
    }

    /// RSKIP103 (orchid060 — mainnet 1_052_700, testnet/regtest genesis):
    /// STATICCALL takes no value. Before it rskj's `VM.calculateCallValue`
    /// takes one off the stack for every call but DELEGATECALL
    /// (`rsk_instructions::rsk_static_call_with_value`). orchid060 carries no
    /// other rule, and isn't a rung of this ladder.
    pub fn has_rskip103(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip103) {
            return height.is_some_and(|h| block_number >= h);
        }
        self.fixed_rskj_height("orchid060")
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP136 (bahamas — mainnet 3_397, testnet/regtest genesis): correct
    /// gas accounting for direct precompile calls. Before it, rskj checked
    /// the tx gas limit against the precompile cost alone and recorded
    /// gasUsed = precompileCost + intrinsicCost, which can EXCEED the limit.
    pub fn has_rskip136(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip136) {
            return height.is_some_and(|h| block_number >= h);
        }
        let height = match self.chain_id {
            RSK_MAINNET_CHAIN_ID => 3_397,
            _ => 0,
        };
        block_number >= height
    }

    /// RSKIP124: header-count-based cost for `receiveHeaders`, and the
    /// start of the only window in which that method is public
    /// (Wasabi100).
    ///
    /// **This flag alone does not make `receiveHeaders` public.** rskj
    /// computes `receiveHeadersIsPublic() = RSKIP124 && !RSKIP200`, so
    /// the public window is Wasabi100 up to Iris300 and no further:
    /// RSKIP200 introduced the singular, permissionless
    /// `receiveHeader` and closed the plural one again, back to
    /// `activeAndRetiringFederationOnly`. On any chain past Iris300 —
    /// which is every live network — `receiveHeaders` is federation
    /// members only.
    ///
    /// Reading this comment without that second half is an easy
    /// mistake and has been made: it reads as "anyone may relay a
    /// batch of headers", which is true only of a window that closed
    /// in 2021. `bridge/mod.rs` has the gate; [`Self::has_rskip200`]
    /// has the other half of the formula.
    pub fn has_rskip124(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Wasabi100
    }

    /// RSKIP132: recalculated receiveHeaders cost (Wasabi100; testnet
    /// overrides the height to 43_550 in testnet.conf consensusRules).
    pub fn has_rskip132(&self, block_number: u64) -> bool {
        if self.chain_id == RSK_TESTNET_CHAIN_ID {
            return block_number >= 43_550;
        }
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Wasabi100
    }

    /// areBridgeTxsPaid (rskj `reference.conf`: `afterBridgeSync`; mainnet
    /// 370,000, testnet 114,000, never on rskj's regtest). Before it, the
    /// federators' and authorizers' transactions to the Bridge execute for
    /// free with zero gas (`BridgeUtils.isFreeBridgeTx`).
    pub fn has_are_bridge_txs_paid(&self, block_number: u64) -> bool {
        self.after_bridge_sync.is_some_and(|h| block_number >= h)
    }

    /// RSKIP144: parallel transaction execution, and the
    /// `txExecutionSublistsEdges` header field that carries the sublist
    /// boundaries.
    ///
    /// **Not an ordinal comparison**, unlike most of its neighbours. rskj
    /// maps `rskip144` to `reed810` (`reference.conf`), and `reed810` is
    /// `-1` in `main.conf` against `7_139_600` in `testnet.conf`. Mainnet
    /// never schedules it, and `main.conf`'s `consensusRules` overrides only
    /// `rskip536` -- so no later mainnet upgrade turns this on.
    ///
    /// `active_upgrade() >= Reed810` would: mainnet's table jumps Reed800 to
    /// Vetiver900, which outranks Reed810, so this would have gone true at
    /// mainnet #8,804,200 -- a height the chain passed months ago. It was
    /// inert only because nothing read this predicate yet and mainnet headers
    /// carry no sublist edges. The first thing to depend on it would have
    /// forked the node.
    ///
    /// A `consensusRules` entry moves it off reed810, as rskj's
    /// `regtest.conf` does (`rskip144 = 1`).
    pub fn has_rskip144(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip144) {
            return height.is_some_and(|h| block_number >= h);
        }
        self.activation_height(RskNetworkUpgrade::Reed810)
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP351: the compressed ("mini") block header, where the logs-bloom
    /// slot carries `RLP([version, extension_hash])` instead of the bloom.
    ///
    /// Same gate as RSKIP144, and not an ordinal comparison for the same
    /// reason. rskj's `ValidTxExecutionSublistsEdgesRule` requires *both*
    /// before it validates anything, so they are kept as two predicates even
    /// though they coincide.
    pub fn has_rskip351(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip351) {
            return height.is_some_and(|h| block_number >= h);
        }
        self.activation_height(RskNetworkUpgrade::Reed810)
            .is_some_and(|h| block_number >= h)
    }

    /// Whether a block runs as its sublists: rskj's
    /// `areActive(RSKIP351, RSKIP144)`, which picks
    /// `BlockExecutor.executeParallel` over `executeInternal`.
    ///
    /// Everything the sublists bring turns on with this, not with RSKIP-144
    /// alone: the fees postponed to the REMASC transaction, each sublist's
    /// own gas limit, the edges rule, the collision check, and receipts
    /// whose gas restarts at each sublist. The two predicates coincide on
    /// every network rskj ships; they part only where a `consensusRules`
    /// override moves rskip351 off reed810, and rskj then executes the
    /// block as one list, edges or not.
    pub fn runs_sublists(&self, block_number: u64) -> bool {
        self.has_rskip144(block_number) && self.has_rskip351(block_number)
    }

    /// RSKIP502: the union bridge's seven Bridge methods (reed810).
    ///
    /// Not an ordinal comparison, for `has_rskip144`'s reason: mainnet
    /// never schedules reed810, and nothing in `main.conf` moves this rule,
    /// so rskj keeps the methods off there for good. `>= Reed810` had them
    /// on from mainnet #8,804,200, where vetiver900 outranks reed810: a
    /// call that rskj fails as an unknown method, rustock executed.
    pub fn has_rskip502(&self, block_number: u64) -> bool {
        self.activation_height(RskNetworkUpgrade::Reed810)
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP529: the union bridge's super and base events, six more Bridge
    /// methods on RSKIP502's schedule (reed810, never on mainnet).
    pub fn has_rskip529(&self, block_number: u64) -> bool {
        self.activation_height(RskNetworkUpgrade::Reed810)
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP535: the `baseEvent` header-extension field, which makes the
    /// header version 2.
    ///
    /// Each network schedules it on its own, apart from any upgrade:
    /// `reference.conf` has `rskip535 = -1`, `testnet.conf` sets `7604200`
    /// (the vetiver900 height, "To be activated in testnet only") and
    /// `regtest.conf` sets `1`. Mainnet does not set it, so it never
    /// activates there -- vetiver900 does not imply it.
    pub fn has_rskip535(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip535) {
            return height.is_some_and(|h| block_number >= h);
        }
        match self.chain_id {
            RSK_MAINNET_CHAIN_ID => false,
            RSK_TESTNET_CHAIN_ID => block_number >= 7_604_200,
            _ => block_number >= 1,
        }
    }

    /// RSKIP536: additional BlockHeader precompile methods. Maps to reed810 in
    /// reference.conf; mainnet gives it a height of its own, vetiver900's
    /// (8_804_200), in main.conf's consensusRules.
    ///
    /// Not an ordinal comparison, for `has_rskip144`'s reason. `>= Reed810`
    /// is right on both networks as they are, since mainnet jumps from
    /// Reed800 to Vetiver900 at that height, and wrong once either upgrade
    /// moves: rskj keeps mainnet's rule at its own height when vetiver900
    /// moves, and testnet's at reed810 wherever that goes.
    pub fn has_rskip536(&self, block_number: u64) -> bool {
        if let Some(height) = self.rule_override(ConsensusRule::Rskip536) {
            return height.is_some_and(|h| block_number >= h);
        }
        self.activation_height(RskNetworkUpgrade::Reed810)
            .is_some_and(|h| block_number >= h)
    }

    /// RSKIP540: min pegout value as extra pegout in fee estimation;
    /// enables getEstimatedFeesForPegOutAmount (Vetiver900).
    pub fn has_rskip540(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Vetiver900
    }

    /// RSKIP544: EIP-3541, reject new contract code starting with 0xEF (Vetiver900).
    pub fn has_rskip544(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Vetiver900
    }

    /// RSKIP551: disables RSKIP459 (Vetiver900).
    pub fn has_rskip551(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Vetiver900
    }

    /// RSKIP552: Blake2F data handling improvements (Vetiver900).
    pub fn has_rskip552(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Vetiver900
    }

    /// RSKIP692: a failing direct call to a precompile is an exceptional halt
    /// (Cardamom1000).
    ///
    /// Before it, such a call reports **success**: rskj's receipt is status 1
    /// and keeps the log the precompile wrote before it failed
    /// (`FailingPrecompileDirectCallTest.assertLogRecordedOnlyBeforeActivation`).
    /// From it, the status is 0, the gas limit is consumed before refunds, and
    /// the state the precompile changed and the logs it wrote are discarded.
    ///
    /// Only the direct-call path: a precompile a contract called is RSKIP197's
    /// business and does not change.
    pub fn has_rskip692(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Cardamom1000
    }

    /// RSKIP378: a release transaction the Bridge builds is refused when its
    /// estimated virtual size is over 90,000 vbytes, and every release is
    /// sized by the one segwit estimator (Cardamom1000).
    pub fn has_rskip378(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Cardamom1000
    }

    /// RSKIP455: a migration may take 150 inputs rather than 50, pays the new
    /// federation in up to 50 outputs of 20 BTC rather than one of everything,
    /// and the retiring federation is only forgotten once a migration round
    /// builds nothing left to move (Cardamom1000).
    pub fn has_rskip455(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Cardamom1000
    }

    /// RSKIP643: the Bridge records the outputs a release pays back to a live
    /// federation under the release's own txid, `registerPegoutTransaction`
    /// credits them from a proof of the hash alone, every credited UTXO keeps
    /// the Bitcoin height that confirmed it, and a spend wallet holds a
    /// coinbase output to its maturity (Cardamom1000).
    pub fn has_rskip643(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Cardamom1000
    }

    /// RSKIP559: the peg-out promoted by `updateCollections` is the eligible
    /// one whose serialized Bitcoin transaction is lexicographically smallest,
    /// rather than the first in Java `HashSet` iteration order
    /// (Cardamom1000).
    pub fn has_rskip559(&self, block_number: u64) -> bool {
        self.active_upgrade(block_number) >= RskNetworkUpgrade::Cardamom1000
    }
}

fn upgrade_to_spec_id(upgrade: RskNetworkUpgrade) -> SpecId {
    match upgrade {
        RskNetworkUpgrade::Genesis
        | RskNetworkUpgrade::Orchid => SpecId::BYZANTIUM,

        // Wasabi enables the Constantinople shift opcodes (RSKIP120) and
        // CREATE2 (RSKIP125), but NOT EXTCODEHASH (RSKIP140, papyrus).
        // PETERSBURG is the closest spec (Constantinople minus EIP-1283 SSTORE
        // gas, which RSK never adopted); EXTCODEHASH is gated off separately
        // until papyrus in rsk_instructions::install.
        RskNetworkUpgrade::Wasabi100
        | RskNetworkUpgrade::TwoToThree
        | RskNetworkUpgrade::Papyrus200
        | RskNetworkUpgrade::Iris300
        | RskNetworkUpgrade::Hop400
        | RskNetworkUpgrade::Fingerroot500 => SpecId::PETERSBURG,

        // Arrowhead600 maps to ISTANBUL for the ONE Istanbul change RSK adopted —
        // RSKIP400 (EIP-2028: non-zero calldata 68→16), which revm's intrinsic
        // gas (`calculate_initial_tx_gas_for_tx`) keys off the SpecId. RSK did NOT
        // adopt the rest of Istanbul's EVM gas repricings: its `GasCost` constants
        // are fork-independent, so SLOAD stays 200 (EIP-1884 would be 800), BALANCE
        // 400 (700), EXTCODEHASH 400 (700), and SSTORE keeps Petersburg metering
        // (no EIP-2200 net metering / reentrancy sentry). Those four are pinned
        // back to their rskj values in `rsk_instructions::install` so only the
        // calldata reduction survives the ISTANBUL mapping.
        RskNetworkUpgrade::Arrowhead600
        | RskNetworkUpgrade::Arrowhead631 => SpecId::ISTANBUL,

        RskNetworkUpgrade::Lovell700
        | RskNetworkUpgrade::Reed800
        | RskNetworkUpgrade::Reed810
        // Cardamom carries no EVM spec change of its own: RSKIP378, 455, 559
        // and 643 are Bridge rules, and RSKIP692 changes how a failing direct
        // call to a precompile is settled, not which opcodes exist.
        | RskNetworkUpgrade::Vetiver900
        | RskNetworkUpgrade::Cardamom1000 => SpecId::SHANGHAI,
    }
}

#[cfg(test)]
mod fee_settlement_tests {
    use super::*;

    /// Postponing the gas fee to the REMASC transaction needs
    /// RSKIP-144, and RSKIP-144 is unscheduled on mainnet. So every mainnet
    /// block credits the fee inside the transaction that paid it, as it
    /// always has, and this change cannot reach the chain this node follows.
    #[test]
    fn mainnet_never_postpones_the_fee() {
        let cfg = RskHardforkConfig::mainnet();
        for block in [0u64, 1, 2_392_700, 7_338_024, 9_000_000, u64::MAX] {
            assert!(
                !cfg.has_rskip144(block),
                "RSKIP-144 must stay unscheduled on mainnet (block {block})"
            );
        }
    }

    /// Testnet does postpone, from reed810 and not before.
    #[test]
    fn testnet_postpones_from_reed810() {
        let cfg = RskHardforkConfig::testnet();
        assert!(!cfg.has_rskip144(7_139_599));
        assert!(cfg.has_rskip144(7_139_600));
        assert!(cfg.has_rskip144(8_000_000));
    }

    /// The trap this nearly fell into. Mainnet's table jumps Reed800 to
    /// Vetiver900, and Vetiver900 outranks Reed810, so an ordinal
    /// `active_upgrade() >= Reed810` reads as "RSKIP-144 is on" from
    /// #8,804,200 -- a height mainnet passed months ago. rskj never turns it
    /// on there: `reed810 = -1` in `main.conf`, whose `consensusRules`
    /// override only `rskip536`.
    #[test]
    fn a_later_mainnet_upgrade_does_not_imply_an_unscheduled_one() {
        let cfg = RskHardforkConfig::mainnet();
        let vetiver900 = cfg
            .activation_height(RskNetworkUpgrade::Vetiver900)
            .expect("mainnet schedules vetiver900");
        assert_eq!(
            cfg.activation_height(RskNetworkUpgrade::Reed810),
            None,
            "mainnet must never schedule reed810"
        );
        assert!(
            cfg.active_upgrade(vetiver900) >= RskNetworkUpgrade::Reed810,
            "the ordinal comparison does read as active -- which is the trap"
        );
        assert!(!cfg.has_rskip144(vetiver900), "and the predicate must not");
        assert!(!cfg.has_rskip351(vetiver900));
    }

    /// RSKIP536 keeps the ordinal comparison on purpose: mainnet overrides it
    /// to the vetiver900 height, so there it really is active from then.
    #[test]
    fn rskip536_is_the_one_mainnet_does_schedule() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip536(8_804_199));
        assert!(cfg.has_rskip536(8_804_200));
    }
}

#[cfg(test)]
mod tests {

    /// Audit finding FRCR-674.
    ///
    /// rskj gates STATICCALL (0xfa) on RSKIP91 — `VM.java` OP_STATICCALL
    /// throws `invalidOpCode` while it is inactive, and `reference.conf` sets
    /// `rskip91 = orchid` (mainnet #729,000). rustock maps Genesis to
    /// `SpecId::BYZANTIUM`, where revm already provides STATICCALL, so before
    /// this gate rustock executed the opcode for the first 729,000 blocks,
    /// where rskj aborts the frame and consumes all its gas.
    #[test]
    fn test_staticcall_gated_on_orchid_rskip91() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip91(0));
        assert!(!cfg.has_rskip91(728_999));
        assert!(cfg.has_rskip91(729_000));
        assert!(cfg.has_rskip91(9_000_000));

        // rskj testnet.conf: orchid = 0, so STATICCALL is live from genesis.
        let testnet = RskHardforkConfig::testnet();
        assert!(testnet.has_rskip91(0));
    }

    /// rskj `rskj-core/src/main/resources/config/testnet.conf` (VETIVER-9.0.4),
    /// transcribed as a block. rustock's testnet ladder had drifted: wasabi100
    /// was 863,000 (rskj: 0 — that number is rskj's *papyrus200*), papyrus200
    /// was 1,580,000 (a value that appears nowhere in rskj), twoToThree was
    /// folded into wasabi, and lovell700/reed800 were both wrong. Mainnet was
    /// and is exact; this pins both so neither can drift again.
    #[test]
    fn activation_heights_match_rskj_config() {
        let m = RskHardforkConfig::mainnet();
        // rskj config/main.conf
        for (height, upgrade) in [
            (729_000u64, RskNetworkUpgrade::Orchid),
            (1_591_000, RskNetworkUpgrade::Wasabi100),
            (2_018_000, RskNetworkUpgrade::TwoToThree),
            (2_392_700, RskNetworkUpgrade::Papyrus200),
            (3_614_800, RskNetworkUpgrade::Iris300),
            (4_598_500, RskNetworkUpgrade::Hop400),
            (5_468_000, RskNetworkUpgrade::Fingerroot500),
            (6_223_700, RskNetworkUpgrade::Arrowhead600),
            (6_549_300, RskNetworkUpgrade::Arrowhead631),
            (7_338_024, RskNetworkUpgrade::Lovell700),
            (8_052_200, RskNetworkUpgrade::Reed800),
            (8_804_200, RskNetworkUpgrade::Vetiver900),
            (9_583_600, RskNetworkUpgrade::Cardamom1000),
        ] {
            assert!(
                m.active_upgrade(height) >= upgrade,
                "mainnet {upgrade:?} must be active at {height}"
            );
            assert!(
                m.active_upgrade(height - 1) < upgrade,
                "mainnet {upgrade:?} must NOT be active at {}",
                height - 1
            );
        }

        let t = RskHardforkConfig::testnet();
        // rskj config/testnet.conf. bahamas/orchid/orchid060/wasabi100 = 0.
        assert!(t.active_upgrade(0) >= RskNetworkUpgrade::Wasabi100);
        for (height, upgrade) in [
            (504_000u64, RskNetworkUpgrade::TwoToThree),
            (863_000, RskNetworkUpgrade::Papyrus200),
            (2_060_500, RskNetworkUpgrade::Iris300),
            (3_103_000, RskNetworkUpgrade::Hop400),
            (4_015_800, RskNetworkUpgrade::Fingerroot500),
            (4_927_100, RskNetworkUpgrade::Arrowhead600),
            (6_110_487, RskNetworkUpgrade::Lovell700),
            (6_835_700, RskNetworkUpgrade::Reed800),
            (7_139_600, RskNetworkUpgrade::Reed810),
            (7_604_200, RskNetworkUpgrade::Vetiver900),
            (8_479_600, RskNetworkUpgrade::Cardamom1000),
        ] {
            assert!(
                t.active_upgrade(height) >= upgrade,
                "testnet {upgrade:?} must be active at {height}"
            );
            assert!(
                t.active_upgrade(height - 1) < upgrade,
                "testnet {upgrade:?} must NOT be active at {}",
                height - 1
            );
        }
        // arrowhead631 = -1 on testnet: the ladder must never report it.
        assert!(t.active_upgrade(u64::MAX) >= RskNetworkUpgrade::Cardamom1000);
    }
    use super::*;

    #[test]
    fn test_mainnet_genesis_is_byzantium() {
        let cfg = RskHardforkConfig::mainnet();
        assert_eq!(cfg.spec_id(0), SpecId::BYZANTIUM);
        assert_eq!(cfg.spec_id(728_999), SpecId::BYZANTIUM);
    }

    #[test]
    fn test_mainnet_rskip150_at_two_to_three() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip150(2_017_999));
        assert!(cfg.has_rskip150(2_018_000));
        // twoToThree keeps the PETERSBURG spec and wasabi features.
        assert_eq!(cfg.spec_id(2_018_000), SpecId::PETERSBURG);
        assert!(cfg.has_rskip125(2_018_000));
        // ...but not papyrus features.
        assert!(!cfg.has_rskip140(2_018_000));
        assert!(cfg.has_rskip150(2_392_700));
    }

    #[test]
    fn test_mainnet_papyrus_is_petersburg() {
        let cfg = RskHardforkConfig::mainnet();
        assert_eq!(cfg.spec_id(2_392_700), SpecId::PETERSBURG);
        assert!(!cfg.has_chainid(2_392_699));
        assert!(cfg.has_chainid(2_392_700));
    }

    #[test]
    fn test_mainnet_arrowhead_is_istanbul() {
        let cfg = RskHardforkConfig::mainnet();
        assert_eq!(cfg.spec_id(6_223_700), SpecId::ISTANBUL);
        assert!(cfg.has_reduced_calldata_cost(6_223_700));
        assert!(!cfg.has_reduced_calldata_cost(6_223_699));
    }

    #[test]
    fn test_mainnet_push0_activates_at_arrowhead600() {
        // RSKIP398: rskj enables PUSH0 at arrowhead600, NOT at lovell700.
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_push0(6_223_699));
        assert!(cfg.has_push0(6_223_700));
        assert!(cfg.has_push0(7_338_024)); // still on at lovell700+
    }

    #[test]
    fn test_mainnet_lovell_is_shanghai() {
        let cfg = RskHardforkConfig::mainnet();
        assert_eq!(cfg.spec_id(7_338_024), SpecId::SHANGHAI);
        assert!(cfg.has_initcode_metering(7_338_024));
    }

    #[test]
    fn test_all_active() {
        let cfg = RskHardforkConfig::all_active(33);
        assert_eq!(cfg.spec_id(0), SpecId::SHANGHAI);
        assert!(cfg.has_chainid(0));
        assert!(cfg.has_reduced_calldata_cost(0));
        assert!(cfg.has_initcode_metering(0));
        assert_eq!(cfg.chain_id, 33);
    }

    #[test]
    fn test_upgrade_ordering() {
        assert!(RskNetworkUpgrade::Genesis < RskNetworkUpgrade::Orchid);
        assert!(RskNetworkUpgrade::Orchid < RskNetworkUpgrade::Papyrus200);
        assert!(RskNetworkUpgrade::Papyrus200 < RskNetworkUpgrade::Arrowhead600);
        assert!(RskNetworkUpgrade::Arrowhead600 < RskNetworkUpgrade::Lovell700);
        assert!(RskNetworkUpgrade::Lovell700 < RskNetworkUpgrade::Reed800);
    }

    // -----------------------------------------------------------------------
    // RSKIP activation tests — ported from rskj activation height tables
    // -----------------------------------------------------------------------

    /// RSKIP87 (unlimited whitelist) activates at Orchid (mainnet 729_000).
    #[test]
    fn test_rskip87_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip87(728_999));
        assert!(cfg.has_rskip87(729_000));
    }

    /// RSKIP146 (queue with tx hash) activates at Papyrus200 (mainnet 2_392_700).
    #[test]
    fn test_rskip146_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip146(2_392_699));
        assert!(cfg.has_rskip146(2_392_700));
    }

    /// RSKIP271 (peg-out batching) activates at Hop400 (mainnet 4_598_500).
    #[test]
    fn test_rskip271_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip271(4_598_499));
        assert!(cfg.has_rskip271(4_598_500));
    }

    /// RSKIP376 activates at Arrowhead600 (mainnet 6_223_700). Migration txs
    /// switch from version 1 to version 2 at that boundary (the
    /// buildMigrationTransaction version override is dropped). First mainnet
    /// migration after the boundary: #7,069,808 (groundtruth txids d2ca62b5… and
    /// 7befa0dd… are version 2).
    #[test]
    fn test_rskip376_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip376(6_223_699));
        assert!(cfg.has_rskip376(6_223_700));
        assert!(cfg.has_rskip376(7_069_808));
    }

    /// RSKIP445 (MCOPY) and RSKIP446 (TLOAD/TSTORE) activate at Lovell700
    /// (mainnet 7_338_024). First mainnet use: #7,338,135 (a TSTORE in tx[11]).
    #[test]
    fn test_rskip445_rskip446_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip445(7_338_023));
        assert!(cfg.has_rskip445(7_338_024));
        assert!(!cfg.has_rskip446(7_338_023));
        assert!(cfg.has_rskip446(7_338_024));
    }

    /// RSKIP185 and RSKIP176 activate at Iris300 (mainnet 3_614_800).
    #[test]
    fn test_rskip185_rskip176_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip185(3_614_799));
        assert!(cfg.has_rskip185(3_614_800));
        assert!(!cfg.has_rskip176(3_614_799));
        assert!(cfg.has_rskip176(3_614_800));
    }

    /// All RSKIPs active with all_active config.
    #[test]
    fn test_all_rskips_active() {
        let cfg = RskHardforkConfig::all_active(33);
        assert!(cfg.has_rskip87(0));
        assert!(cfg.has_rskip146(0));
        assert!(cfg.has_rskip176(0));
        assert!(cfg.has_rskip185(0));
        assert!(cfg.has_rskip219(0));
        assert!(cfg.has_rskip271(0));
        assert!(cfg.has_rskip536(0));
        assert!(cfg.has_rskip540(0));
        assert!(cfg.has_rskip544(0));
        assert!(cfg.has_rskip551(0));
        assert!(cfg.has_rskip552(0));
    }

    /// Vetiver900 activates at mainnet 8_804_200 (rskj main.conf), skipping
    /// reed810 which is -1 on mainnet.
    #[test]
    fn test_vetiver900_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert_eq!(cfg.active_upgrade(8_804_199), RskNetworkUpgrade::Reed800);
        assert_eq!(cfg.active_upgrade(8_804_200), RskNetworkUpgrade::Vetiver900);
        for has in [
            RskHardforkConfig::has_rskip540,
            RskHardforkConfig::has_rskip544,
            RskHardforkConfig::has_rskip551,
            RskHardforkConfig::has_rskip552,
        ] {
            assert!(!has(&cfg, 8_804_199));
            assert!(has(&cfg, 8_804_200));
        }
        // rskip536 is overridden to the vetiver900 height on mainnet
        // (main.conf consensusRules: rskip536 = 8804200).
        assert!(!cfg.has_rskip536(8_804_199));
        assert!(cfg.has_rskip536(8_804_200));
    }

    /// Testnet: reed810 at 7_139_600, vetiver900 at 7_604_200 (rskj testnet.conf).
    #[test]
    fn test_vetiver900_testnet() {
        let cfg = RskHardforkConfig::testnet();
        assert_eq!(cfg.active_upgrade(7_139_599), RskNetworkUpgrade::Reed800);
        assert_eq!(cfg.active_upgrade(7_139_600), RskNetworkUpgrade::Reed810);
        assert_eq!(cfg.active_upgrade(7_604_200), RskNetworkUpgrade::Vetiver900);
        // rskip536 maps to reed810 on testnet (reference.conf).
        assert!(!cfg.has_rskip536(7_139_599));
        assert!(cfg.has_rskip536(7_139_600));
        // vetiver900-mapped rskips activate later.
        assert!(!cfg.has_rskip544(7_604_199));
        assert!(cfg.has_rskip544(7_604_200));
    }

    /// RSKIP357 (hop401 #4,976,300) / RSKIP374 (fingerroot500 #5,468,000) gate
    /// the special-case funds-migration window end on mainnet. Regression for
    /// #5,009,384: a retiring-federation migration spanning this window must use
    /// the extended end (172,800), not the normal 10,585.
    #[test]
    fn test_special_case_funds_migration_window_mainnet() {
        let cfg = RskHardforkConfig::mainnet();
        assert!(!cfg.has_rskip357(4_976_299));
        assert!(cfg.has_rskip357(4_976_300));
        assert!(!cfg.has_rskip374(5_467_999));
        assert!(cfg.has_rskip374(5_468_000));
        // The special case applies exactly on [hop401, fingerroot500).
        let special = |n: u64| cfg.has_rskip357(n) && !cfg.has_rskip374(n);
        assert!(!special(4_976_299));
        assert!(special(4_976_300));
        assert!(special(5_009_384)); // the divergent block
        assert!(special(5_467_999));
        assert!(!special(5_468_000));
    }
}

#[cfg(test)]
mod override_tests {
    use super::*;

    fn h(name: &str, height: i64) -> (String, Option<u64>) {
        (name.to_string(), u64::try_from(height).ok())
    }

    /// The schedule perf-lab's mainnet seed runs under: mainnet's heights,
    /// plus reed810, tbd1000, rskip351 and rskip535 at #9,002,504 and
    /// rskip536 at #8,804,200.
    fn seed_ladder() -> (RskHardforkConfig, Vec<String>) {
        let hardforks = [
            h("bahamas", 3397), h("afterBridgeSync", 370_000), h("orchid", 729_000),
            h("orchid060", 1_052_700), h("wasabi100", 1_591_000), h("twoToThree", 2_018_000),
            h("papyrus200", 2_392_700), h("iris300", 3_614_800), h("hop400", 4_598_500),
            h("hop401", 4_976_300), h("fingerroot500", 5_468_000),
            h("arrowhead600", 6_223_700), h("arrowhead631", 6_549_300),
            h("lovell700", 7_338_024), h("reed800", 8_052_200), h("reed810", 9_002_504),
            h("vetiver900", 8_804_200), h("tbd1000", 9_002_504),
        ];
        let rules = [
            h("rskipUMM", 2_392_700), h("rskip351", 9_002_504),
            h("rskip535", 9_002_504), h("rskip536", 8_804_200),
        ];
        RskHardforkConfig::mainnet().with_rskj_overrides(&hardforks, &rules).unwrap()
    }

    #[test]
    fn the_seed_schedule_turns_reed810_on_above_vetiver900() {
        let (cfg, unmodelled) = seed_ladder();
        assert_eq!(unmodelled, vec!["tbd1000".to_string()]);
        assert_eq!(cfg.activation_height(RskNetworkUpgrade::Reed810), Some(9_002_504));
        assert!(!cfg.has_rskip144(9_002_503));
        assert!(cfg.has_rskip144(9_002_504));
        assert!(cfg.has_rskip351(9_003_580));
        assert!(!cfg.has_rskip535(9_002_503), "rskip535 moved off vetiver900");
        assert!(cfg.has_rskip535(9_002_504));
        assert!(cfg.has_rskip536(8_804_200));
        assert!(cfg.is_activating(RskNetworkUpgrade::Reed810, 9_002_504));
        // A lower rung scheduled above a higher one does not demote the chain.
        assert_eq!(cfg.active_upgrade(9_003_580), RskNetworkUpgrade::Vetiver900);
        assert_eq!(cfg.spec_id(9_003_580), SpecId::SHANGHAI);
        assert!(cfg.has_rskip544(9_003_580));
        // Everything below the seed's fork point is mainnet's.
        let main = RskHardforkConfig::mainnet();
        for n in [0, 729_000, 2_392_700, 6_549_300, 8_804_200, 9_002_503] {
            assert_eq!(cfg.active_upgrade(n), main.active_upgrade(n), "at #{n}");
            assert_eq!(cfg.has_rskip536(n), main.has_rskip536(n), "rskip536 at #{n}");
        }
    }

    #[test]
    fn mainnet_without_overrides_is_unchanged() {
        let cfg = RskHardforkConfig::mainnet();
        // main.conf's one rule of its own.
        assert_eq!(
            cfg.rule_overrides,
            vec![(ConsensusRule::Rskip536, Some(8_804_200))]
        );
        assert_eq!(cfg.activation_height(RskNetworkUpgrade::Reed810), None);
        assert!(!cfg.has_rskip144(9_003_580));
        assert!(!cfg.has_rskip351(9_003_580));
        // main.conf never sets rskip535 and reference.conf has it at -1.
        assert!(!cfg.has_rskip535(8_804_200));
        assert!(!cfg.has_rskip535(9_003_580));
        assert!(cfg.has_rskip536(8_804_200));
        assert_eq!(cfg.active_upgrade(8_804_200), RskNetworkUpgrade::Vetiver900);
        assert_eq!(cfg.active_upgrade(8_804_199), RskNetworkUpgrade::Reed800);
        assert_eq!(cfg.active_upgrade(0), RskNetworkUpgrade::Genesis);
        let testnet = RskHardforkConfig::testnet();
        assert_eq!(testnet.active_upgrade(0), RskNetworkUpgrade::Wasabi100);
        assert_eq!(testnet.active_upgrade(7_139_600), RskNetworkUpgrade::Reed810);
    }

    #[test]
    fn a_fixed_rung_is_accepted_only_where_this_node_reads_it() {
        let ok = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("hop401", 4_976_300)], &[]);
        assert!(ok.is_ok());
        let moved = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("hop401", 5_000_000)], &[]);
        assert!(moved.is_err());
        // Only a header's layout reads RSKIPUMM, from the chain's heights:
        // the ladder takes it at any height and changes nothing.
        let (umm, unmodelled) = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[], &[h("rskipUMM", 1)])
            .unwrap();
        assert_eq!(umm.activations, RskHardforkConfig::mainnet().activations);
        assert_eq!(
            (umm.rule_overrides, unmodelled),
            (
                RskHardforkConfig::mainnet().rule_overrides,
                Vec::<String>::new()
            )
        );
        let unknown = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("quartz", 1)], &[]);
        assert!(unknown.is_err());
        let rule = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[], &[h("rskip97", 1)]);
        assert!(rule.is_err());
    }

    #[test]
    fn minus_one_takes_a_rung_off_the_ladder() {
        let (cfg, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[h("reed810", -1)], &[h("rskip535", -1)])
            .unwrap();
        assert_eq!(cfg.activation_height(RskNetworkUpgrade::Reed810), None);
        assert!(!cfg.has_rskip144(8_000_000));
        assert!(!cfg.has_rskip535(8_000_000));
        assert_eq!(cfg.active_upgrade(7_604_200), RskNetworkUpgrade::Vetiver900);
    }

    /// rskj reads each rule at its own upgrade's height, so an upgrade at -1
    /// has its rules off for good whatever comes after it; this ladder reads
    /// a rule from the upgrade in force and would have them on. rskj's own
    /// tests leave out lovell700, iris300 and arrowhead600 that way (RSKIP438,
    /// RSKIP445 and RSKIP446; RSKIP174; RSKIP203). No network does, and the
    /// schedule is refused.
    #[test]
    fn an_upgrade_left_out_below_a_scheduled_one_is_refused() {
        for name in ["lovell700", "iris300", "arrowhead600", "orchid", "reed800"] {
            for base in [
                RskHardforkConfig::rskj_regtest(),
                RskHardforkConfig::regtest(),
                RskHardforkConfig::mainnet(),
                RskHardforkConfig::testnet(),
            ] {
                let refused = base.with_rskj_overrides(&[h(name, -1)], &[]).unwrap_err();
                let never = format!("rskj reads {name}'s rules never");
                assert!(refused.contains(&never), "{refused}");
            }
        }
        // With every later upgrade left out too, the ladder ends below it, and
        // reads as rskj's does: lovell700's rules are off and arrowhead600's on.
        let last_four = [
            h("lovell700", -1),
            h("reed800", -1),
            h("reed810", -1),
            h("vetiver900", -1),
            // cardamom1000 is the last rung, so it has to come out with them:
            // left at 0 under upgrades that are off, it is itself out of order.
            h("cardamom1000", -1),
        ];
        let (ends, _) = RskHardforkConfig::rskj_regtest()
            .with_rskj_overrides(&last_four, &[])
            .unwrap();
        assert_eq!(ends.active_upgrade(u64::MAX), RskNetworkUpgrade::Arrowhead600);
        assert!(!ends.has_initcode_metering(u64::MAX) && !ends.has_rskip445(u64::MAX));
        assert!(ends.has_push0(0));
        // A later upgrade put back over the ones left out would turn theirs on,
        // though no override names them.
        let refused = ends.with_rskj_overrides(&[h("vetiver900", 0)], &[]).unwrap_err();
        assert!(refused.contains("rskj reads lovell700's rules never"), "{refused}");
        // reed810 and arrowhead631 are read at their own heights, as on the
        // networks that leave them out, so each may be left out anywhere.
        let (testnet, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[h("reed810", -1)], &[])
            .unwrap();
        assert!(!testnet.has_rskip144(u64::MAX) && testnet.has_rskip540(7_604_200));
        let (mainnet, _) = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("arrowhead631", -1)], &[])
            .unwrap();
        assert!(!mainnet.has_rskip434(u64::MAX) && mainnet.has_rskip445(7_338_024));
    }

    /// The same for an upgrade moved out of its order: above a later one its
    /// rules would be read as in force from the later one's height, and below
    /// an earlier one it would bring that one's rules down with it.
    #[test]
    fn an_upgrade_scheduled_out_of_its_order_is_refused() {
        let mainnet = RskHardforkConfig::mainnet;
        // lovell700 above reed800 (#8,052,200).
        assert!(mainnet().with_rskj_overrides(&[h("lovell700", 8_500_000)], &[]).is_err());
        // fingerroot500 below hop400 (#4,598,500).
        assert!(mainnet().with_rskj_overrides(&[h("fingerroot500", 4_000_000)], &[]).is_err());
        // reed810 below every upgrade mainnet has above #100.
        assert!(mainnet().with_rskj_overrides(&[h("reed810", 100)], &[]).is_err());
        // reed810 above vetiver900 is read at its own height, as rskj reads it.
        assert!(mainnet().with_rskj_overrides(&[h("reed810", 9_002_504)], &[]).is_ok());
        // An upgrade moved within its order, and two moved together, are taken.
        assert!(mainnet().with_rskj_overrides(&[h("fingerroot500", 6_000_000)], &[]).is_ok());
        assert!(mainnet()
            .with_rskj_overrides(&[h("lovell700", 8_500_000), h("reed800", 8_600_000)], &[])
            .is_ok());
        // At one height with its neighbours, as on a regtest, nothing is out of order.
        assert!(RskHardforkConfig::rskj_regtest()
            .with_rskj_overrides(&[h("vetiver900", 0), h("orchid", 0)], &[])
            .is_ok());
    }

    /// rskj's `regtest.conf` has every upgrade but arrowhead631 at block 0,
    /// and rustock's own regtest every one but that and reed810. Moving the
    /// last ones leaves the earlier ones' rules where they were.
    #[test]
    fn a_regtest_keeps_its_earlier_upgrades_when_its_last_ones_move() {
        for regtest in [
            RskHardforkConfig::rskj_regtest(),
            RskHardforkConfig::regtest(),
        ] {
            let (moved, _) = regtest
                .with_rskj_overrides(
                    // cardamom1000 moves with them: it is above vetiver900 on
                    // the ladder, so leaving it at 0 would schedule it under an
                    // upgrade that is not in force yet.
                    &[h("reed810", 10), h("vetiver900", 20), h("cardamom1000", 30)],
                    &[],
                )
                .unwrap();
            assert_eq!(moved.active_upgrade(0), RskNetworkUpgrade::Reed800);
            assert!(moved.has_rskip88(0) && moved.has_rskip197(9) && moved.has_rskip516(0));
            assert_eq!(moved.active_upgrade(10), RskNetworkUpgrade::Reed810);
            assert!(!moved.has_rskip540(19) && moved.has_rskip540(20));
        }
    }

    /// `reference.conf` has RSKIP305 at reed800, so it moves with reed800.
    #[test]
    fn rskip305_moves_with_reed800() {
        let (moved, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[h("reed800", 7_000_000)], &[])
            .unwrap();
        assert!(!moved.has_rskip305(6_999_999) && moved.has_rskip305(7_000_000));
        assert!(!moved.has_rskip516(6_999_999) && moved.has_rskip516(7_000_000));
    }

    /// RSKIP536 is at reed810 (`reference.conf`) unless the chain gives it a
    /// height of its own, as `main.conf` does: #8,804,200, which stays where
    /// it is when vetiver900 moves.
    #[test]
    fn rskip536_follows_reed810_or_the_chains_own_height() {
        let (mainnet, _) = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("vetiver900", 9_000_000)], &[])
            .unwrap();
        assert!(!mainnet.has_rskip536(8_804_199) && mainnet.has_rskip536(8_804_200));
        let (later, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[h("reed810", 8_000_000)], &[])
            .unwrap();
        assert!(!later.has_rskip536(7_999_999) && later.has_rskip536(8_000_000));
        let (never, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[h("reed810", -1)], &[])
            .unwrap();
        assert!(!never.has_rskip536(u64::MAX));
        // rustock's own regtest and the all-active ladders keep it from block 0.
        assert!(RskHardforkConfig::regtest().has_rskip536(0));
        assert!(RskHardforkConfig::all_active(30).has_rskip536(0));
        assert!(RskHardforkConfig::all_active_parallel(33).has_rskip536(0));
    }

    /// rskj picks `executeParallel` by RSKIP-351 and RSKIP-144 together.
    /// Moving rskip351 alone runs testnet's RSKIP-144 blocks as one list.
    #[test]
    fn a_block_runs_as_its_sublists_only_under_both_rules() {
        let testnet = RskHardforkConfig::testnet();
        assert!(!testnet.runs_sublists(7_139_599));
        assert!(testnet.runs_sublists(7_139_600));
        assert!(!RskHardforkConfig::mainnet().runs_sublists(9_003_580));
        let (moved, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[], &[h("rskip351", -1)])
            .unwrap();
        assert!(moved.has_rskip144(8_000_000));
        assert!(!moved.runs_sublists(8_000_000));
        // rskip144 moves apart from reed810 too, as rskj's regtest has it.
        let (moved, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[], &[h("rskip144", 7_500_000)])
            .unwrap();
        assert!(moved.has_rskip351(7_139_600) && !moved.has_rskip144(7_499_999));
        assert!(!moved.runs_sublists(7_499_999));
        assert!(moved.runs_sublists(7_500_000));
        let (off, _) = RskHardforkConfig::testnet()
            .with_rskj_overrides(&[], &[h("rskip144", -1)])
            .unwrap();
        assert!(!off.has_rskip144(8_000_000) && !off.runs_sublists(8_000_000));
    }

    /// `afterBridgeSync` is a height this ladder reads and moves, as rskj's
    /// `hardforkActivationHeights` sets it; at `-1` the free senders' Bridge
    /// calls stay free for good, as on rskj's regtest. `tbd1000` is taken
    /// and changes nothing: it isn't a rung. `cardamom1000`, the name rskj
    /// gave it after its latest release, is refused, as that release refuses
    /// it.
    #[test]
    fn after_bridge_sync_moves_and_cardamom1000_is_a_rung() {
        let mainnet = RskHardforkConfig::mainnet();
        assert!(!mainnet.has_are_bridge_txs_paid(369_999));
        assert!(mainnet.has_are_bridge_txs_paid(370_000));
        let (never, _) = RskHardforkConfig::mainnet()
            .with_rskj_overrides(&[h("afterBridgeSync", -1)], &[])
            .unwrap();
        assert!(!never.has_are_bridge_txs_paid(u64::MAX));
        let (paid, _) = RskHardforkConfig::rskj_regtest()
            .with_rskj_overrides(&[h("afterBridgeSync", 5)], &[])
            .unwrap();
        assert!(!paid.has_are_bridge_txs_paid(4) && paid.has_are_bridge_txs_paid(5));

        let (named, unmodelled) = RskHardforkConfig::rskj_regtest()
            .with_rskj_overrides(&[h("tbd1000", 0)], &[])
            .unwrap();
        assert_eq!(unmodelled, ["tbd1000"]);
        assert_eq!(
            named.activations,
            RskHardforkConfig::rskj_regtest().activations
        );
        // cardamom1000 is a rung now: rskj renamed tbd1000 to it and hung
        // RSKIP378, 455, 559, 643 and 692 on it. Its regtest schedules it at
        // 0, which is where rskj_regtest already has it, so naming that height
        // changes nothing and is accepted rather than refused.
        let (taken, unnamed) = RskHardforkConfig::rskj_regtest()
            .with_rskj_overrides(&[h("cardamom1000", 0)], &[])
            .unwrap();
        assert!(unnamed.is_empty(), "cardamom1000 is modelled, not merely taken");
        assert_eq!(
            taken.active_upgrade(0),
            RskNetworkUpgrade::Cardamom1000,
            "rskj's regtest has it from block 0"
        );
        // Scheduled on both public networks: main.conf has cardamom1000 at
        // 9,583,600 and testnet.conf at 8,479,600.
        assert_eq!(
            RskHardforkConfig::mainnet().activation_height(RskNetworkUpgrade::Cardamom1000),
            Some(9_583_600)
        );
        assert_eq!(
            RskHardforkConfig::testnet().activation_height(RskNetworkUpgrade::Cardamom1000),
            Some(8_479_600)
        );
        assert_ne!(
            RskHardforkConfig::mainnet().active_upgrade(9_583_599),
            RskNetworkUpgrade::Cardamom1000
        );
        assert_eq!(
            RskHardforkConfig::mainnet().active_upgrade(9_583_600),
            RskNetworkUpgrade::Cardamom1000
        );
    }
}

/// Every rule this config answers for by predicate, against the height rskj
/// activates it at on each network: `reference.conf` maps a rule to an
/// upgrade (or a number), and `config/main.conf` and `config/testnet.conf`
/// give the upgrades' heights and the `consensusRules` that move a rule off
/// its upgrade.
///
/// `activation_heights_match_rskj_config` pins the upgrades. This pins the
/// rules, which is where the two part: a network can move a rule off its
/// upgrade (testnet's rskip132, rskip284 and rskip535, mainnet's rskip536),
/// and an upgrade a network never schedules (mainnet's reed810, testnet's
/// arrowhead631) is outranked there by the ones after it, so an ordinal
/// `active_upgrade() >= X` turns its rules on where rskj never does.
#[cfg(test)]
mod rskj_schedule_tests {
    use super::*;

    type Predicate = fn(&RskHardforkConfig, u64) -> bool;

    /// (rule, predicate, mainnet, testnet), from the config files of rskj's
    /// release VETIVER-9.0.4.
    /// `None` is rskj's `-1`: never.
    #[rustfmt::skip]
    const SCHEDULE: &[(&str, Predicate, Option<u64>, Option<u64>)] = &[
        ("areBridgeTxsPaid", RskHardforkConfig::has_are_bridge_txs_paid, Some(370_000), Some(114_000)),
        ("rskip87", RskHardforkConfig::has_rskip87, Some(729_000), Some(0)),
        ("rskip88", RskHardforkConfig::has_rskip88, Some(729_000), Some(0)),
        ("rskip90", RskHardforkConfig::has_rskip90, Some(729_000), Some(0)),
        ("rskip91", RskHardforkConfig::has_rskip91, Some(729_000), Some(0)),
        ("rskip103", RskHardforkConfig::has_rskip103, Some(1_052_700), Some(0)),
        ("rskip123", RskHardforkConfig::has_rskip123, Some(1_591_000), Some(0)),
        ("rskip124", RskHardforkConfig::has_rskip124, Some(1_591_000), Some(0)),
        ("rskip125", RskHardforkConfig::has_rskip125, Some(1_591_000), Some(0)),
        ("rskip126", RskHardforkConfig::has_unitrie_state_root, Some(1_591_000), Some(0)),
        ("rskip132", RskHardforkConfig::has_rskip132, Some(1_591_000), Some(43_550)),
        ("rskip134", RskHardforkConfig::has_rskip134, Some(2_392_700), Some(863_000)),
        ("rskip136", RskHardforkConfig::has_rskip136, Some(3_397), Some(0)),
        ("rskip140", RskHardforkConfig::has_rskip140, Some(2_392_700), Some(863_000)),
        ("rskip143", RskHardforkConfig::has_rskip143, Some(2_392_700), Some(863_000)),
        ("rskip144", RskHardforkConfig::has_rskip144, None, Some(7_139_600)),
        ("rskip146", RskHardforkConfig::has_rskip146, Some(2_392_700), Some(863_000)),
        ("rskip150", RskHardforkConfig::has_rskip150, Some(2_018_000), Some(504_000)),
        ("rskip152", RskHardforkConfig::has_chainid, Some(2_392_700), Some(863_000)),
        ("rskip169", RskHardforkConfig::has_rskip169, Some(3_614_800), Some(2_060_500)),
        ("rskip170", RskHardforkConfig::has_rskip170, Some(3_614_800), Some(2_060_500)),
        ("rskip171", RskHardforkConfig::has_rskip171, Some(3_614_800), Some(2_060_500)),
        ("rskip174", RskHardforkConfig::has_rskip174, Some(3_614_800), Some(2_060_500)),
        ("rskip176", RskHardforkConfig::has_rskip176, Some(3_614_800), Some(2_060_500)),
        ("rskip181", RskHardforkConfig::has_rskip181, Some(3_614_800), Some(2_060_500)),
        ("rskip185", RskHardforkConfig::has_rskip185, Some(3_614_800), Some(2_060_500)),
        ("rskip186", RskHardforkConfig::has_rskip186, Some(3_614_800), Some(2_060_500)),
        ("rskip197", RskHardforkConfig::has_rskip197, Some(3_614_800), Some(2_060_500)),
        ("rskip199", RskHardforkConfig::has_rskip199, Some(3_614_800), Some(2_060_500)),
        ("rskip200", RskHardforkConfig::has_rskip200, Some(3_614_800), Some(2_060_500)),
        ("rskip201", RskHardforkConfig::has_rskip201, Some(3_614_800), Some(2_060_500)),
        ("rskip219", RskHardforkConfig::has_rskip219, Some(3_614_800), Some(2_060_500)),
        ("rskip271", RskHardforkConfig::has_rskip271, Some(4_598_500), Some(3_103_000)),
        ("rskip284", RskHardforkConfig::has_rskip284, Some(4_598_500), Some(2_581_800)),
        ("rskip293", RskHardforkConfig::has_rskip293, Some(4_598_500), Some(3_103_000)),
        ("rskip294", RskHardforkConfig::has_rskip294, Some(4_598_500), Some(3_103_000)),
        ("rskip305", RskHardforkConfig::has_rskip305, Some(8_052_200), Some(6_835_700)),
        ("rskip326", RskHardforkConfig::has_rskip326, Some(5_468_000), Some(4_015_800)),
        ("rskip351", RskHardforkConfig::has_rskip351, None, Some(7_139_600)),
        ("rskip353", RskHardforkConfig::has_rskip353, Some(4_976_300), Some(3_362_200)),
        ("rskip357", RskHardforkConfig::has_rskip357, Some(4_976_300), Some(3_362_200)),
        ("rskip374", RskHardforkConfig::has_rskip374, Some(5_468_000), Some(4_015_800)),
        ("rskip375", RskHardforkConfig::has_rskip375, Some(5_468_000), Some(4_015_800)),
        ("rskip376", RskHardforkConfig::has_rskip376, Some(6_223_700), Some(4_927_100)),
        ("rskip377", RskHardforkConfig::has_rskip377, Some(5_468_000), Some(4_015_800)),
        ("rskip379", RskHardforkConfig::has_rskip379, Some(6_223_700), Some(4_927_100)),
        ("rskip383", RskHardforkConfig::has_rskip383, Some(5_468_000), Some(4_015_800)),
        ("rskip385", RskHardforkConfig::has_rskip385, Some(5_468_000), Some(4_015_800)),
        ("rskip398", RskHardforkConfig::has_push0, Some(6_223_700), Some(4_927_100)),
        ("rskip400", RskHardforkConfig::has_reduced_calldata_cost, Some(6_223_700), Some(4_927_100)),
        ("rskip412", RskHardforkConfig::has_basefee, Some(6_223_700), Some(4_927_100)),
        ("rskip415", RskHardforkConfig::has_rskip415, Some(6_223_700), Some(4_927_100)),
        ("rskip419", RskHardforkConfig::has_rskip419, Some(7_338_024), Some(6_110_487)),
        ("rskip427", RskHardforkConfig::has_rskip427, Some(7_338_024), Some(6_110_487)),
        ("rskip428", RskHardforkConfig::has_rskip428, Some(7_338_024), Some(6_110_487)),
        ("rskip434", RskHardforkConfig::has_rskip434, Some(6_549_300), None),
        ("rskip438", RskHardforkConfig::has_initcode_metering, Some(7_338_024), Some(6_110_487)),
        ("rskip445", RskHardforkConfig::has_rskip445, Some(7_338_024), Some(6_110_487)),
        ("rskip446", RskHardforkConfig::has_rskip446, Some(7_338_024), Some(6_110_487)),
        ("rskip453", RskHardforkConfig::has_rskip453, Some(7_338_024), Some(6_110_487)),
        ("rskip454", RskHardforkConfig::has_stored_block_v2, Some(7_338_024), Some(6_110_487)),
        ("rskip459", RskHardforkConfig::has_rskip459, Some(7_338_024), Some(6_110_487)),
        ("rskip502", RskHardforkConfig::has_rskip502, None, Some(7_139_600)),
        ("rskip529", RskHardforkConfig::has_rskip529, None, Some(7_139_600)),
        ("rskip535", RskHardforkConfig::has_rskip535, None, Some(7_604_200)),
        ("rskip536", RskHardforkConfig::has_rskip536, Some(8_804_200), Some(7_139_600)),
        ("rskip540", RskHardforkConfig::has_rskip540, Some(8_804_200), Some(7_604_200)),
        ("rskip544", RskHardforkConfig::has_rskip544, Some(8_804_200), Some(7_604_200)),
        ("rskip551", RskHardforkConfig::has_rskip551, Some(8_804_200), Some(7_604_200)),
        ("rskip552", RskHardforkConfig::has_rskip552, Some(8_804_200), Some(7_604_200)),
    ];

    /// Far past every height either network schedules anything at.
    const LATER: u64 = 50_000_000;

    /// Where a rule rskj never turns on could wrongly be on: every height
    /// either network schedules an upgrade or moves a rule to, and later.
    fn probes() -> Vec<u64> {
        let mut at: Vec<u64> = MAINNET_ACTIVATIONS
            .iter()
            .chain(TESTNET_ACTIVATIONS)
            .map(|(h, _)| *h)
            .collect();
        at.extend([43_550, 2_581_800, 7_604_200, 8_804_200, LATER]);
        at
    }

    fn check(cfg: &RskHardforkConfig, active: Predicate, rskj: Option<u64>) -> Result<(), String> {
        match rskj {
            Some(h) => {
                if h > 0 && active(cfg, h - 1) {
                    return Err(format!("already on at #{}", h - 1));
                }
                if !active(cfg, h) {
                    return Err(format!("off at #{h}"));
                }
                if !active(cfg, LATER) {
                    return Err(format!("off again by #{LATER}"));
                }
            }
            None => {
                if let Some(at) = probes().into_iter().find(|&n| active(cfg, n)) {
                    return Err(format!("on at #{at}"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn every_rule_activates_where_rskjs_config_puts_it() {
        let mainnet = RskHardforkConfig::mainnet();
        let testnet = RskHardforkConfig::testnet();
        let mut wrong = Vec::new();
        for &(rule, active, on_mainnet, on_testnet) in SCHEDULE {
            for (network, cfg, rskj) in [
                ("mainnet", &mainnet, on_mainnet),
                ("testnet", &testnet, on_testnet),
            ] {
                if let Err(e) = check(cfg, active, rskj) {
                    wrong.push(format!("{network} {rule}: {e}; rskj: {rskj:?}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "rules off rskj's schedule:\n{}",
            wrong.join("\n")
        );
    }

    /// Where rskj's `regtest.conf` puts each rule: every upgrade at block 0
    /// but `afterBridgeSync` and arrowhead631, which it leaves at `-1`, and
    /// its `consensusRules` put RSKIP144, RSKIP351 and RSKIP535 at block 1.
    /// `reference.conf` maps every rule here to an upgrade, but RSKIP535,
    /// which regtest moves.
    fn on_rskj_regtest(rule: &str) -> Option<u64> {
        match rule {
            "areBridgeTxsPaid" | "rskip434" => None,
            "rskip144" | "rskip351" | "rskip535" => Some(1),
            _ => Some(0),
        }
    }

    #[test]
    fn every_rule_activates_where_rskjs_regtest_conf_puts_it() {
        let regtest = RskHardforkConfig::rskj_regtest();
        let wrong: Vec<String> = SCHEDULE
            .iter()
            .filter_map(|&(rule, active, _, _)| {
                let rskj = on_rskj_regtest(rule);
                let e = check(&regtest, active, rskj).err()?;
                Some(format!("{rule}: {e}; rskj: {rskj:?}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "rules off rskj's regtest schedule:\n{}",
            wrong.join("\n")
        );
    }

    /// rskj's `regtest.conf`, as its latest release (VETIVER-9.0.4) ships it:
    /// its `hardforkActivationHeights`, and the `consensusRules` the ladder
    /// takes (`rskip97` is the header's alone, and the CLI takes it), with
    /// `-1` for never.
    #[rustfmt::skip]
    const REGTEST_CONF_HARDFORKS: &[(&str, i64)] = &[
        ("bahamas", 0), ("afterBridgeSync", -1), ("orchid", 0), ("orchid060", 0),
        ("wasabi100", 0), ("twoToThree", 0), ("papyrus200", 0), ("iris300", 0),
        ("hop400", 0), ("hop401", 0), ("fingerroot500", 0), ("arrowhead600", 0),
        ("arrowhead631", -1), ("lovell700", 0), ("reed800", 0), ("reed810", 0),
        ("vetiver900", 0), ("tbd1000", -1),
    ];
    const REGTEST_CONF_RULES: &[(&str, i64)] = &[
        ("rskipUMM", 1),
        ("rskip144", 1),
        ("rskip351", 1),
        ("rskip535", 1),
    ];

    /// rskj's `regtest.conf`, name by name, on rustock's own regtest ladder
    /// is `rskj_regtest`, rule for rule: what a node replaying rskj's
    /// regtest blocks would pass by hand, and what `--genesis` gives it.
    /// `tbd1000` is taken and changes nothing.
    #[test]
    fn rskj_regtest_conf_by_name_is_rskj_regtest() {
        let named = |list: &[(&str, i64)]| -> Vec<(String, Option<u64>)> {
            list.iter()
                .map(|&(n, h)| (n.to_string(), u64::try_from(h).ok()))
                .collect()
        };
        let (by_name, unmodelled) = RskHardforkConfig::regtest()
            .with_rskj_overrides(&named(REGTEST_CONF_HARDFORKS), &named(REGTEST_CONF_RULES))
            .unwrap();
        assert_eq!(unmodelled, ["tbd1000"]);
        let built_in = RskHardforkConfig::rskj_regtest();
        for &(rule, active, _, _) in SCHEDULE {
            for n in [0, 1, 2, LATER] {
                assert_eq!(active(&by_name, n), active(&built_in, n), "{rule} at #{n}");
            }
        }
        for n in [0, 1, LATER] {
            assert_eq!(by_name.runs_sublists(n), built_in.runs_sublists(n), "#{n}");
            assert_eq!(by_name.spec_id(n), built_in.spec_id(n), "#{n}");
        }
    }
}

/// Every upgrade up to the one before Cardamom.
///
/// RSKIP692 turns a failing direct call to a precompile into an
/// exceptional halt, which rewrites what the invisible exception and the
/// native contracts' throws look like from outside. A test that
/// characterises one of those pre-692 readings says so by asking for this
/// ladder rather than for `all_active`.
#[cfg(test)]
pub(crate) fn all_active_before_cardamom(chain_id: u64) -> RskHardforkConfig {
    RskHardforkConfig::all_active(chain_id)
        .with_hardfork(RskNetworkUpgrade::Cardamom1000, None)
        // `all_active` carries one rung, the top one, and reading it is
        // ordinal: dropping Cardamom would leave Arrowhead631 and with it
        // every upgrade between the two. Vetiver900 takes its place.
        .with_hardfork(RskNetworkUpgrade::Vetiver900, Some(0))
}

use super::{HeaderValidator, ParentHeaderValidator, ValidationError};
use crate::types::header::Header;
use num_bigint::BigUint;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct BlockNumberRule;
impl ParentHeaderValidator for BlockNumberRule {
    fn validate_with_parent(&self, header: &Header, parent: &Header) -> Result<(), ValidationError> {
        if header.number != parent.number + 1 {
            return Err(ValidationError::InvalidBlockNumber {
                expected: parent.number + 1,
                got: header.number,
            });
        }
        Ok(())
    }
}

/// rskj `BlockHeaderVersionRule`: a header's version must be the one its
/// height calls for.
///
/// 0 before RSKIP-351, 1 from it, 2 from RSKIP-535
/// ([`ChainConfig::header_version`]). rskj runs this in both the block rule
/// list and the snap rule list (`RskContext.getBlockValidationRule`,
/// `getSnapBlockValidationRule`).
///
/// # Why a missing rule is a split rather than a nicety
///
/// Nothing else rejects the mismatch. A header whose version byte is neither
/// 1 nor 2 is read as version 0 -- rustock mirrors rskj building a
/// `BlockHeaderV0` for it -- and a version-2 header below RSKIP-535 decodes
/// perfectly well. So without this rule such a header is accepted here while
/// rskj rejects it, which is the two clients on different chains.
///
/// # Genesis is exempt
///
/// rskj returns `true` for `header.isGenesis()` before looking at the version,
/// and so does this. Genesis comes from configuration rather than from a peer,
/// its version is whatever the file says, and a rule that rejected it would
/// stop the node on a chain whose genesis predates the activation.
pub struct HeaderVersionRule {
    pub config: std::sync::Arc<crate::config::ChainConfig>,
}

impl HeaderValidator for HeaderVersionRule {
    fn validate(&self, header: &Header) -> Result<(), ValidationError> {
        if header.number == 0 {
            return Ok(());
        }
        let required = self.config.activation_heights.header_version(header.number);
        // A header with no version fields carries no version, which is what
        // version 0 means: before RSKIP-351 there is no field to read, and
        // rskj's `BlockHeaderV0.getVersion()` answers 0.
        let got = header.version_fields.as_ref().map_or(0, |v| v.version);
        if got != required {
            return Err(ValidationError::HeaderVersionMismatch {
                number: header.number,
                required,
                got,
            });
        }
        Ok(())
    }
}

pub struct ParentHashRule;
impl ParentHeaderValidator for ParentHashRule {
    fn validate_with_parent(&self, header: &Header, parent: &Header) -> Result<(), ValidationError> {
        let parent_hash = parent.hash();
        if header.parent_hash != parent_hash {
            return Err(ValidationError::ParentHashMismatch {
                expected: parent_hash,
                got: header.parent_hash,
            });
        }
        Ok(())
    }
}

/// rskj `BlockTimeStampValidationRule`: a header may not be timestamped more
/// than `max_future_offset` seconds past the node's clock, and must be
/// strictly after its parent.
///
/// The bound is `Constants.newBlockMaxSecondsInTheFuture`: 60 on mainnet, 540
/// on testnet, 0 on regtest. Zero is rskj's "off", for the whole rule: the
/// parent comparison goes with it (`validPeriodLength == 0` returns true
/// from both `isValid` overloads), which is what lets a regtest replay
/// blocks whose clock has nothing to do with the node's.
///
/// rskj runs the parent form on uncles, and in its relay and snapshot
/// validators. `BlockValidatorImpl`, which decides whether a block joins the
/// chain, runs the rule on the header alone, as its header sync does: a
/// block no later than its parent is one rskj imports. So
/// [`HeaderVerifier::default_rsk`](super::HeaderVerifier::default_rsk) holds
/// a trunk header to the clock alone, and an uncle to its parent too, as it
/// holds a block a peer sent whole before that block is taken and relayed
/// ([`HeaderVerifier::verify_for_relay`](super::HeaderVerifier::verify_for_relay)).
pub struct TimestampRule {
    max_future_offset: u64,
    clock: Clock,
}

/// Where a rule that needs the wall clock gets it.
///
/// It is a choice rather than a constant because not every target has a
/// clock. `SystemTime::now()` **panics** on `wasm32-unknown-unknown` --
/// "time not implemented on this platform" -- so a browser light client
/// running these rules got a panic instead of an answer (#459). It has a
/// clock, in `Date.now()`; it just cannot be reached from `std`.
///
/// The node keeps [`Clock::System`] and is unchanged.
#[derive(Clone)]
pub enum Clock {
    /// `SystemTime::now()`, as the node has always read it.
    System,
    /// Seconds since the Unix epoch, from the caller. The caller owns the
    /// question of how trustworthy its own clock is, which on a light client
    /// is a real question: a wallet whose clock is far ahead would reject
    /// honest headers.
    Supplied(std::sync::Arc<dyn Fn() -> u64 + Send + Sync>),
}

impl Clock {
    /// Seconds since the Unix epoch.
    pub fn now(&self) -> Result<u64, ValidationError> {
        match self {
            Clock::System => Ok(SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| ValidationError::SystemTimeError)?
                .as_secs()),
            Clock::Supplied(read) => Ok(read()),
        }
    }

    /// A clock that always reads `now`. For a test, and for a verifier that
    /// checks headers against a fixed moment rather than the present.
    pub fn fixed(now: u64) -> Self {
        Clock::Supplied(std::sync::Arc::new(move || now))
    }
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Clock::System => f.write_str("Clock::System"),
            Clock::Supplied(_) => f.write_str("Clock::Supplied(..)"),
        }
    }
}

impl TimestampRule {
    /// The rule against the system clock, as the node runs it.
    pub fn new(max_future_offset: u64) -> Self {
        Self {
            max_future_offset,
            clock: Clock::System,
        }
    }

    /// The rule against a clock the caller supplies.
    pub fn with_clock(max_future_offset: u64, clock: Clock) -> Self {
        Self {
            max_future_offset,
            clock,
        }
    }

    fn now(&self) -> Result<u64, ValidationError> {
        self.clock.now()
    }

    /// `validate` against a given clock, for tests.
    pub fn validate_at(&self, now: u64, header: &Header) -> Result<(), ValidationError> {
        if self.max_future_offset == 0 {
            return Ok(());
        }
        if header.timestamp > now + self.max_future_offset {
            return Err(ValidationError::TimestampInFuture {
                current: now,
                got: header.timestamp,
            });
        }
        Ok(())
    }

    /// `validate_with_parent` against a given clock, for tests.
    pub fn validate_with_parent_at(
        &self,
        now: u64,
        header: &Header,
        parent: &Header,
    ) -> Result<(), ValidationError> {
        if self.max_future_offset == 0 {
            return Ok(());
        }
        self.validate_at(now, header)?;
        if header.timestamp <= parent.timestamp {
            return Err(ValidationError::TimestampOlderThanParent {
                parent: parent.timestamp,
                got: header.timestamp,
            });
        }
        Ok(())
    }
}

impl HeaderValidator for TimestampRule {
    fn validate(&self, header: &Header) -> Result<(), ValidationError> {
        // The clock is read only where the answer depends on it. A zero
        // offset turns the rule off -- regtest's setting -- and reading the
        // clock first made that configuration panic on a target without one
        // (#459), for a value it was about to discard.
        if self.max_future_offset == 0 {
            return Ok(());
        }
        self.validate_at(self.now()?, header)
    }
}

impl ParentHeaderValidator for TimestampRule {
    fn validate_with_parent(&self, header: &Header, parent: &Header) -> Result<(), ValidationError> {
        if self.max_future_offset == 0 {
            return Ok(());
        }
        self.validate_with_parent_at(self.now()?, header, parent)
    }
}

/// rskj `ValidGasUsedRule`: a header's gas used may not pass its gas limit,
/// which it reads as `new BigInteger(1, bytes).longValue()`, the low 64
/// bits as a `long`. Where they are 2^63 or more that `long` is negative,
/// and no gas used fits under it, not even none.
pub struct GasUsedRule;
impl HeaderValidator for GasUsedRule {
    fn validate(&self, header: &Header) -> Result<(), ValidationError> {
        let limit = header.gas_limit_low_long();
        // BV-110: the narrowed bound against the whole value. A header whose
        // limit holds 2^63 or more reads negative here, and no gas used fits
        // under it -- so such a header is invalid and a canonical replay
        // should report zero. A non-zero count means a block we accepted
        // carried one, which is a finding about the decoder, not the chain.
        if header.gas_limit_value() > num_bigint::BigUint::from(i64::MAX as u64) {
            crate::legacy_census::Legacy::GasLimitNarrowedToSignedLong.hit();
        }
        // rskj reads the gas used exactly, so it is a `long` and never
        // negative.
        if i64::try_from(header.gas_used)
            .ok()
            .is_none_or(|used| used > limit)
        {
            return Err(ValidationError::GasUsedExceedsLimit {
                used: header.gas_used,
                limit,
            });
        }
        Ok(())
    }
}

/// rskj `GasLimitRule`: a block's gas limit, read whole, may not be below
/// `Constants.getMinGasLimit()`, 3,000,000 on every network. Nothing bounds
/// it from above but its parent's (`BlockParentGasLimitRule`).
pub struct GasLimitRule {
    pub min_gas_limit: u64,
}

impl HeaderValidator for GasLimitRule {
    fn validate(&self, header: &Header) -> Result<(), ValidationError> {
        let got = header.gas_limit_value();
        if got < BigUint::from(self.min_gas_limit) {
            return Err(ValidationError::GasLimitBelowMinimum {
                min: self.min_gas_limit,
                got,
            });
        }
        Ok(())
    }
}

/// rskj `BlockParentGasLimitRule`: a header's gas limit may move from its
/// parent's by at most a `gas_limit_bound_divisor`th, either way.
pub struct BlockParentGasLimitRule {
    pub config: std::sync::Arc<crate::config::ChainConfig>,
}

impl ParentHeaderValidator for BlockParentGasLimitRule {
    fn validate_with_parent(&self, header: &Header, parent: &Header) -> Result<(), ValidationError> {
        // rskj reads both whole, of any size, and compares in BigInteger
        // against `parent * (d - 1) / d` and `parent * (d + 1) / d`.
        let got = header.gas_limit_value();
        let parent_limit = parent.gas_limit_value();
        let divisor = self.config.gas_limit_bound_divisor;
        let lower = &parent_limit * (divisor - 1) / divisor;
        let upper = &parent_limit * (divisor + 1) / divisor;
        if got < lower || got > upper {
            return Err(ValidationError::GasLimitInvalid {
                parent: parent_limit,
                got,
            });
        }
        Ok(())
    }
}

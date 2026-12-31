//! RSKIP-351 block header extensions.
//!
//! A V1/V2 header does not carry its own 256-byte logs bloom. It carries, in
//! the bloom's slot, a short commitment:
//!
//! ```text
//! extension_data = RLP([ version, extension.hash() ])
//! ```
//!
//! and the extension body travels separately. That is what makes a header
//! small enough to be worth serving in bulk, and it is why the *hash* and the
//! *encoding* of an extension are different functions: the hash commits to
//! `keccak256(logs_bloom)` rather than to the bloom itself, so a peer can
//! verify the commitment without being sent 256 bytes it may already have.
//!
//! Translated from rskj `org.ethereum.core.BlockHeaderExtension`,
//! `BlockHeaderExtensionV1` and `BlockHeaderExtensionV2`. Byte-for-byte
//! compatibility is the whole point of this module, so the field order and the
//! two encodings below follow rskj's `addElementsEncoded` override order
//! exactly — V2 inserts `base_event` *before* V1's `edges`, because
//! `BlockHeaderExtensionV2.addElementsEncoded` adds its own field first and
//! then calls `super`.

use alloy_primitives::{keccak256, B256};
use alloy_rlp::{Encodable, Header as RlpHeader};

/// Maximum size of the V2 `base_event` field.
///
/// rskj `BlockHeaderV2.BASE_EVENT_MAX_SIZE`; exceeding it is a
/// `FieldMaxSizeBlockHeaderException` there.
pub const BASE_EVENT_MAX_SIZE: usize = 128;

/// A parsed header extension body.
///
/// `edges` are the transaction-sublist boundaries of RSKIP-144; `None` and
/// `Some(vec![])` are **different** encodings in rskj — `None` omits the
/// element entirely, an empty slice emits an empty one — so the distinction is
/// preserved rather than normalised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockHeaderExtension {
    V1 {
        logs_bloom: Vec<u8>,
        edges: Option<Vec<i16>>,
    },
    V2 {
        logs_bloom: Vec<u8>,
        edges: Option<Vec<i16>>,
        base_event: Option<Vec<u8>>,
    },
    /// RSKIP-MMR: version 2's fields with the MMR root prepended.
    ///
    /// `mmr_root` is carried raw rather than hashed. RSKIP-351 recommends
    /// hashing a field of 32 bytes or more so a verifier need not be sent a
    /// large value it may already hold; that reasoning does not reach a value
    /// which is already a 32-byte digest, where hashing again would only add a
    /// preimage the verifier must then be given.
    V3 {
        logs_bloom: Vec<u8>,
        edges: Option<Vec<i16>>,
        base_event: Option<Vec<u8>>,
        mmr_root: B256,
    },
    /// A tagged extension: every field carries the id that names it.
    ///
    /// Versions 1 to 3 are positional, so each new field costs a version
    /// byte, and a reader that does not know that version cannot read the
    /// fields it does know -- it cannot even tell where they are. Reading a
    /// version-3 body as a version-2 one does not fail, either: it yields a
    /// bloom, a base event that is really the MMR root, and edges that are
    /// really the base event. Positions only mean anything to a reader who
    /// already knows the whole layout.
    ///
    /// Tagging makes the body self-describing. A field is found by its id
    /// rather than by its offset, fields that do not apply are simply absent
    /// rather than present-and-empty, and a new field needs a new id instead
    /// of a new version of everything.
    ///
    /// Two rules keep it from becoming a place to hide things. Ids ascend
    /// strictly, so one set of fields has exactly one encoding and therefore
    /// exactly one commitment; and an unknown id is refused rather than
    /// skipped, so a block cannot carry a field that only some nodes read.
    V4 {
        logs_bloom: Vec<u8>,
        edges: Option<Vec<i16>>,
        base_event: Option<Vec<u8>>,
        mmr_root: Option<B256>,
    },
}

/// The id that names a field in a tagged extension.
///
/// Ids are assigned in the order the fields were introduced, so ascending id
/// order is also the order in which Rootstock grew them. That is a
/// convenience rather than a rule: what consensus requires is only that the
/// ids in a body ascend.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum ExtensionFieldId {
    /// RSKIP-351. The only field a body must carry.
    LogsBloom = 1,
    /// RSKIP-144 transaction sublist edges.
    Edges = 2,
    /// RSKIP-535 base event.
    BaseEvent = 3,
    /// RSKIP-MMR accumulator root.
    MmrRoot = 4,
}

impl ExtensionFieldId {
    /// The id this byte names, or `None` where no field has it.
    ///
    /// `None` is a refusal, not a field to skip over. A body carrying a field
    /// some nodes understand and others ignore is a body two nodes read
    /// differently, which is the split the whole scheme exists to prevent.
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(ExtensionFieldId::LogsBloom),
            2 => Some(ExtensionFieldId::Edges),
            3 => Some(ExtensionFieldId::BaseEvent),
            4 => Some(ExtensionFieldId::MmrRoot),
            _ => None,
        }
    }

    pub fn as_byte(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ExtensionError {
    #[error("invalid extension encoding: expected a 2-item list")]
    NotAPair,
    #[error("unknown extension version: {0}")]
    UnknownVersion(u8),
    #[error("malformed extension body")]
    Malformed,
    #[error("baseEvent length cannot exceed {BASE_EVENT_MAX_SIZE} bytes, got {0}")]
    BaseEventTooLong(usize),
    /// A tagged body names a field this node does not know.
    ///
    /// Refused rather than skipped: a field only some nodes read is a field
    /// two nodes disagree about, and the disagreement would surface as a
    /// different commitment rather than as an error anyone could trace.
    #[error("unknown extension field id: {0}")]
    UnknownFieldId(u8),
    /// A tagged body's ids do not ascend strictly.
    ///
    /// Ascending ids give one set of fields exactly one encoding. Without
    /// that, the same fields in another order hash differently, and a block
    /// would have as many valid commitments as its fields have orderings.
    #[error("extension field ids must ascend strictly: {got} follows {previous}")]
    FieldsOutOfOrder { previous: u8, got: u8 },
    /// A tagged body has no logs bloom, which every header has.
    #[error("a tagged extension must carry a logs bloom")]
    MissingLogsBloom,
}

/// rskj `ByteUtil.shortsToRLP`: pack as **little-endian** shorts, then encode
/// the packed bytes as one RLP element.
///
/// The endianness is not a detail. RLP is big-endian everywhere else, so a
/// reader who assumes the usual convention produces a different commitment and
/// a different block hash.
pub fn shorts_to_rlp(shorts: &[i16]) -> Vec<u8> {
    let mut packed = Vec::with_capacity(shorts.len() * 2);
    for s in shorts {
        packed.extend_from_slice(&s.to_le_bytes());
    }
    let mut out = Vec::new();
    packed.as_slice().encode(&mut out);
    out
}

/// rskj `ByteUtil.rlpToShorts`, applied to an already-decoded payload.
///
/// A trailing odd byte is dropped, which is what Java's `ShortBuffer.get`
/// does with a buffer that is not a whole number of shorts.
fn rlp_to_shorts(payload: &[u8]) -> Vec<i16> {
    payload
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// Encodes `items` (each already RLP-encoded) as one RLP list.
fn encode_list(items: &[Vec<u8>]) -> Vec<u8> {
    let payload_length = items.iter().map(|i| i.len()).sum();
    let mut out = Vec::new();
    RlpHeader { list: true, payload_length }.encode(&mut out);
    for i in items {
        out.extend_from_slice(i);
    }
    out
}

/// Encodes one byte the way rskj's `RLP.encodeByte` does.
fn encode_byte(b: u8) -> Vec<u8> {
    let mut out = Vec::new();
    if b == 0 {
        out.push(0x80);
    } else if b < 0x80 {
        out.push(b);
    } else {
        [b].as_slice().encode(&mut out);
    }
    out
}

fn encode_element(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    bytes.encode(&mut out);
    out
}

/// Splits an RLP list into its items' payloads.
///
/// Returns the decoded payload of each item, so an empty element yields an
/// empty slice rather than nothing — matching rskj's `getRLPRawData()`, whose
/// contract `BlockHeaderExtensionV2.fromEncoded` documents as "an empty
/// element decodes to byte[0] rather than null".
fn decode_list_items(encoded: &[u8]) -> Result<Vec<Vec<u8>>, ExtensionError> {
    let mut buf = encoded;
    let header = RlpHeader::decode(&mut buf).map_err(|_| ExtensionError::Malformed)?;
    if !header.list {
        return Err(ExtensionError::Malformed);
    }
    let mut body = &buf[..header.payload_length.min(buf.len())];
    let mut items = Vec::new();
    while !body.is_empty() {
        let h = RlpHeader::decode(&mut body).map_err(|_| ExtensionError::Malformed)?;
        if h.list {
            return Err(ExtensionError::Malformed);
        }
        if h.payload_length > body.len() {
            return Err(ExtensionError::Malformed);
        }
        items.push(body[..h.payload_length].to_vec());
        body = &body[h.payload_length..];
    }
    Ok(items)
}

/// What a V1/V2 header carries in its logs-bloom slot.
///
/// The header commits to its extension by version *and* hash. Both are
/// checked: a body that hashes correctly but claims a different version is a
/// body that would be parsed with the wrong field layout, which after
/// RSKIP-535 means reading `base_event` as `edges`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionCommitment {
    pub version: u8,
    pub hash: B256,
}

impl ExtensionCommitment {
    /// Parses `RLP([version, hash])` as found in the header's bloom slot.
    pub fn from_extension_data(bytes: &[u8]) -> Result<Self, ExtensionError> {
        // The header carries the commitment as the payload of an RLP string
        // (rskj `BlockHeader.getEncoded`: `RLP.encodeElement(getExtensionData())`),
        // so the outer element is unwrapped before the pair is read. A bare
        // pair is accepted too, so callers holding the inner form -- as
        // `create_extension_data` returns -- are not forced to wrap it first.
        let mut buf = bytes;
        let outer = RlpHeader::decode(&mut buf).map_err(|_| ExtensionError::Malformed)?;
        let inner: &[u8] = if outer.list {
            bytes
        } else {
            buf.get(..outer.payload_length).ok_or(ExtensionError::Malformed)?
        };
        let items = decode_list_items(inner)?;
        if items.len() != 2 {
            return Err(ExtensionError::NotAPair);
        }
        let version = items[0].first().copied().unwrap_or(0);
        if !matches!(version, 0x1 | 0x2 | 0x3 | 0x4) {
            return Err(ExtensionError::UnknownVersion(version));
        }
        if items[1].len() != 32 {
            return Err(ExtensionError::Malformed);
        }
        Ok(ExtensionCommitment { version, hash: B256::from_slice(&items[1]) })
    }

    /// Whether `extension` is the body this commitment names.
    pub fn matches(&self, extension: &BlockHeaderExtension) -> bool {
        self.version == extension.version() && self.hash == extension.hash()
    }
}

impl BlockHeaderExtension {
    pub fn version(&self) -> u8 {
        match self {
            BlockHeaderExtension::V1 { .. } => 0x1,
            BlockHeaderExtension::V2 { .. } => 0x2,
            BlockHeaderExtension::V3 { .. } => 0x3,
            BlockHeaderExtension::V4 { .. } => 0x4,
        }
    }

    pub fn logs_bloom(&self) -> &[u8] {
        match self {
            BlockHeaderExtension::V1 { logs_bloom, .. }
            | BlockHeaderExtension::V2 { logs_bloom, .. }
            | BlockHeaderExtension::V3 { logs_bloom, .. }
            | BlockHeaderExtension::V4 { logs_bloom, .. } => logs_bloom,
        }
    }

    pub fn edges(&self) -> Option<&[i16]> {
        match self {
            BlockHeaderExtension::V1 { edges, .. }
            | BlockHeaderExtension::V2 { edges, .. }
            | BlockHeaderExtension::V3 { edges, .. }
            | BlockHeaderExtension::V4 { edges, .. } => edges.as_deref(),
        }
    }

    pub fn base_event(&self) -> Option<&[u8]> {
        match self {
            BlockHeaderExtension::V1 { .. } => None,
            BlockHeaderExtension::V2 { base_event, .. }
            | BlockHeaderExtension::V3 { base_event, .. }
            | BlockHeaderExtension::V4 { base_event, .. } => base_event.as_deref(),
        }
    }

    /// The MMR root a body carries, and `None` for the versions that have no
    /// such field, or a tagged body that simply omits it.
    pub fn mmr_root(&self) -> Option<B256> {
        match self {
            BlockHeaderExtension::V3 { mmr_root, .. } => Some(*mmr_root),
            BlockHeaderExtension::V4 { mmr_root, .. } => *mmr_root,
            _ => None,
        }
    }

    /// The fields a tagged body carries, in ascending id order.
    ///
    /// `bloom` is given rather than read so that the hashed and the raw forms
    /// of the body differ in exactly one place. Returning the ids alongside
    /// the values is what lets the two encodings and the ordering rule share
    /// a single description of the layout.
    fn tagged_elements(&self, bloom: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let mut push = |id: ExtensionFieldId, value: Vec<u8>| {
            out.push(encode_byte(id.as_byte()));
            out.push(value);
        };
        push(ExtensionFieldId::LogsBloom, encode_element(bloom));
        if let Some(edges) = self.edges() {
            push(ExtensionFieldId::Edges, shorts_to_rlp(edges));
        }
        if let Some(base_event) = self.base_event() {
            push(ExtensionFieldId::BaseEvent, encode_element(base_event));
        }
        if let Some(root) = self.mmr_root() {
            push(ExtensionFieldId::MmrRoot, encode_element(root.as_slice()));
        }
        out
    }

    /// The fields after the bloom, in rskj's `addElementsEncoded` order.
    ///
    /// V2 adds `base_event` and *then* delegates to V1 for `edges`, so a V2
    /// body is `[bloom, base_event, edges?]` — base_event is always present
    /// (empty when unset), edges only when `Some`.
    fn trailing_elements(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        // V3 emits its own field and then delegates, so the root precedes the
        // base event exactly as the base event precedes the edges.
        if let BlockHeaderExtension::V3 { mmr_root, .. } = self {
            out.push(encode_element(mmr_root.as_slice()));
        }
        match self {
            BlockHeaderExtension::V2 { base_event, .. }
            | BlockHeaderExtension::V3 { base_event, .. } => {
                out.push(encode_element(base_event.as_deref().unwrap_or(&[])));
            }
            // A tagged body never reaches here: it is built by
            // `tagged_elements`, which lays its fields out by id.
            BlockHeaderExtension::V1 { .. } | BlockHeaderExtension::V4 { .. } => {}
        }
        if let Some(edges) = self.edges() {
            out.push(shorts_to_rlp(edges));
        }
        out
    }

    /// The extension body, as transmitted.
    pub fn encoded(&self) -> Vec<u8> {
        encode_list(&self.body_elements(self.logs_bloom()))
    }

    /// The body's elements, with `bloom` standing in the bloom's place.
    fn body_elements(&self, bloom: &[u8]) -> Vec<Vec<u8>> {
        if matches!(self, BlockHeaderExtension::V4 { .. }) {
            return self.tagged_elements(bloom);
        }
        let mut items = vec![encode_element(bloom)];
        items.extend(self.trailing_elements());
        items
    }

    /// The body with the bloom replaced by `keccak256(bloom)`.
    ///
    /// This is what the header commits to. Hashing the bloom first is what
    /// lets a header be verified against an extension without the 256-byte
    /// bloom being sent alongside it.
    fn encoded_for_hash(&self) -> Vec<u8> {
        encode_list(&self.body_elements(keccak256(self.logs_bloom()).as_slice()))
    }

    pub fn hash(&self) -> B256 {
        keccak256(self.encoded_for_hash())
    }

    /// `RLP([version, body])` — the self-describing form, rskj
    /// `BlockHeaderExtension.toEncoded`.
    pub fn to_encoded(&self) -> Vec<u8> {
        encode_list(&[encode_byte(self.version()), encode_element(&self.encoded())])
    }

    /// What the header carries in the logs-bloom slot: `RLP([version, hash])`.
    ///
    /// rskj `BlockHeaderV1.createExtensionData`.
    pub fn create_extension_data(&self) -> Vec<u8> {
        encode_list(&[
            encode_byte(self.version()),
            encode_element(self.hash().as_slice()),
        ])
    }

    /// Inverse of [`to_encoded`](Self::to_encoded).
    pub fn from_encoded(encoded: &[u8]) -> Result<Self, ExtensionError> {
        let items = decode_list_items(encoded)?;
        if items.len() != 2 {
            return Err(ExtensionError::NotAPair);
        }
        // rskj treats an absent or empty version element as 0, then rejects it
        // for not being 1 or 2 -- so an empty version is an unknown version,
        // not a default.
        let version = items[0].first().copied().unwrap_or(0);
        match version {
            0x1 => Self::v1_from_body(&items[1]),
            0x2 => Self::v2_from_body(&items[1]),
            0x3 => Self::v3_from_body(&items[1]),
            0x4 => Self::v4_from_body(&items[1]),
            v => Err(ExtensionError::UnknownVersion(v)),
        }
    }

    fn v1_from_body(body: &[u8]) -> Result<Self, ExtensionError> {
        let items = decode_list_items(body)?;
        if items.is_empty() {
            return Err(ExtensionError::Malformed);
        }
        Ok(BlockHeaderExtension::V1 {
            logs_bloom: items[0].clone(),
            edges: (items.len() == 2).then(|| rlp_to_shorts(&items[1])),
        })
    }

    fn v2_from_body(body: &[u8]) -> Result<Self, ExtensionError> {
        let items = decode_list_items(body)?;
        if items.len() < 2 {
            return Err(ExtensionError::Malformed);
        }
        Ok(BlockHeaderExtension::V2 {
            logs_bloom: items[0].clone(),
            base_event: Some(items[1].clone()),
            edges: (items.len() == 3).then(|| rlp_to_shorts(&items[2])),
        })
    }

    fn v3_from_body(body: &[u8]) -> Result<Self, ExtensionError> {
        let items = decode_list_items(body)?;
        if items.len() < 3 {
            return Err(ExtensionError::Malformed);
        }
        // The root is a fixed 32 bytes. A short or long element is a body
        // laid out for a different version, and reading it as a root would
        // give a commitment nothing can reproduce.
        if items[1].len() != 32 {
            return Err(ExtensionError::Malformed);
        }
        Ok(BlockHeaderExtension::V3 {
            logs_bloom: items[0].clone(),
            mmr_root: B256::from_slice(&items[1]),
            base_event: Some(items[2].clone()),
            edges: (items.len() == 4).then(|| rlp_to_shorts(&items[3])),
        })
    }

    /// Reads a tagged body, enforcing both rules the scheme rests on.
    ///
    /// Ids must ascend strictly, so one set of fields has one encoding and
    /// therefore one commitment; and every id must be known, so a block
    /// cannot carry a field that only some nodes read. Neither rule can be
    /// relaxed into a warning: both failures would otherwise show up as two
    /// nodes computing different commitments for the same block, which is a
    /// split with nothing in the logs to explain it.
    fn v4_from_body(body: &[u8]) -> Result<Self, ExtensionError> {
        let items = decode_list_items(body)?;
        if items.len() % 2 != 0 {
            return Err(ExtensionError::Malformed);
        }

        let mut logs_bloom: Option<Vec<u8>> = None;
        let mut edges: Option<Vec<i16>> = None;
        let mut base_event: Option<Vec<u8>> = None;
        let mut mmr_root: Option<B256> = None;
        let mut previous: Option<u8> = None;

        for pair in items.chunks_exact(2) {
            // An id is one byte. A longer element is not a larger id, it is a
            // body laid out some other way.
            let [tag, value] = pair else { unreachable!() };
            // RLP writes a zero byte as the empty string, so an empty tag is
            // the id 0. Reading it as such lets the body be refused for
            // naming an unknown field rather than for being unreadable,
            // which is the truer reason: no field has id 0.
            let byte = match tag.len() {
                0 => 0,
                1 => tag[0],
                // A longer element is not a larger id, it is a body laid out
                // some other way.
                _ => return Err(ExtensionError::Malformed),
            };
            if let Some(previous) = previous {
                if byte <= previous {
                    return Err(ExtensionError::FieldsOutOfOrder {
                        previous,
                        got: byte,
                    });
                }
            }
            previous = Some(byte);

            let id = ExtensionFieldId::from_byte(byte)
                .ok_or(ExtensionError::UnknownFieldId(byte))?;
            match id {
                ExtensionFieldId::LogsBloom => logs_bloom = Some(value.clone()),
                ExtensionFieldId::Edges => edges = Some(rlp_to_shorts(value)),
                ExtensionFieldId::BaseEvent => {
                    if value.len() > BASE_EVENT_MAX_SIZE {
                        return Err(ExtensionError::BaseEventTooLong(value.len()));
                    }
                    base_event = Some(value.clone());
                }
                ExtensionFieldId::MmrRoot => {
                    // A root is a fixed 32 bytes. Reading any other length as
                    // one would give a commitment nothing can reproduce.
                    if value.len() != 32 {
                        return Err(ExtensionError::Malformed);
                    }
                    mmr_root = Some(B256::from_slice(value));
                }
            }
        }

        Ok(BlockHeaderExtension::V4 {
            logs_bloom: logs_bloom.ok_or(ExtensionError::MissingLogsBloom)?,
            edges,
            base_event,
            mmr_root,
        })
    }

    /// rskj `BlockHeaderExtensionV2.setBaseEvent`, which refuses an
    /// over-long value rather than truncating it.
    pub fn set_base_event(&mut self, value: Option<Vec<u8>>) -> Result<(), ExtensionError> {
        if let Some(v) = &value {
            if v.len() > BASE_EVENT_MAX_SIZE {
                return Err(ExtensionError::BaseEventTooLong(v.len()));
            }
        }
        match self {
            BlockHeaderExtension::V2 { base_event, .. }
            | BlockHeaderExtension::V3 { base_event, .. }
            | BlockHeaderExtension::V4 { base_event, .. } => {
                *base_event = value;
                Ok(())
            }
            BlockHeaderExtension::V1 { .. } => Err(ExtensionError::UnknownVersion(0x1)),
        }
    }
}

#[cfg(test)]
mod tagged_tests {
    use super::*;

    fn bloom() -> Vec<u8> {
        vec![0x5A; 256]
    }

    fn full() -> BlockHeaderExtension {
        BlockHeaderExtension::V4 {
            logs_bloom: bloom(),
            edges: Some(vec![3, 7]),
            base_event: Some(vec![0xBE, 0xEF]),
            mmr_root: Some(B256::repeat_byte(0x2C)),
        }
    }

    /// Build a tagged body from raw `(id, element)` pairs, so a test can
    /// write bodies the encoder would never produce.
    fn body(pairs: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut items = Vec::new();
        for (id, value) in pairs {
            items.push(encode_byte(*id));
            items.push(value.clone());
        }
        encode_list(&[encode_byte(0x4), encode_element(&encode_list(&items))])
    }

    #[test]
    fn a_tagged_body_survives_a_round_trip_with_every_field() {
        let ext = full();
        assert_eq!(ext.version(), 0x4);
        assert_eq!(BlockHeaderExtension::from_encoded(&ext.to_encoded()), Ok(ext));
    }

    /// With ids there is no position to hold open, so a field that is not
    /// there is simply absent. Version 2 cannot express this: it always
    /// emits a base event, empty when unset.
    #[test]
    fn an_absent_field_is_absent_rather_than_empty() {
        let bare = BlockHeaderExtension::V4 {
            logs_bloom: bloom(),
            edges: None,
            base_event: None,
            mmr_root: None,
        };
        let back = BlockHeaderExtension::from_encoded(&bare.to_encoded()).unwrap();
        assert_eq!(back, bare);
        assert_eq!(back.base_event(), None);
        assert_eq!(back.edges(), None);
        assert_eq!(back.mmr_root(), None);

        // An empty base event is a different body from no base event, and
        // the two must not hash alike.
        let empty = BlockHeaderExtension::V4 {
            logs_bloom: bloom(),
            edges: None,
            base_event: Some(Vec::new()),
            mmr_root: None,
        };
        assert_eq!(
            BlockHeaderExtension::from_encoded(&empty.to_encoded()),
            Ok(empty.clone())
        );
        assert_ne!(bare.hash(), empty.hash());
    }

    /// Each field is found by its id, so any subset round-trips.
    #[test]
    fn every_subset_of_fields_round_trips() {
        for mask in 0..8u8 {
            let ext = BlockHeaderExtension::V4 {
                logs_bloom: bloom(),
                edges: (mask & 1 != 0).then(|| vec![3, 7]),
                base_event: (mask & 2 != 0).then(|| vec![0xBE, 0xEF]),
                mmr_root: (mask & 4 != 0).then(|| B256::repeat_byte(0x2C)),
            };
            assert_eq!(
                BlockHeaderExtension::from_encoded(&ext.to_encoded()),
                Ok(ext),
                "subset {mask:#b}"
            );
        }
    }

    /// Ids must ascend strictly. Without that one set of fields would have
    /// as many encodings as orderings, and so as many commitments, and two
    /// nodes could agree on a block's fields while disagreeing on its hash.
    #[test]
    fn ids_that_do_not_ascend_are_refused() {
        let b = encode_element(&bloom());
        let e = shorts_to_rlp(&[3, 7]);

        // Descending.
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[(2, e.clone()), (1, b.clone())])),
            Err(ExtensionError::FieldsOutOfOrder {
                previous: 2,
                got: 1
            })
        );
        // Repeated: a second value for one field, which would otherwise let
        // a body carry two blooms and leave which one counts to the reader.
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[(1, b.clone()), (1, b.clone())])),
            Err(ExtensionError::FieldsOutOfOrder {
                previous: 1,
                got: 1
            })
        );
        // Ascending is accepted, which keeps the test from passing because
        // every body is refused.
        assert!(
            BlockHeaderExtension::from_encoded(&body(&[(1, b), (2, e)])).is_ok()
        );
    }

    /// An unknown id is refused rather than skipped. A field only some nodes
    /// read is a field two nodes commit to differently, and the disagreement
    /// would surface as a hash mismatch with nothing to explain it.
    #[test]
    fn an_unknown_id_is_refused_rather_than_skipped() {
        let b = encode_element(&bloom());
        // Each sits above the bloom's id, so the body still ascends and the
        // ordering rule cannot be what refuses it.
        for unknown in [5u8, 9, 200] {
            assert_eq!(
                BlockHeaderExtension::from_encoded(&body(&[
                    (1, b.clone()),
                    (unknown, encode_element(&[0xAA]))
                ])),
                Err(ExtensionError::UnknownFieldId(unknown)),
                "id {unknown}"
            );
        }

        // Id 0 can only lead, there being nothing below it. RLP writes it as
        // the empty string, so this also pins that an empty tag is read as
        // an id rather than as an unreadable element.
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[(0, encode_element(&[0xAA]))])),
            Err(ExtensionError::UnknownFieldId(0))
        );
    }

    /// Every body carries a bloom; one that does not is not a header's
    /// extension.
    #[test]
    fn a_body_without_a_bloom_is_refused() {
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[(2, shorts_to_rlp(&[3, 7]))])),
            Err(ExtensionError::MissingLogsBloom)
        );
    }

    /// A body whose elements do not pair up is malformed, as is an id that
    /// is not one byte: a longer element is not a larger id, it is a body
    /// laid out some other way.
    #[test]
    fn a_body_that_does_not_pair_up_is_malformed() {
        let mut items = vec![encode_byte(1), encode_element(&bloom()), encode_byte(2)];
        let odd = encode_list(&[encode_byte(0x4), encode_element(&encode_list(&items))]);
        assert_eq!(
            BlockHeaderExtension::from_encoded(&odd),
            Err(ExtensionError::Malformed)
        );

        items = vec![encode_element(&[1, 1]), encode_element(&bloom())];
        let wide = encode_list(&[encode_byte(0x4), encode_element(&encode_list(&items))]);
        assert_eq!(
            BlockHeaderExtension::from_encoded(&wide),
            Err(ExtensionError::Malformed)
        );
    }

    /// The field constraints version 3 enforced by position still hold when
    /// the field is found by its id.
    #[test]
    fn a_tagged_field_keeps_its_own_constraints() {
        let b = encode_element(&bloom());
        // A root that is not 32 bytes.
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[
                (1, b.clone()),
                (4, encode_element(&[0u8; 31]))
            ])),
            Err(ExtensionError::Malformed)
        );
        // A base event past its maximum.
        let long = vec![0u8; BASE_EVENT_MAX_SIZE + 1];
        assert_eq!(
            BlockHeaderExtension::from_encoded(&body(&[
                (1, b),
                (3, encode_element(&long))
            ])),
            Err(ExtensionError::BaseEventTooLong(BASE_EVENT_MAX_SIZE + 1))
        );
    }

    /// The hash commits to the bloom's digest rather than the bloom, as it
    /// does for every other version, and to every tagged field.
    #[test]
    fn the_commitment_hashes_the_bloom_and_covers_every_field() {
        let ext = full();
        let c = ExtensionCommitment::from_extension_data(&ext.create_extension_data())
            .unwrap();
        assert_eq!(c.version, 0x4);
        assert!(c.matches(&ext));

        // Changing any one field changes the commitment.
        let BlockHeaderExtension::V4 { logs_bloom, edges, base_event, mmr_root } = ext.clone()
        else {
            unreachable!()
        };
        let variants = [
            BlockHeaderExtension::V4 {
                logs_bloom: vec![0x5B; 256],
                edges: edges.clone(),
                base_event: base_event.clone(),
                mmr_root,
            },
            BlockHeaderExtension::V4 {
                logs_bloom: logs_bloom.clone(),
                edges: Some(vec![3, 8]),
                base_event: base_event.clone(),
                mmr_root,
            },
            BlockHeaderExtension::V4 {
                logs_bloom: logs_bloom.clone(),
                edges: edges.clone(),
                base_event: Some(vec![0xBE, 0xEE]),
                mmr_root,
            },
            BlockHeaderExtension::V4 {
                logs_bloom,
                edges,
                base_event,
                mmr_root: Some(B256::repeat_byte(0x2D)),
            },
        ];
        for v in variants {
            assert_ne!(v.hash(), ext.hash());
            assert!(!c.matches(&v));
        }
    }

    /// A tagged body and a positional one carrying the same fields are
    /// different bodies. They must not hash alike, or the version byte would
    /// be the only thing telling them apart and a body could be replayed
    /// under the other version.
    #[test]
    fn a_tagged_body_does_not_hash_as_its_positional_twin() {
        let tagged = BlockHeaderExtension::V4 {
            logs_bloom: bloom(),
            edges: Some(vec![3, 7]),
            base_event: Some(vec![0xBE, 0xEF]),
            mmr_root: Some(B256::repeat_byte(0x2C)),
        };
        let positional = BlockHeaderExtension::V3 {
            logs_bloom: bloom(),
            edges: Some(vec![3, 7]),
            base_event: Some(vec![0xBE, 0xEF]),
            mmr_root: B256::repeat_byte(0x2C),
        };
        assert_ne!(tagged.hash(), positional.hash());
        assert_ne!(tagged.encoded(), positional.encoded());
    }

    /// A body laid out for one version read as another is the fault tagging
    /// removes: version 3 read as version 2 yields a base event that is
    /// really the root and edges that are really the base event, and nothing
    /// about it fails. A tagged body cannot be misread that way, because
    /// each field says what it is.
    #[test]
    fn a_tagged_body_cannot_be_read_as_another_layout() {
        let v3 = BlockHeaderExtension::V3 {
            logs_bloom: bloom(),
            edges: None,
            base_event: Some(vec![0xBE, 0xEF]),
            mmr_root: B256::repeat_byte(0x2C),
        };
        // The positional misreading: a V3 body parses as a V2, silently.
        let v3_body = v3.encoded();
        let as_v2 = BlockHeaderExtension::from_encoded(&encode_list(&[
            encode_byte(0x2),
            encode_element(&v3_body),
        ]))
        .expect("a positional body reads under the wrong version");
        assert_eq!(as_v2.base_event(), Some(B256::repeat_byte(0x2C).as_slice()));

        // The tagged body under any other version does not parse at all.
        let tagged = full().encoded();
        for version in [0x1u8, 0x2, 0x3] {
            let under = encode_list(&[encode_byte(version), encode_element(&tagged)]);
            let read = BlockHeaderExtension::from_encoded(&under);
            assert!(
                read.is_err() || read.unwrap().logs_bloom() != bloom(),
                "a tagged body must not read as version {version}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ported from rskj. Each test below names the case it came from, so a
    /// divergence can be taken back to the Java it was checked against:
    ///   co/rsk/core/BlockHeaderExtensionV1Test.java
    ///   org/ethereum/core/BlockHeaderExtensionV2Test.java
    ///   co/rsk/core/BlockHeaderExtensionTest.java
    const EDGES: [i16; 4] = [1, 2, 3, 4];

    fn bloom(tag: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 256];
        b[..tag.len()].copy_from_slice(tag);
        b
    }

    fn v1(logs_bloom: Vec<u8>, edges: Option<Vec<i16>>) -> BlockHeaderExtension {
        BlockHeaderExtension::V1 { logs_bloom, edges }
    }

    fn v2(logs_bloom: Vec<u8>, edges: Option<Vec<i16>>, base_event: Option<Vec<u8>>) -> BlockHeaderExtension {
        BlockHeaderExtension::V2 { logs_bloom, edges, base_event }
    }

    // ---- V1 ---------------------------------------------------------------

    /// rskj `createWithLogsBloomAndEdges`
    #[test]
    fn v1_keeps_the_bloom_and_edges_it_was_given() {
        let b = bloom(&[1, 2, 3, 4]);
        let e = v1(b.clone(), Some(EDGES.to_vec()));
        assert_eq!(e.logs_bloom(), &b[..]);
        assert_eq!(e.edges(), Some(&EDGES[..]));
        assert_eq!(e.version(), 0x1);
    }

    /// rskj `hashIncludesLogsBloom` -- the hash commits to the bloom even
    /// though the encoding the header carries does not contain it.
    #[test]
    fn v1_hash_changes_with_the_bloom() {
        let a = v1(bloom(&[1, 2, 3, 4]), Some(EDGES.to_vec()));
        let b = v1(bloom(&[1, 2, 3, 5]), Some(EDGES.to_vec()));
        assert_ne!(a.hash(), b.hash());
    }

    /// rskj `hashIncludesEdges`
    #[test]
    fn v1_hash_changes_with_the_edges() {
        let b = bloom(&[1, 2, 3, 4]);
        let a = v1(b.clone(), Some(EDGES.to_vec()));
        let c = v1(b, Some(vec![5, 6, 7, 8]));
        assert_ne!(a.hash(), c.hash());
    }

    /// rskj `encodeDecode`
    #[test]
    fn v1_round_trips() {
        let original = v1(bloom(&[1, 2, 3, 4]), Some(EDGES.to_vec()));
        let decoded = BlockHeaderExtension::from_encoded(&original.to_encoded()).unwrap();
        assert_eq!(decoded, original);
    }

    /// The bloom is hashed before being committed to, so the two encodings are
    /// different lengths -- the point of RSKIP-351.
    #[test]
    fn the_committed_form_is_smaller_than_the_body() {
        let e = v1(bloom(&[1, 2, 3, 4]), Some(EDGES.to_vec()));
        assert!(
            e.create_extension_data().len() < e.encoded().len(),
            "the header's commitment must be smaller than the body it commits to"
        );
    }

    // ---- V2 ---------------------------------------------------------------

    /// rskj `constructorAndGetters`
    #[test]
    fn v2_keeps_all_three_fields() {
        let e = v2(bloom(&[9]), Some(vec![1, 2]), Some(vec![0xAB; 10]));
        assert_eq!(e.version(), 0x2);
        assert_eq!(e.edges(), Some(&[1i16, 2][..]));
        assert_eq!(e.base_event(), Some(&[0xABu8; 10][..]));
    }

    /// rskj `decodeOnlyLogsBloom`: a null baseEvent still encodes as an empty
    /// element, so it decodes back as empty rather than absent.
    #[test]
    fn v2_a_null_base_event_decodes_as_empty_not_absent() {
        let e = v2(vec![0u8; 256], None, None);
        let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
        assert_eq!(decoded.base_event(), Some(&[][..]), "must not be lost as absent");
        assert_eq!(decoded.edges(), None);
    }

    /// rskj `decodeLogsBloomAndEdges`
    #[test]
    fn v2_round_trips_with_edges_and_no_base_event() {
        let e = v2(vec![0u8; 256], Some(vec![1, 2]), None);
        let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
        assert_eq!(decoded.edges(), Some(&[1i16, 2][..]));
        assert_eq!(decoded.base_event(), Some(&[][..]));
    }

    /// rskj `decodeWithEmptyEdges`
    #[test]
    fn v2_round_trips_with_a_base_event_and_no_edges() {
        let be = vec![0u8; 128];
        let e = v2(vec![0u8; 256], None, Some(be.clone()));
        let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
        assert_eq!(decoded.base_event(), Some(&be[..]));
        assert_eq!(decoded.edges(), None, "absent edges must stay absent");
    }

    /// rskj `decodeWithEmptyBaseEvent`
    #[test]
    fn v2_round_trips_with_an_empty_base_event() {
        let e = v2(vec![0u8; 256], Some(vec![1]), Some(vec![]));
        let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
        assert_eq!(decoded.edges(), Some(&[1i16][..]));
        assert_eq!(decoded.base_event(), Some(&[][..]));
    }

    /// rskj `testSetBaseEventWithMaxSize` / `testSetBaseEventExceedingMaxSizeThrowsException`
    #[test]
    fn v2_refuses_a_base_event_over_the_limit_and_accepts_one_at_it() {
        let mut e = v2(vec![0u8; 256], None, None);
        assert!(e.set_base_event(Some(vec![0xFF; BASE_EVENT_MAX_SIZE])).is_ok());
        assert_eq!(
            e.set_base_event(Some(vec![0xFF; BASE_EVENT_MAX_SIZE + 1])),
            Err(ExtensionError::BaseEventTooLong(BASE_EVENT_MAX_SIZE + 1)),
            "over-long values are refused, not truncated"
        );
    }

    /// rskj `testBaseEventPersistenceAfterEncoding`
    #[test]
    fn v2_base_event_survives_a_round_trip_unchanged() {
        let be: Vec<u8> = (0..=255u8).take(128).collect();
        let e = v2(bloom(&[7]), Some(vec![3]), Some(be.clone()));
        let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
        assert_eq!(decoded.base_event(), Some(&be[..]));
        assert_eq!(decoded.hash(), e.hash(), "the commitment must survive too");
    }

    /// The baseEvent is committed to: two blocks differing only there must not
    /// share a header commitment, or the field would be unauthenticated.
    #[test]
    fn v2_hash_changes_with_the_base_event() {
        let a = v2(vec![0u8; 256], None, Some(vec![1]));
        let b = v2(vec![0u8; 256], None, Some(vec![2]));
        assert_ne!(a.hash(), b.hash());
    }

    /// V1 and V2 over the same bloom and edges are different commitments --
    /// the version is not cosmetic.
    #[test]
    fn v1_and_v2_do_not_collide() {
        let b = bloom(&[4, 5, 6]);
        let one = v1(b.clone(), Some(vec![2]));
        let two = v2(b, Some(vec![2]), None);
        assert_ne!(one.hash(), two.hash());
        assert_ne!(one.create_extension_data(), two.create_extension_data());
    }

    // ---- the self-describing wrapper --------------------------------------

    /// rskj `BlockHeaderExtensionTest.decodeV1`
    #[test]
    fn to_encoded_names_its_version() {
        for e in [v1(bloom(&[1]), None), v2(bloom(&[1]), None, None)] {
            let decoded = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
            assert_eq!(decoded.version(), e.version());
        }
    }

    /// rskj `BlockHeaderExtensionTest.invalidDecode` -- an unknown version is
    /// refused rather than guessed at.
    ///
    /// The Java case uses version 3, which rskj does not define. This client
    /// now does, so the case is carried at version 4, the lowest neither
    /// defines. What rskj's choice of 3 was really asserting -- that a header
    /// this client accepts is one rskj accepts -- is not a property of the
    /// parser and is asserted where it lives, over the activation heights:
    /// see `no_built_in_chain_ever_calls_for_version_three` in `config`.
    #[test]
    fn an_unknown_version_is_refused() {
        // Version 5, the first byte no version names. The ported case used
        // the lowest unassigned byte, which each new version takes in turn;
        // what it pins is that an unknown version is refused rather than
        // read as version 0, and that claim does not depend on which byte
        // stands in. The versions themselves are pinned by
        // `tagged_tests::a_tagged_body_cannot_be_read_as_another_layout` and
        // the activation tests in `config`.
        let body = encode_element(&v1(vec![0u8; 256], None).encoded());
        let bad = encode_list(&[encode_byte(0x5), body]);
        assert_eq!(
            BlockHeaderExtension::from_encoded(&bad),
            Err(ExtensionError::UnknownVersion(0x5))
        );
    }

    #[test]
    fn a_non_pair_is_refused() {
        let only_one = encode_list(&[encode_byte(0x1)]);
        assert_eq!(BlockHeaderExtension::from_encoded(&only_one), Err(ExtensionError::NotAPair));
    }

    /// rskj `decodeMalformedRLPThrows`
    #[test]
    fn malformed_bytes_are_refused_rather_than_panicking() {
        for junk in [&b""[..], &b"\xff\xff\xff"[..], &b"not rlp at all"[..]] {
            assert!(BlockHeaderExtension::from_encoded(junk).is_err(), "junk: {junk:?}");
        }
    }

    // ---- the header's commitment -------------------------------------------

    /// A header carries `RLP([version, hash])` where its bloom would be, and
    /// that round-trips into the two things needed to validate a body.
    #[test]
    fn a_commitment_round_trips_from_the_header_slot() {
        for e in [
            v1(bloom(&[1, 2]), Some(vec![4, 8])),
            v2(bloom(&[3]), None, Some(vec![0xEE; 5])),
        ] {
            let c = ExtensionCommitment::from_extension_data(&e.create_extension_data()).unwrap();
            assert_eq!(c.version, e.version());
            assert_eq!(c.hash, e.hash());
            assert!(c.matches(&e));
        }
    }

    /// The version is checked as well as the hash. After RSKIP-535 the two
    /// versions have different field layouts, so a body parsed at the wrong
    /// version reads `base_event` where `edges` should be.
    #[test]
    fn a_commitment_rejects_the_right_body_under_the_wrong_version() {
        let body = v1(bloom(&[1]), None);
        let mut c = ExtensionCommitment::from_extension_data(&body.create_extension_data()).unwrap();
        c.version = 0x2;
        assert!(!c.matches(&body), "version must be checked, not just the hash");
    }

    #[test]
    fn a_commitment_rejects_a_tampered_body() {
        let real = v1(bloom(&[1, 2, 3]), Some(vec![2]));
        let c = ExtensionCommitment::from_extension_data(&real.create_extension_data()).unwrap();
        let tampered = v1(bloom(&[1, 2, 3]), Some(vec![3]));
        assert!(!c.matches(&tampered));
    }

    #[test]
    fn a_commitment_refuses_a_version_it_does_not_know() {
        let bad = encode_list(&[encode_byte(0x5), encode_element(&[0u8; 32])]);
        assert_eq!(
            ExtensionCommitment::from_extension_data(&bad),
            Err(ExtensionError::UnknownVersion(0x5))
        );
    }

    #[test]
    fn a_commitment_refuses_a_hash_that_is_not_32_bytes() {
        let bad = encode_list(&[encode_byte(0x1), encode_element(&[0u8; 31])]);
        assert_eq!(
            ExtensionCommitment::from_extension_data(&bad),
            Err(ExtensionError::Malformed)
        );
    }

    // ---- the encoding detail most likely to be got wrong -------------------

    /// rskj packs edges as **little-endian** shorts before RLP-encoding them.
    /// Everything else in RLP is big-endian, so a reader following the usual
    /// convention computes a different commitment and therefore a different
    /// block hash. Pinned explicitly.
    #[test]
    fn edges_are_packed_little_endian() {
        let packed = shorts_to_rlp(&[0x0102, 0x0304]);
        // RLP element header for 4 bytes, then the shorts, low byte first.
        assert_eq!(packed, vec![0x84, 0x02, 0x01, 0x04, 0x03]);
        assert_eq!(rlp_to_shorts(&packed[1..]), vec![0x0102, 0x0304]);
    }

    /// An empty edge list is not the same as no edge list: rskj omits the
    /// element for `null` and emits an empty one for `short[0]`, which are
    /// different bytes and so different commitments.
    #[test]
    fn empty_edges_and_absent_edges_are_different_commitments() {
        let absent = v1(vec![0u8; 256], None);
        let empty = v1(vec![0u8; 256], Some(vec![]));
        assert_ne!(absent.encoded(), empty.encoded());
        assert_ne!(absent.hash(), empty.hash());
    }

    // ---- V3: the MMR root ---------------------------------------------------

    const ROOT: B256 = B256::new([0x5au8; 32]);

    fn v3(
        logs_bloom: Vec<u8>,
        edges: Option<Vec<i16>>,
        base_event: Option<Vec<u8>>,
        mmr_root: B256,
    ) -> BlockHeaderExtension {
        BlockHeaderExtension::V3 { logs_bloom, edges, base_event, mmr_root }
    }

    /// The field order the RSKIP states: `RLP(logsBloom, mmrRoot, baseEvent,
    /// edges)`. Read back off the encoding by position rather than compared
    /// against what the encoder produced, so the test fails if the order
    /// changes even though both sides changed together.
    #[test]
    fn a_v3_body_carries_the_root_between_the_bloom_and_the_base_event() {
        let b = bloom(&[9, 9]);
        let e = v3(b.clone(), Some(EDGES.to_vec()), Some(vec![7, 7]), ROOT);
        let items = decode_list_items(&e.encoded()).unwrap();
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], b);
        assert_eq!(items[1], ROOT.as_slice());
        assert_eq!(items[2], vec![7, 7]);
        assert_eq!(rlp_to_shorts(&items[3]), EDGES.to_vec());
    }

    /// The bloom is hashed into the commitment and the root is not: the root
    /// is already a digest, so hashing it again would only add a preimage the
    /// verifier would then have to be sent.
    #[test]
    fn the_commitment_hashes_the_bloom_and_carries_the_root_raw() {
        let b = bloom(&[1]);
        let e = v3(b.clone(), None, Some(vec![]), ROOT);
        let items = decode_list_items(&e.encoded_for_hash()).unwrap();
        assert_eq!(items[0], keccak256(&b).as_slice());
        assert_eq!(items[1], ROOT.as_slice());
    }

    /// The root is bound by the commitment, which is the whole point of
    /// putting it there.
    #[test]
    fn changing_the_root_changes_the_commitment() {
        let b = bloom(&[2]);
        let one = v3(b.clone(), None, Some(vec![]), ROOT);
        let other = v3(b, None, Some(vec![]), B256::new([0x5bu8; 32]));
        assert_ne!(one.hash(), other.hash());
    }

    #[test]
    fn a_v3_body_survives_a_round_trip_with_and_without_edges() {
        for edges in [None, Some(EDGES.to_vec())] {
            let e = v3(bloom(&[3]), edges, Some(vec![4, 5]), ROOT);
            let back = BlockHeaderExtension::from_encoded(&e.to_encoded()).unwrap();
            assert_eq!(back, e);
            assert_eq!(back.mmr_root(), Some(ROOT));
            assert_eq!(back.version(), 0x3);
        }
    }

    /// The versions without the field answer `None` rather than a zero root,
    /// so "no commitment" and "a commitment of zero" stay distinguishable --
    /// the activation block's root is 32 zero bytes.
    #[test]
    fn only_v3_has_a_root() {
        assert_eq!(v1(bloom(&[]), None).mmr_root(), None);
        assert_eq!(v2(bloom(&[]), None, None).mmr_root(), None);
        assert_eq!(v3(bloom(&[]), None, None, B256::ZERO).mmr_root(), Some(B256::ZERO));
    }

    /// A root that is not 32 bytes is a body laid out for another version.
    /// Reading it as a root would produce a commitment nothing reproduces.
    #[test]
    fn a_root_that_is_not_thirty_two_bytes_is_refused() {
        let body = encode_list(&[
            encode_element(&bloom(&[1])),
            encode_element(&[0u8; 31]),
            encode_element(&[]),
        ]);
        let encoded = encode_list(&[encode_byte(0x3), encode_element(&body)]);
        assert_eq!(
            BlockHeaderExtension::from_encoded(&encoded),
            Err(ExtensionError::Malformed)
        );
    }

    /// A V2 body offered as version 3 is one element short, and is refused
    /// rather than read with the root taken from the base event's slot.
    #[test]
    fn a_v2_body_is_not_a_v3_body() {
        let v2body = v2(bloom(&[1]), None, Some(vec![8])).encoded();
        let encoded = encode_list(&[encode_byte(0x3), encode_element(&v2body)]);
        assert_eq!(
            BlockHeaderExtension::from_encoded(&encoded),
            Err(ExtensionError::Malformed)
        );
    }

    #[test]
    fn a_header_slot_naming_version_three_parses() {
        let e = v3(bloom(&[6]), None, Some(vec![]), ROOT);
        let c = ExtensionCommitment::from_extension_data(&e.create_extension_data()).unwrap();
        assert_eq!(c.version, 0x3);
        assert!(c.matches(&e));
    }
}

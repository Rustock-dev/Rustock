//! A [`BlockSource`](crate::block_source::BlockSource) backed by rskj's own database.
//!
//! rskj's block database is two halves that age differently. The blocks are
//! keyed by hash and hold `RLP[header, txs, ommers]`, which Rust has decoded
//! for a while -- the node already reads them to reuse a local chain instead
//! of refetching bodies from peers. The mapping from a **height** to the hash
//! at it lives in a MapDB file, which is a Java B-tree of Java-serialised
//! values and is not readable from here at any sensible cost.
//!
//! So the height side is not read from MapDB at all. rskj exports it
//! (`ExportBlocksIndex`) to a flat file this seeks into: 600 MB rather than
//! 4.6 GB, and an array rather than a tree.
//!
//! What that buys is a replay against a database that is already on disk. The
//! alternative was converting 30 GB of blocks into rustock's own format first,
//! which is the same data written twice.
//!
//! # What it cannot answer
//!
//! **Receipts.** rskj keeps them in a separate database that this does not
//! open, so [`receipts`](BlockSource::receipts) is always `None`. Nothing on
//! the replay path asks; a caller that does will see the absence rather than a
//! wrong answer.
//!
//! **Every hash at a height.** The export keeps the main-chain block only, so
//! [`hashes_at_height`](BlockSource::hashes_at_height) returns at most one.
//! Ommer *validation* is unaffected, because an ommer is looked up by hash and
//! rskj stores non-canonical blocks under their hashes like any other.
//!
//! **Cumulative difficulty off the main chain.** It is recorded per height, so
//! a hash that is not canonical at its own height has none.

use crate::block_source::BlockSource;
use alloy_primitives::{B256, U256};
use alloy_rlp::Decodable;
use anyhow::{anyhow, bail, Context, Result};
use rustock_core::{Block, Header, Receipt, Transaction};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Mutex;

const MAGIC: &[u8; 8] = b"RSKJIDX2";
const HEADER_LEN: u64 = 32;
const HASH_LEN: usize = 32;
const WORK_LEN: usize = 32;
const RECORD_LEN: usize = HASH_LEN + WORK_LEN;

/// How many decoded headers to keep.
///
/// The fork-detection rule reads 449 ancestor headers for a single block, and
/// every one of them costs a RocksDB lookup plus an RLP decode of the whole
/// block -- transactions included, only to throw them away. A few thousand
/// entries turn that walk into one decode per block rather than 449.
const HEADER_CACHE: usize = 4096;

pub struct RskjBlockSource {
    blocks: rocksdb::DB,
    /// Seeked, not mapped: a memory map would be simpler but this has to build
    /// on every platform the workspace tests on.
    index: Mutex<File>,
    first_height: u64,
    heights: u64,
    headers: Mutex<lru::LruCache<B256, Header>>,
}

impl RskjBlockSource {
    /// `blocks_dir` is rskj's `database/blocks`; `index_path` is what
    /// `ExportBlocksIndex` wrote from the MapDB index beside it.
    pub fn open(blocks_dir: &Path, index_path: &Path) -> Result<Self> {
        let mut opts = rocksdb::Options::default();
        opts.create_if_missing(false);
        let blocks = rocksdb::DB::open_for_read_only(&opts, blocks_dir, false)
            .with_context(|| format!("opening rskj blocks at {}", blocks_dir.display()))?;

        let mut index = File::open(index_path)
            .with_context(|| format!("opening the exported index {}", index_path.display()))?;
        let mut head = [0u8; HEADER_LEN as usize];
        index.read_exact(&mut head).context("the index is shorter than its header")?;
        if &head[0..8] != MAGIC {
            bail!(
                "{} is not an RSKJIDX2 index (magic {:?}); regenerate it with ExportBlocksIndex",
                index_path.display(),
                String::from_utf8_lossy(&head[0..8])
            );
        }
        let first_height = u64::from_be_bytes(head[8..16].try_into().unwrap());
        let heights = u64::from_be_bytes(head[16..24].try_into().unwrap());

        let expected = HEADER_LEN + heights * RECORD_LEN as u64;
        let actual = index.metadata()?.len();
        if actual != expected {
            bail!(
                "{} claims {heights} height(s), which needs {expected} bytes, but is {actual}",
                index_path.display()
            );
        }

        Ok(Self {
            blocks,
            index: Mutex::new(index),
            first_height,
            heights,
            headers: Mutex::new(lru::LruCache::new(
                NonZeroUsize::new(HEADER_CACHE).expect("non-zero"),
            )),
        })
    }

    /// The hash and cumulative difficulty recorded for `number`, if any.
    fn record(&self, number: u64) -> Result<Option<(B256, U256)>> {
        if number < self.first_height || number >= self.first_height + self.heights {
            return Ok(None);
        }
        let at = HEADER_LEN + (number - self.first_height) * RECORD_LEN as u64;
        let mut buf = [0u8; RECORD_LEN];
        {
            let mut f = self.index.lock().map_err(|_| anyhow!("index lock poisoned"))?;
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut buf)?;
        }
        // All zeros is "no main-chain block here", which keeps the file a flat
        // array; a real hash is never zero.
        if buf.iter().all(|b| *b == 0) {
            return Ok(None);
        }
        Ok(Some((
            B256::from_slice(&buf[..HASH_LEN]),
            U256::from_be_slice(&buf[HASH_LEN..]),
        )))
    }

    fn block(&self, hash: B256) -> Result<Option<Block>> {
        let Some(raw) = self.blocks.get(hash.as_slice())? else { return Ok(None) };
        let block = Block::decode(&mut &raw[..])
            .map_err(|e| anyhow!("decoding rskj block {hash:?}: {e}"))?;
        Ok(Some(block))
    }
}

impl BlockSource for RskjBlockSource {
    fn canonical_hash(&self, number: u64) -> Result<Option<B256>> {
        Ok(self.record(number)?.map(|(h, _)| h))
    }

    fn header(&self, hash: B256) -> Result<Option<Header>> {
        if let Some(h) = self
            .headers
            .lock()
            .map_err(|_| anyhow!("header cache poisoned"))?
            .get(&hash)
        {
            return Ok(Some(h.clone()));
        }
        let Some(block) = self.block(hash)? else { return Ok(None) };
        let header = block.header;
        self.headers
            .lock()
            .map_err(|_| anyhow!("header cache poisoned"))?
            .put(hash, header.clone());
        Ok(Some(header))
    }

    fn body(&self, hash: B256) -> Result<Option<(Vec<Transaction>, Vec<Header>)>> {
        Ok(self.block(hash)?.map(|b| (b.transactions, b.ommers)))
    }

    fn uncles(&self, hash: B256) -> Result<Option<Vec<Header>>> {
        Ok(self.block(hash)?.map(|b| b.ommers))
    }

    /// Always `None`: rskj's receipts live in a database this does not open.
    fn receipts(&self, _hash: B256) -> Result<Option<Vec<Receipt>>> {
        Ok(None)
    }

    fn has_block(&self, hash: B256) -> Result<bool> {
        Ok(self.blocks.get(hash.as_slice())?.is_some())
    }

    /// At most the main-chain block. See the note on the module.
    fn hashes_at_height(&self, number: u64) -> Result<Vec<B256>> {
        Ok(self.record(number)?.map(|(h, _)| vec![h]).unwrap_or_default())
    }

    /// Recorded per height, so this answers for a block that is canonical at
    /// its own height and not otherwise.
    fn total_difficulty(&self, hash: B256) -> Result<Option<U256>> {
        let Some(header) = self.header(hash)? else { return Ok(None) };
        match self.record(header.number)? {
            Some((canonical, work)) if canonical == hash => Ok(Some(work)),
            _ => Ok(None),
        }
    }
}

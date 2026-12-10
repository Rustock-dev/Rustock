//! Read-only access to an rskj `unitrie` database.
//!
//! rskj keeps its trie in a plain key-value RocksDB -- node hash to node
//! message, in the **default** column family. This crate's own
//! [`RocksDbTrieStore`](crate::RocksDbTrieStore) uses a named one
//! (`trie_nodes`), so it cannot open an rskj database at all: the column
//! family it wants is not there.
//!
//! The node encoding itself is shared. Both clients read the same segbuild
//! chunks, so a node written by one is read by the other; only the container
//! differs. That makes an rskj database usable as a repair source for state
//! this project's own stores no longer hold -- in particular the pre-unitrie
//! era, which the archival trie here begins above.
//!
//! Read-only on purpose. This is somebody else's database, opened to copy out
//! of, and a write path would be a way to corrupt it by accident.

use rocksdb::{Options, DB};
use rustock_trie::TrieStore;
use std::path::Path;
use std::sync::Arc;

pub struct RskjTrieStore {
    db: Arc<DB>,
}

impl RskjTrieStore {
    /// Opens an rskj `unitrie` directory read-only.
    ///
    /// Read-only in RocksDB's sense as well as this type's: no LOCK is taken,
    /// so the database can be open elsewhere at the same time.
    pub fn open_read_only<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let opts = Options::default();
        let db = DB::open_for_read_only(&opts, path.as_ref(), false).map_err(|e| {
            anyhow::anyhow!(
                "Failed to open the rskj trie at {}: {e}. It must be the `unitrie` \
                 directory itself, not the database directory above it.",
                path.as_ref().display()
            )
        })?;
        Ok(Self { db: Arc::new(db) })
    }
}

impl RskjTrieStore {
    /// The first `n` keys, with their value sizes. For telling one database's
    /// keying from another's when a lookup that should succeed does not.
    pub fn sample(&self, n: usize) -> Vec<(Vec<u8>, usize)> {
        self.db
            .iterator(rocksdb::IteratorMode::Start)
            .filter_map(|r| r.ok())
            .take(n)
            .map(|(k, v)| (k.to_vec(), v.len()))
            .collect()
    }

    /// How many entries, counted by walking. Only for small databases or
    /// patience.
    pub fn count(&self, cap: usize) -> usize {
        self.db.iterator(rocksdb::IteratorMode::Start).take(cap).count()
    }
}

impl TrieStore for RskjTrieStore {
    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.db.get(key).ok().flatten()
    }

    /// Refused rather than ignored: a silent no-op write would let a caller
    /// believe it had repaired this store.
    fn put(&self, _key: &[u8], _value: &[u8]) {
        panic!("the rskj trie is opened read-only; it is a source, not a destination");
    }
}

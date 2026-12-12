//! Which trie key the current walk is resolving.
//!
//! A trie store is addressed by node hash, so a store that cannot serve a node
//! knows *what* is missing and not *what for*. The question a human asks next
//! is always the second one: a node hash identifies nothing, while the key
//! being walked names an account, a storage cell, or a Bridge field, and that
//! is what tells a damaged segment from a client reading state another client
//! never read.
//!
//! The reference keeps the same thing for the same reason
//! (`co.rsk.trie.TrieReadContext`). It is a thread-local rather than a
//! parameter because the store sits several layers below the caller that knows
//! the key, and threading it through every one of them would change signatures
//! that have nothing to do with diagnostics.
//!
//! Scoped, never set-and-forget: [`with_key`] restores whatever was there
//! before, so a nested walk cannot leave a stale key behind for the next
//! reader.

use std::cell::RefCell;

thread_local! {
    static CURRENT_KEY: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// Runs `f` with `key` recorded as the key this thread is resolving.
pub fn with_key<T>(key: &[u8], f: impl FnOnce() -> T) -> T {
    let previous = CURRENT_KEY.with(|c| c.borrow_mut().replace(key.to_vec()));
    let out = f();
    CURRENT_KEY.with(|c| *c.borrow_mut() = previous);
    out
}

/// The key this thread is resolving, if it is inside a [`with_key`] scope.
pub fn current_key() -> Option<Vec<u8>> {
    CURRENT_KEY.with(|c| c.borrow().clone())
}

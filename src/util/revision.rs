//! Revisions of the stores, handed out process-wide rather than per store: a store that is
//! loaded anew replaces the old one as a whole, so a counter kept in the store would give
//! its successor the number of the store it replaces, and a cache of that store would
//! outlive it.

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A number no revision of any store had before.
pub(crate) fn next() -> u64 {
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

//! A small expiring cache shared by the OAuth and App Store Connect token sources.
//!
//! Native builds are multi-threaded (an axum server), so the map sits behind a `Mutex` and the
//! cache is `Send + Sync`. A Worker is single-threaded, so on wasm32 it sits behind a `RefCell`
//! and stays `!Sync`, which is what the runtime expects. Both are cheap to clone: the handles share
//! one map.

use std::collections::HashMap;

/// At most this many credentials are cached. A Worker may serve many apps; the eviction rule keeps
/// the cache bounded without a background task.
const MAX_ENTRIES: usize = 128;

struct Entry<V> {
    value: V,
    /// Seconds since the Unix epoch; `now < expires_at` means the entry is still usable.
    expires_at: i64,
}

impl<V> Entry<V> {
    fn is_valid(&self, now: i64) -> bool {
        now < self.expires_at
    }
}

struct Inner<V> {
    entries: HashMap<String, Entry<V>>,
}

impl<V> Inner<V> {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }

    /// Inserts one value, evicting the entry that expires soonest when the map is full. A value
    /// that would expire before every cached one is not worth storing.
    fn insert(&mut self, key: String, value: V, expires_at: i64) {
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_ENTRIES {
            let Some(soonest) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.expires_at)
                .map(|(key, entry)| (key.clone(), entry.expires_at))
            else {
                return;
            };
            if expires_at <= soonest.1 {
                return;
            }
            self.entries.remove(&soonest.0);
        }
        self.entries.insert(key, Entry { value, expires_at });
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct ExpiringCache<V> {
    inner: std::sync::Arc<std::sync::Mutex<Inner<V>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<V> Default for ExpiringCache<V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<V> ExpiringCache<V> {
    pub(crate) fn new() -> Self {
        Self {
            inner: std::sync::Arc::new(std::sync::Mutex::new(Inner::new())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<V>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub(crate) struct ExpiringCache<V> {
    inner: std::rc::Rc<std::cell::RefCell<Inner<V>>>,
}

#[cfg(target_arch = "wasm32")]
impl<V> Default for ExpiringCache<V> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_arch = "wasm32")]
impl<V> ExpiringCache<V> {
    pub(crate) fn new() -> Self {
        Self {
            inner: std::rc::Rc::new(std::cell::RefCell::new(Inner::new())),
        }
    }
}

impl<V: Clone> ExpiringCache<V> {
    /// The fresh value of `key`, or `None` when it is absent or expired at `now`.
    pub(crate) fn get(&self, key: &str, now: i64) -> Option<V> {
        #[cfg(not(target_arch = "wasm32"))]
        let mut inner = self.lock();
        #[cfg(target_arch = "wasm32")]
        let mut inner = self.inner.borrow_mut();
        match inner.entries.get(key) {
            Some(entry) if entry.is_valid(now) => Some(entry.value.clone()),
            Some(_) => {
                inner.entries.remove(key);
                None
            }
            None => None,
        }
    }

    pub(crate) fn insert(&self, key: String, value: V, expires_at: i64) {
        #[cfg(not(target_arch = "wasm32"))]
        let mut inner = self.lock();
        #[cfg(target_arch = "wasm32")]
        let mut inner = self.inner.borrow_mut();
        inner.insert(key, value, expires_at);
    }

    pub(crate) fn remove(&self, key: &str) {
        #[cfg(not(target_arch = "wasm32"))]
        let mut inner = self.lock();
        #[cfg(target_arch = "wasm32")]
        let mut inner = self.inner.borrow_mut();
        inner.entries.remove(key);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        #[cfg(not(target_arch = "wasm32"))]
        let inner = self.lock();
        #[cfg(target_arch = "wasm32")]
        let inner = self.inner.borrow();
        inner.entries.len()
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_usable_strictly_before_its_expiry() {
        let cache = ExpiringCache::new();
        cache.insert("key".to_owned(), "value", 100);
        assert_eq!(cache.get("key", 99), Some("value"));
        assert_eq!(cache.get("key", 100), None);
        assert!(cache.is_empty(), "an expired entry is removed on read");
        assert_eq!(cache.get("key", 0), None);
    }

    #[test]
    fn the_map_is_bounded_and_drops_the_soonest_expiry() {
        let cache = ExpiringCache::new();
        for index in 0..MAX_ENTRIES {
            cache.insert(
                format!("key-{index}"),
                index,
                i64::from(index as i32) + 1_000,
            );
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        cache.insert("late".to_owned(), MAX_ENTRIES, 2_000);
        assert_eq!(cache.len(), MAX_ENTRIES);
        assert_eq!(
            cache.get("key-0", 0),
            None,
            "the entry with the soonest expiry was evicted"
        );
        assert_eq!(cache.get("late", 0), Some(MAX_ENTRIES));
        // A value that expires before every cached one is not worth storing.
        cache.insert("already-old".to_owned(), MAX_ENTRIES, 1);
        assert_eq!(cache.get("already-old", 0), None);
        assert_eq!(cache.len(), MAX_ENTRIES);
    }

    #[test]
    fn clones_share_one_map() {
        let cache: ExpiringCache<String> = ExpiringCache::new();
        let clone = cache.clone();
        cache.insert("key".to_owned(), "value".to_owned(), 100);
        assert_eq!(clone.get("key", 0).as_deref(), Some("value"));
        clone.remove("key");
        assert_eq!(cache.get("key", 0), None);
    }
}

use std::collections::HashMap;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::types::Caller;

pub(crate) const CHECK_CACHE_TTL: Duration = Duration::from_secs(5);
pub(crate) const CHECK_CACHE_MAX_ENTRIES: usize = 256;

#[derive(Debug, Clone)]
struct CachedCaller {
    caller: Caller,
    expires_at: Instant,
}

#[derive(Debug)]
pub(crate) struct CheckCache {
    entries: HashMap<[u8; 32], CachedCaller>,
    ttl: Duration,
}

impl Default for CheckCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            ttl: CHECK_CACHE_TTL,
        }
    }
}

impl CheckCache {
    pub(crate) fn key(
        base_url: &str,
        fingerprint: Option<&serde_json::Value>,
        bearer_secret: &str,
    ) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(base_url.as_bytes());
        hasher.update([0]);
        hasher.update(b"docket");
        hasher.update([0]);
        if let Some(fp) = fingerprint {
            hasher.update([1]);
            hasher.update(fp.to_string().as_bytes());
        } else {
            hasher.update([0]);
        }
        hasher.update([0]);
        hasher.update(bearer_secret.as_bytes());
        hasher.finalize().into()
    }

    #[cfg(test)]
    pub(crate) fn set_ttl(&mut self, ttl: Duration) {
        self.ttl = ttl;
    }

    pub(crate) fn get(&mut self, key: &[u8; 32], now: Instant) -> Option<Caller> {
        let entry = self.entries.get(key)?;
        if now < entry.expires_at {
            Some(entry.caller.clone())
        } else {
            self.entries.remove(key);
            None
        }
    }

    pub(crate) fn insert(&mut self, key: [u8; 32], caller: Caller, now: Instant) {
        if self.entries.len() >= CHECK_CACHE_MAX_ENTRIES {
            self.entries.retain(|_, v| now < v.expires_at);
            if self.entries.len() >= CHECK_CACHE_MAX_ENTRIES {
                self.entries.clear();
            }
        }
        self.entries.insert(
            key,
            CachedCaller {
                caller,
                expires_at: now + self.ttl,
            },
        );
    }

    pub(crate) fn invalidate_key(&mut self, key: &[u8; 32]) {
        self.entries.remove(key);
    }

    pub(crate) fn invalidate_badge(&mut self, badge_id: &str) {
        self.entries
            .retain(|_, entry| entry.caller.badge.as_str() != badge_id);
    }

    pub(crate) fn invalidate_all(&mut self) {
        self.entries.clear();
    }
}

//! Debounced single-flight episode stream prefetch engine.
//!
//! Quietly pre-resolves the focused episode's stream & subtitle ladder after cursor
//! focus settles on the Detail screen for >= 750 ms so pressing Play (`[Enter]` / `[p]`)
//! opens near-instantly.
//!
//! Automatically skips when:
//! - Network mode is `UltraSaver` (Data Saver)
//! - Playback is already active or a modal/overlay is open
//! - The episode is already saved offline in the vault
//! - A prefetch is already in-flight (strict single-flight) or inside a 60s retry cooldown.

use crate::api::subtitles::StreamInfo;
use crate::config::NetworkMode;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const PREFETCH_DEBOUNCE: Duration = Duration::from_millis(750);
pub const PREFETCH_TTL: Duration = Duration::from_secs(300);
pub const PREFETCH_COOLDOWN: Duration = Duration::from_secs(60);
pub const PREFETCH_MAX_ENTRIES: usize = 12;

pub type PrefetchKey = (i64, u32, bool);

#[derive(Debug, Clone)]
struct CachedStreamEntry {
    info: StreamInfo,
    cached_at: Instant,
}

/// Bounded TTL cache & single-flight debounce coordinator for focused episode stream prefetch.
#[derive(Debug, Default)]
pub struct EpisodePrefetchState {
    cache: HashMap<PrefetchKey, CachedStreamEntry>,
    focus_key: Option<PrefetchKey>,
    focus_since: Option<Instant>,
    pub in_flight: Option<PrefetchKey>,
    cooldowns: HashMap<PrefetchKey, Instant>,
}

impl EpisodePrefetchState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a fresh cached `StreamInfo` if still within `PREFETCH_TTL`.
    pub fn get_fresh(&self, key: PrefetchKey, now: Instant) -> Option<StreamInfo> {
        let entry = self.cache.get(&key)?;
        if now.duration_since(entry.cached_at) <= PREFETCH_TTL {
            Some(entry.info.clone())
        } else {
            None
        }
    }

    /// Insert a resolved `StreamInfo` into the bounded cache and clear any cooldown for `key`.
    pub fn insert(&mut self, key: PrefetchKey, info: StreamInfo, now: Instant) {
        self.cooldowns.remove(&key);
        if self.cache.len() >= PREFETCH_MAX_ENTRIES && !self.cache.contains_key(&key) {
            if let Some(oldest_key) = self
                .cache
                .iter()
                .min_by_key(|(_, v)| v.cached_at)
                .map(|(k, _)| *k)
            {
                self.cache.remove(&oldest_key);
            }
        }
        self.cache.insert(key, CachedStreamEntry { info, cached_at: now });
    }

    /// Remove any cached entry and cooldown for `key` (used by `[r] Retry`).
    pub fn invalidate(&mut self, key: PrefetchKey) {
        self.cache.remove(&key);
        self.cooldowns.remove(&key);
    }

    /// Mark an in-flight prefetch as finished; applies retry cooldown if `succeeded` is false.
    pub fn finish(&mut self, key: PrefetchKey, succeeded: bool, now: Instant) {
        if self.in_flight == Some(key) {
            self.in_flight = None;
        }
        if !succeeded {
            self.cooldowns.insert(key, now);
        }
    }

    /// Update focused episode target and return `Some(key)` when debounce settles and
    /// all eligibility guards pass.
    #[allow(clippy::too_many_arguments)]
    pub fn poll_due(
        &mut self,
        candidate: Option<PrefetchKey>,
        now: Instant,
        network_mode: NetworkMode,
        playback_active: bool,
        overlay_blocking: bool,
        is_offline: bool,
    ) -> Option<PrefetchKey> {
        let Some(key) = candidate else {
            self.focus_key = None;
            self.focus_since = None;
            return None;
        };

        if self.focus_key != Some(key) {
            self.focus_key = Some(key);
            self.focus_since = Some(now);
            return None;
        }

        if network_mode == NetworkMode::UltraSaver
            || playback_active
            || overlay_blocking
            || is_offline
            || self.in_flight.is_some()
        {
            return None;
        }

        if self.get_fresh(key, now).is_some() {
            return None;
        }

        if let Some(cd_at) = self.cooldowns.get(&key) {
            if now.duration_since(*cd_at) < PREFETCH_COOLDOWN {
                return None;
            }
        }

        let settled = self
            .focus_since
            .is_some_and(|since| now.duration_since(since) >= PREFETCH_DEBOUNCE);
        if settled {
            self.in_flight = Some(key);
            Some(key)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_debounce_single_flight_and_guards() {
        let mut pf = EpisodePrefetchState::new();
        let t0 = Instant::now();
        let key = (101, 1, false);

        // First observation starts debounce timer
        assert_eq!(pf.poll_due(Some(key), t0, NetworkMode::Normal, false, false, false), None);
        // Before 750ms -> not due
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_millis(500), NetworkMode::Normal, false, false, false),
            None
        );
        // UltraSaver skips
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_millis(800), NetworkMode::UltraSaver, false, false, false),
            None
        );
        // Offline skips
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_millis(800), NetworkMode::Normal, false, false, true),
            None
        );
        // Eligible after 750ms -> fires once and locks single-flight
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_millis(800), NetworkMode::Normal, false, false, false),
            Some(key)
        );
        assert_eq!(pf.in_flight, Some(key));
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_millis(900), NetworkMode::Normal, false, false, false),
            None
        );

        // Failed prefetch enforces 60s cooldown
        pf.finish(key, false, t0 + Duration::from_secs(1));
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_secs(10), NetworkMode::Normal, false, false, false),
            None
        );
        // After cooldown expires -> eligible again
        assert_eq!(
            pf.poll_due(Some(key), t0 + Duration::from_secs(62), NetworkMode::Normal, false, false, false),
            Some(key)
        );
    }

    #[test]
    fn test_bounded_cache_eviction_and_hit() {
        let mut pf = EpisodePrefetchState::new();
        let t0 = Instant::now();
        for i in 0..(PREFETCH_MAX_ENTRIES + 3) {
            pf.insert((i as i64, 1, false), StreamInfo::fallback(), t0 + Duration::from_millis(i as u64));
        }
        assert_eq!(pf.cache.len(), PREFETCH_MAX_ENTRIES);
        assert!(pf.get_fresh((0, 1, false), t0 + Duration::from_secs(1)).is_none());
        assert!(pf
            .get_fresh(((PREFETCH_MAX_ENTRIES + 2) as i64, 1, false), t0 + Duration::from_secs(1))
            .is_some());
    }
}

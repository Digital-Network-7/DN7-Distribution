//! Shared, process-local token buckets for the public metadata endpoints.
use crate::{
    proxy::limit_key,
    store::{INTERNAL, Result, Settings},
};
use hashlink::LruCache;
use std::{
    hash::{BuildHasher, RandomState},
    net::IpAddr,
    sync::{Arc, Mutex},
};
use tokio::time::Instant;

// One token in nanounits. Fractional refills survive repeated requests.
const TOKEN: u128 = 1_000_000_000;
const SHARDS: usize = 16;
const MAX_SOURCES: usize = 65_536;

#[derive(Clone, Copy)]
struct Bucket {
    last: Instant,
    debt: u128,
}

impl Bucket {
    fn empty_debt() -> Self {
        Self {
            last: Instant::now(),
            debt: 0,
        }
    }

    fn spend(self, now: Instant, rate: u32, capacity: u32) -> Option<Self> {
        let refill = now.duration_since(self.last).as_nanos() * u128::from(rate);
        let debt = self.debt.saturating_sub(refill) + TOKEN;
        (debt <= TOKEN * u128::from(capacity)).then_some(Self { last: now, debt })
    }
}

struct Global {
    rate: u32,
    bucket: Mutex<Bucket>,
}

struct Clients {
    rate: u32,
    burst: u32,
    hash: RandomState,
    shards: [Mutex<LruCache<IpAddr, Bucket>>; SHARDS],
}

pub(crate) struct ApiLimits {
    global: Option<Arc<Global>>,
    clients: Option<Arc<Clients>>,
}

impl ApiLimits {
    // Catalog refreshes must not refill either budget. Replace only the bucket
    // group whose configuration changed, together with the new snapshot.
    pub fn new(s: &Settings, previous: Option<&Self>) -> Self {
        let global = (s.api_rps != 0).then(|| {
            previous
                .and_then(|p| p.global.as_ref())
                .filter(|g| g.rate == s.api_rps)
                .cloned()
                .unwrap_or_else(|| {
                    Arc::new(Global {
                        rate: s.api_rps,
                        bucket: Mutex::new(Bucket::empty_debt()),
                    })
                })
        });
        let clients = (s.api_ip_rps != 0).then(|| {
            previous
                .and_then(|p| p.clients.as_ref())
                .filter(|c| c.rate == s.api_ip_rps && c.burst == s.api_ip_burst)
                .cloned()
                .unwrap_or_else(|| {
                    Arc::new(Clients {
                        rate: s.api_ip_rps,
                        burst: s.api_ip_burst,
                        hash: RandomState::new(),
                        shards: std::array::from_fn(|_| {
                            Mutex::new(LruCache::new(MAX_SOURCES / SHARDS))
                        }),
                    })
                })
        });
        Self { global, clients }
    }

    pub fn allow(&self, ip: IpAddr) -> Result<bool> {
        // Hold only the client's shard by default. Do not charge an IP for a
        // site-wide rejection, or spend a global token on a throttled client.
        let Some(clients) = &self.clients else {
            return self.spend_global();
        };
        let key = limit_key(ip);
        let shard = clients.hash.hash_one(key) as usize % SHARDS;
        let mut buckets = clients.shards[shard].lock().map_err(|_| INTERNAL)?;
        let bucket = buckets
            .peek(&key)
            .copied()
            .unwrap_or_else(Bucket::empty_debt);
        let Some(next) = bucket.spend(Instant::now(), clients.rate, clients.burst) else {
            return Ok(false);
        };
        if !self.spend_global()? {
            return Ok(false);
        }
        buckets.insert(key, next);
        Ok(true)
    }

    fn spend_global(&self) -> Result<bool> {
        let Some(global) = &self.global else {
            return Ok(true);
        };
        let mut bucket = global.bucket.lock().map_err(|_| INTERNAL)?;
        let Some(next) = bucket.spend(Instant::now(), global.rate, global.rate) else {
            return Ok(false);
        };
        *bucket = next;
        Ok(true)
    }

    // The LRU order is the last successful request. Once even an empty
    // bucket would be full again, forgetting that address is safe.
    pub fn prune(&self) {
        let Some(clients) = &self.clients else { return };
        let now = Instant::now();
        for shard in &clients.shards {
            if let Ok(mut buckets) = shard.lock() {
                while buckets.iter().next().is_some_and(|(_, b)| {
                    now.duration_since(b.last).as_nanos() * u128::from(clients.rate)
                        >= TOKEN * u128::from(clients.burst)
                }) {
                    buckets.remove_lru();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{Duration, advance};

    fn ip(last: u8) -> IpAddr {
        [192, 0, 2, last].into()
    }

    #[tokio::test(start_paused = true)]
    async fn default_budget_is_fifty_then_one_per_fifty_ms() {
        let limits = ApiLimits::new(&Settings::default(), None);
        for _ in 0..50 {
            assert!(limits.allow(ip(1)).unwrap());
        }
        assert!(!limits.allow(ip(1)).unwrap());
        assert!(limits.allow(ip(2)).unwrap());
        advance(Duration::from_millis(49)).await;
        assert!(!limits.allow(ip(1)).unwrap());
        advance(Duration::from_millis(1)).await;
        assert!(limits.allow(ip(1)).unwrap());
        assert!(!limits.allow(ip(1)).unwrap());
        advance(Duration::from_secs(1)).await;
        for _ in 0..20 {
            assert!(limits.allow(ip(1)).unwrap());
        }
        assert!(!limits.allow(ip(1)).unwrap());
        advance(Duration::from_secs(3600)).await;
        for _ in 0..50 {
            assert!(limits.allow(ip(1)).unwrap());
        }
        assert!(!limits.allow(ip(1)).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_requests_do_not_spend_the_other_budget() {
        let settings = Settings {
            api_rps: 2,
            api_ip_rps: 1,
            api_ip_burst: 1,
            ..Settings::default()
        };
        let limits = ApiLimits::new(&settings, None);
        assert!(limits.allow(ip(1)).unwrap());
        assert!(!limits.allow(ip(1)).unwrap());
        assert!(limits.allow(ip(2)).unwrap());
        assert!(!limits.allow(ip(3)).unwrap());
        advance(Duration::from_millis(500)).await;
        assert!(limits.allow(ip(3)).unwrap());
        advance(Duration::from_millis(500)).await;
        assert!(limits.allow(ip(1)).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn changing_global_rate_preserves_ip_debt_and_vice_versa() {
        let mut settings = Settings {
            api_ip_burst: 1,
            ..Settings::default()
        };
        let first = ApiLimits::new(&settings, None);
        assert!(first.allow(ip(1)).unwrap());
        settings.api_rps = 1;
        let second = ApiLimits::new(&settings, Some(&first));
        assert!(!second.allow(ip(1)).unwrap());
        assert!(second.allow(ip(2)).unwrap());
        settings.api_ip_rps = 0;
        let third = ApiLimits::new(&settings, Some(&second));
        assert!(!third.allow(ip(3)).unwrap());
        settings.api_rps = 0;
        let off = ApiLimits::new(&settings, Some(&third));
        assert!(off.allow(ip(1)).unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn address_churn_is_bounded_and_keeps_active_clients() {
        let settings = Settings {
            api_ip_burst: 2,
            ..Settings::default()
        };
        let limits = ApiLimits::new(&settings, None);
        let clients = limits.clients.as_ref().unwrap();
        // Fill one shard, touch its oldest address and add one more.
        let slot = |key| clients.hash.hash_one(key) as usize % SHARDS;
        let mut addresses = (1u32..)
            .map(|i| IpAddr::from(i.to_be_bytes()))
            .filter(|addr| slot(*addr) == slot(ip(1)));
        let first = addresses.next().unwrap();
        let second = addresses.next().unwrap();
        assert!(limits.allow(first).unwrap());
        assert!(limits.allow(second).unwrap());
        for key in addresses.by_ref().take(MAX_SOURCES / SHARDS - 2) {
            assert!(limits.allow(key).unwrap());
        }
        assert!(limits.allow(first).unwrap());
        assert!(limits.allow(addresses.next().unwrap()).unwrap());
        assert!(!limits.allow(first).unwrap());
        let shard = clients.shards[slot(first)].lock().unwrap();
        assert_eq!(shard.len(), MAX_SOURCES / SHARDS);
        assert!(!shard.contains_key(&second));
    }

    #[tokio::test(start_paused = true)]
    async fn a_shared_ipv6_prefix_has_one_bucket_and_expires_when_full() {
        let limits = ApiLimits::new(&Settings::default(), None);
        for i in 1..=50 {
            assert!(
                limits
                    .allow(format!("2001:db8::{i}").parse().unwrap())
                    .unwrap()
            );
        }
        assert!(!limits.allow("2001:db8::ffff".parse().unwrap()).unwrap());
        assert!(limits.allow("2001:db8:0:1::1".parse().unwrap()).unwrap());
        let count = || {
            limits
                .clients
                .as_ref()
                .unwrap()
                .shards
                .iter()
                .map(|s| s.lock().unwrap().len())
                .sum::<usize>()
        };
        assert_eq!(count(), 2);
        advance(Duration::from_millis(2499)).await;
        limits.prune();
        assert!(count() > 0);
        advance(Duration::from_secs(3)).await;
        limits.prune();
        assert_eq!(count(), 0);
    }
}

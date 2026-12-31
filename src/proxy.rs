//! Deployment-local IP attribution only. Transport and access rules live in app.rs.
use crate::{config::Server, store::*};
use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, HeaderName, StatusCode},
};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    net::IpAddr,
};

// Quotas use a network identity. Statistics and proxy diagnostics use the host.
pub fn limit_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((v6.to_bits() & (u128::MAX << 64)).into()),
        v4 => v4,
    }
}

const FILE: &str = "trusted-proxy.json";
const LIMIT: u64 = 32 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    enabled: bool,
    trusted_proxies: Vec<String>,
    real_ip_header: String,
}

struct Network {
    address: IpAddr,
    shift: u32,
}

impl Network {
    fn parse(s: &str) -> Option<Self> {
        let (ip, prefix) = s.split_once('/').map_or((s, None), |(ip, n)| (ip, Some(n)));
        let address: IpAddr = ip.parse().ok()?;
        if address.is_unspecified() || address.to_canonical() != address {
            return None;
        }
        let width = if address.is_ipv4() { 32 } else { 128 };
        let bits = match prefix {
            Some(n) if n.bytes().all(|b| b.is_ascii_digit()) => n.parse::<u32>().ok()?,
            Some(_) => return None,
            None => width,
        };
        if !(1..=width).contains(&bits) {
            return None;
        }
        let shift = width - bits;
        // Refuse a host address with a prefix rather than silently widening trust.
        let raw = match address {
            IpAddr::V4(v) => u128::from(v.to_bits()),
            IpAddr::V6(v) => v.to_bits(),
        };
        if (raw >> shift) << shift != raw {
            return None;
        }
        Some(Self { address, shift })
    }
    fn contains(&self, ip: IpAddr) -> bool {
        match (self.address, ip.to_canonical()) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                a.to_bits() >> self.shift == b.to_bits() >> self.shift
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                a.to_bits() >> self.shift == b.to_bits() >> self.shift
            }
            _ => false,
        }
    }
}

// Retain the decision with the request, never in the stored proxy settings.
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Source {
    Disabled,
    Untrusted,
    Missing,
    Invalid,
    Forwarded,
    Unavailable,
}

#[derive(Clone, Copy, Serialize)]
pub struct IpStatus {
    pub client_ip: IpAddr,
    direct_ip: IpAddr,
    source: Source,
}

impl IpStatus {
    pub fn unavailable(peer: IpAddr) -> Self {
        Self {
            client_ip: peer,
            direct_ip: peer,
            source: Source::Unavailable,
        }
    }
}

pub async fn status(Extension(ip): Extension<IpStatus>) -> Json<IpStatus> {
    Json(ip)
}

pub struct Policy {
    options: Options,
    networks: Vec<Network>,
    header: HeaderName,
}
impl Options {
    fn fallback(server: &Server) -> Self {
        Self {
            enabled: server.trusted_proxy.is_some(),
            trusted_proxies: server
                .trusted_proxy
                .iter()
                .map(|ip| ip.to_canonical().to_string())
                .collect(),
            real_ip_header: "X-Real-IP".into(),
        }
    }
    fn load(server: &Server) -> Result<Self> {
        let path = server.data_dir.join(FILE);
        if !path.try_exists()? {
            return Ok(Self::fallback(server));
        }
        let mut bytes = Vec::new();
        existing_file(&path)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(BAD);
        }
        serde_json::from_slice(&bytes).map_err(|_| BAD)
    }
    fn compile(self) -> Result<Policy> {
        let invalid = |text| Error(StatusCode::UNPROCESSABLE_ENTITY, text);
        if self.trusted_proxies.len() > 128 || (self.enabled && self.trusted_proxies.is_empty()) {
            return Err(invalid("proxy_network"));
        }
        let networks = self
            .trusted_proxies
            .iter()
            .map(|n| Network::parse(n).ok_or(invalid("proxy_network")))
            .collect::<Result<Vec<_>>>()?;
        if self.real_ip_header.len() > 80
            || !self
                .real_ip_header
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        {
            return Err(invalid("proxy_header"));
        }
        let header = HeaderName::from_bytes(self.real_ip_header.as_bytes())
            .map_err(|_| invalid("proxy_header"))?;
        Ok(Policy {
            options: self,
            networks,
            header,
        })
    }
}
impl Policy {
    pub fn load(server: &Server) -> Result<Self> {
        Options::load(server)?.compile()
    }
    fn trusts(&self, ip: IpAddr) -> bool {
        self.networks.iter().any(|net| net.contains(ip))
    }
    pub fn resolve(&self, peer: IpAddr, headers: &HeaderMap) -> IpStatus {
        let direct_ip = peer.to_canonical();
        let (client_ip, source) = if !self.options.enabled {
            (direct_ip, Source::Disabled)
        } else if !self.trusts(direct_ip) {
            (direct_ip, Source::Untrusted)
        } else if let Some(ip) = self.forwarded(headers) {
            (ip, Source::Forwarded)
        } else if headers.contains_key(&self.header) {
            (direct_ip, Source::Invalid)
        } else {
            (direct_ip, Source::Missing)
        };
        IpStatus {
            client_ip,
            direct_ip,
            source,
        }
    }
    fn forwarded(&self, headers: &HeaderMap) -> Option<IpAddr> {
        let chain = self.header == "x-forwarded-for";
        let mut hops = Vec::new();
        for value in headers.get_all(&self.header) {
            for part in value.to_str().ok()?.split(',') {
                if hops.len() >= 64 || (!chain && !hops.is_empty()) {
                    return None;
                }
                hops.push(part.trim().parse::<IpAddr>().ok()?.to_canonical());
            }
        }
        let mut client = hops.pop()?;
        // A trusted hop can vouch only for its immediate predecessor.
        while self.trusts(client) {
            let Some(next) = hops.pop() else { break };
            client = next;
        }
        Some(client)
    }
}

pub async fn read(State(s): State<Site>) -> Result<Json<Options>> {
    Ok(Json(s.proxy.read().map_err(|_| INTERNAL)?.options.clone()))
}

pub async fn update(
    State(s): State<Site>,
    axum::Extension(admin): axum::Extension<crate::auth::Admin>,
    Json(options): Json<Options>,
) -> Result<Json<Options>> {
    let policy = options.compile()?;
    let bytes = serde_json::to_vec_pretty(&policy.options).map_err(|_| INTERNAL)?;
    if bytes.len() as u64 > LIMIT {
        return Err(BAD);
    }
    tokio::task::block_in_place(|| {
        let dir = &s.server.data_dir;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        // Serialize publication and the swap so concurrent saves cannot put
        // the running service and the next startup on different policies.
        let mut current = s.proxy.write().map_err(|_| INTERNAL)?;
        s.db(|db| {
            admin.check(db)?;
            crate::store::event(db, &admin.actor(), "proxy_update_requested", "")
        })?;
        file.persist(dir.join(FILE)).map_err(|_| INTERNAL)?;
        *current = policy;
        let saved = current.options.clone();
        drop(current);
        crate::releases::sync_dir(dir)?;
        Ok(Json(saved))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options(header: &str) -> Options {
        Options {
            enabled: true,
            real_ip_header: header.into(),
            trusted_proxies: vec!["192.0.2.0/24".into(), "2001:db8::/32".into()],
        }
    }
    #[test]
    fn chain_stops_at_first_untrusted_hop() {
        let p = options("X-Forwarded-For").compile().unwrap();
        let peer = "192.0.2.9".parse().unwrap();
        let mut h = HeaderMap::new();
        assert_eq!(p.resolve(peer, &h).client_ip, peer);
        h.append(
            "x-forwarded-for",
            "203.0.113.5, 198.51.100.9".parse().unwrap(),
        );
        h.append("x-forwarded-for", "2001:db8::1".parse().unwrap());
        assert_eq!(p.resolve(peer, &h).client_ip.to_string(), "198.51.100.9");
        let direct = "192.0.3.9".parse().unwrap();
        assert_eq!(p.resolve(direct, &h).client_ip, direct);
    }
    #[test]
    fn single_address_and_network_validation() {
        for item in [
            "0.0.0.0/0",
            "::/0",
            "192.0.2.7/24",
            "::1/129",
            "127.0.0.1/33",
        ] {
            assert!(Network::parse(item).is_none());
        }
        for name in ["x-real-ip", "cf-connecting-ip", "x-client-ip"] {
            let p = options(name).compile().unwrap();
            let peer = "2001:db8::1".parse().unwrap();
            let mut h = HeaderMap::new();
            h.append(name, "::ffff:198.51.100.1".parse().unwrap());
            assert_eq!(p.resolve(peer, &h).client_ip.to_string(), "198.51.100.1");
            h.append(name, "198.51.100.2".parse().unwrap());
            assert_eq!(p.resolve(peer, &h).client_ip, peer);
        }
    }
}

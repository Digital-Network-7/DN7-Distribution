use crate::store::*;
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::io::SeekFrom;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use sha2::{Digest, Sha256};

const RANGE_IDLE: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub struct Traffic {
    meter: Mutex<Meter>,
    gates: Mutex<Gates>,
}

#[derive(Default)]
struct Totals {
    bytes: i64,
    downloads: i64,
}

#[derive(Default)]
struct Pending {
    releases: HashMap<Arc<str>, Totals>,
    ips: HashSet<IpAddr>,
}

#[derive(Default)]
struct Meter {
    days: BTreeMap<i64, Pending>,
    fragments: HashMap<(IpAddr, String), Fragments>,
}

struct Fragments {
    touched: Instant,
    spans: Vec<(u64, u64)>,
}

impl Pending {
    fn release(&mut self, id: &Arc<str>) -> &mut Totals {
        self.releases.entry(Arc::clone(id)).or_default()
    }
}

impl Meter {
    // Prefer a local victim so a busy source cannot flush the rest of the table.
    fn make_room(&mut self, ip: IpAddr) {
        const PER_SOURCE: usize = 64;
        const GLOBAL: usize = 4096;
        if self.fragments.len() < PER_SOURCE {
            return;
        }
        let source = crate::proxy::limit_key(ip);
        let local = self
            .fragments
            .iter()
            .filter(|((host, _), _)| crate::proxy::limit_key(*host) == source);
        let victim = if local.clone().nth(PER_SOURCE - 1).is_some() {
            local.min_by_key(|(_, group)| group.touched)
        } else if self.fragments.len() >= GLOBAL {
            self.fragments.iter().min_by_key(|(_, group)| group.touched)
        } else {
            None
        };
        if let Some((key, _)) = victim {
            let key = key.clone();
            self.fragments.remove(&key);
        }
    }

    // Ranges are half-open. A group completes only when its union covers the file.
    // HTTP provides no download ID, so this is a best-effort grouping by IP and file.
    fn complete(&mut self, day: i64, ip: IpAddr, file: &FileInfo, start: u64, count: u64) {
        const MAX_SPANS: usize = 128;
        let ip = ip.to_canonical();
        let key = (ip, file.id.clone());
        let len = file.len;
        if count != len {
            let now = Instant::now();
            if !self.fragments.contains_key(&key) {
                self.make_room(ip);
            }
            let group = self
                .fragments
                .entry(key.clone())
                .or_insert_with(|| Fragments {
                    touched: now,
                    spans: Vec::new(),
                });
            if now.duration_since(group.touched) >= RANGE_IDLE {
                group.spans.clear();
            }
            group.touched = now;
            let mut lo = start;
            let mut hi = start + count;
            let first = group.spans.partition_point(|&(_, end)| end < lo);
            let mut last = first;
            while let Some(&(a, b)) = group.spans.get(last) {
                if a > hi {
                    break;
                }
                lo = lo.min(a);
                hi = hi.max(b);
                last += 1;
            }
            if first == last && group.spans.len() >= MAX_SPANS {
                return;
            }
            group.spans.splice(first..last, [(lo, hi)]);
            if lo != 0 || hi != len {
                return;
            }
        }
        self.fragments.remove(&key);
        let pending = self.days.entry(day).or_default();
        pending.release(&file.release).downloads += 1;
        pending.ips.insert(ip);
    }
}
#[derive(Default)]
struct Gates {
    global: Bucket,
    clients: HashMap<IpAddr, Bucket>,
}
#[derive(Default)]
struct Bucket {
    active: u32,
    next: Option<Instant>,
}
impl Bucket {
    fn reserve(&mut self, mbps: u32, bytes: usize, now: Instant) -> Instant {
        if mbps == 0 {
            return now;
        }
        let start = self.next.unwrap_or(now).max(now);
        self.next = Some(start + Duration::from_nanos((bytes as u64 * 8000).div_ceil(mbps as u64)));
        start
    }
}
struct Permit {
    site: Site,
    ip: IpAddr,
}
impl Drop for Permit {
    fn drop(&mut self) {
        if let Ok(mut gates) = self.site.traffic.gates.lock() {
            gates.global.active -= 1;
            if let Some(bucket) = gates.clients.get_mut(&self.ip) {
                bucket.active -= 1
            }
        }
    }
}
impl Traffic {
    fn enter(&self, site: &Site, ip: IpAddr, settings: &Settings) -> Result<Permit> {
        let ip = crate::proxy::limit_key(ip);
        let mut gates = self.gates.lock().map_err(|_| INTERNAL)?;
        if gates.global.active >= settings.max_connections {
            return Err(BUSY);
        }
        if gates.clients.len() > 256 {
            let now = Instant::now();
            gates
                .clients
                .retain(|_, b| b.active > 0 || b.next.is_some_and(|n| n > now));
        }
        let bucket = gates.clients.entry(ip).or_default();
        if bucket.active >= settings.per_ip {
            return Err(BUSY);
        }
        bucket.active += 1;
        gates.global.active += 1;
        Ok(Permit {
            site: site.clone(),
            ip,
        })
    }
    fn admit(
        &self,
        ip: IpAddr,
        local: &mut Bucket,
        n: usize,
        c: &Settings,
    ) -> std::io::Result<Instant> {
        let mut gates = self
            .gates
            .lock()
            .map_err(|_| std::io::Error::other("rate limiter unavailable"))?;
        let now = Instant::now();
        let a = gates.global.reserve(c.mbps, n, now);
        let b = gates
            .clients
            .entry(crate::proxy::limit_key(ip))
            .or_default()
            .reserve(c.ip_mbps, n, now);
        Ok(a.max(b).max(local.reserve(c.connection_mbps, n, now)))
    }
    pub fn flush(&self, site: &Site) -> Result<()> {
        // Detach the current batch so downloads can continue while SQLite commits.
        let days = {
            let mut meter = self.meter.lock().map_err(|_| INTERNAL)?;
            meter
                .fragments
                .retain(|_, g| g.touched.elapsed() < RANGE_IDLE);
            std::mem::take(&mut meter.days)
        };
        if days.is_empty() {
            return Ok(());
        }
        let result = site.db(|db| persist(db, &days));
        if result.is_err() {
            let mut meter = self.meter.lock().map_err(|_| INTERNAL)?;
            for (day, batch) in days {
                let target = meter.days.entry(day).or_default();
                for (id, totals) in batch.releases {
                    let release = target.releases.entry(id).or_default();
                    release.bytes += totals.bytes;
                    release.downloads += totals.downloads;
                }
                target.ips.extend(batch.ips);
            }
        }
        result
    }
}

// Day numbers are local calendar days in UTC+8, independent of the host time zone.
pub fn reporting_day(seconds: i64) -> i64 {
    (seconds + 8 * 3600).div_euclid(86400)
}

const IP_LIFETIME: i64 = 90 * 86400;

pub fn prune_ips(db: &rusqlite::Connection, at: i64) -> Result<()> {
    db.execute(
        "DELETE FROM download_ips WHERE last_seen<=?",
        [at - IP_LIFETIME],
    )?;
    db.execute(
        "DELETE FROM daily_ips WHERE day < ?",
        [reporting_day(at) - 1],
    )?;
    Ok(())
}

fn persist(db: &rusqlite::Connection, days: &BTreeMap<i64, Pending>) -> Result<()> {
    use rusqlite::params;
    let salt: Vec<u8> = db.query_row("SELECT salt FROM download_stats WHERE id=1", [], |r| {
        r.get(0)
    })?;
    let at = now();
    prune_ips(db, at)?;
    let mut first = db.prepare(
        "INSERT INTO download_ips(digest,last_seen) VALUES (?,?) ON CONFLICT(digest) DO NOTHING",
    )?;
    let mut seen = db.prepare("UPDATE download_ips SET last_seen=? WHERE digest=?")?;
    let mut daily = db.prepare(
        "INSERT INTO daily_ips(day,digest) VALUES (?,?) ON CONFLICT(day,digest) DO NOTHING",
    )?;
    // Streams may outlive their project. Resolve the original release at flush time
    // so reusing a slug cannot attribute old downloads to a new project.
    let mut by_project = db.prepare(
        "INSERT INTO project_days(project,day,downloads,traffic)
         SELECT project,?2,?3,?4 FROM releases WHERE id=?1
         ON CONFLICT(project,day) DO UPDATE SET downloads=downloads+excluded.downloads,
             traffic=traffic+excluded.traffic",
    )?;
    for (&day, batch) in days {
        let mut downloads = 0;
        let mut bytes = 0;
        for (id, totals) in &batch.releases {
            by_project.execute(params![id.as_ref(), day, totals.downloads, totals.bytes])?;
            downloads += totals.downloads;
            bytes += totals.bytes;
        }
        let mut unique = 0i64;
        let mut daily_unique = 0i64;
        for ip in &batch.ips {
            let digest = Sha256::new()
                .chain_update(&salt)
                .chain_update(ip.to_string())
                .finalize();
            if first.execute(params![digest.as_slice(), at])? == 1 {
                unique += 1;
            } else {
                seen.execute(params![at, digest.as_slice()])?;
            }
            daily_unique += daily.execute(params![day, digest.as_slice()])? as i64;
        }
        db.execute("UPDATE site SET traffic=traffic+?", [bytes])?;
        db.execute(
            "UPDATE download_stats SET downloads=downloads+?, unique_ips=unique_ips+? WHERE id=1",
            params![downloads, unique],
        )?;
        db.execute(
            "INSERT INTO download_days(day,downloads,unique_ips,traffic) VALUES(?,?,?,?)
             ON CONFLICT(day) DO UPDATE SET downloads=downloads+excluded.downloads,
             unique_ips=unique_ips+excluded.unique_ips, traffic=traffic+excluded.traffic",
            params![day, downloads, daily_unique, bytes],
        )?;
    }

    Ok(())
}

#[derive(Debug, PartialEq)]
enum Selection {
    Full,
    Partial(u64, u64),
    Unsatisfiable,
}
fn range(header: &str, len: u64) -> Selection {
    use Selection::*;
    let Some((unit, spec)) = header.split_once('=') else {
        return Full;
    };
    if !unit.eq_ignore_ascii_case("bytes") || spec.contains(',') {
        return Full;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return Full;
    };
    let number = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().unwrap_or(u64::MAX))
    };
    if first.is_empty() {
        let count = number(last).unwrap_or(0).min(len);
        return if count > 0 {
            Partial(len - count, count)
        } else {
            Full
        };
    }
    let Some(start) = number(first) else {
        return Full;
    };
    let end = if last.is_empty() {
        u64::MAX
    } else if let Some(end) = number(last) {
        end
    } else {
        return Full;
    };
    if start > end || (len == 0 && start == 0 && last.is_empty()) {
        return Full;
    }
    if start >= len {
        return Unsatisfiable;
    }
    Partial(start, end.min(len - 1) - start + 1)
}

#[derive(Clone)]
pub struct FileInfo {
    pub release: Arc<str>,
    pub id: String,
    pub len: u64,
    pub digest: String,
    pub name: String,
}
const SEND_IDLE: Duration = Duration::from_secs(60);

// Arm only while the body is waiting for the consumer to request a chunk.
// File I/O and server-side bandwidth pacing must not count as client idleness.
struct SendIdle {
    deadline: Arc<Mutex<Option<tokio::time::Instant>>>,
    task: tokio::task::JoinHandle<()>,
}
impl SendIdle {
    fn new(connection: crate::app::Disconnect) -> Self {
        let first = tokio::time::Instant::now() + SEND_IDLE;
        let deadline = Arc::new(Mutex::new(Some(first)));
        let timer = deadline.clone();
        let task = tokio::spawn(async move {
            let mut wake = first;
            loop {
                tokio::time::sleep_until(wake).await;
                let Ok(state) = timer.lock() else { break };
                let now = tokio::time::Instant::now();
                match *state {
                    Some(at) if at <= now => {
                        connection.close();
                        break;
                    }
                    Some(at) => wake = at,
                    None => wake = now + SEND_IDLE,
                }
            }
        });
        Self { deadline, task }
    }
    fn waiting(&self, waiting: bool) {
        if let Ok(mut deadline) = self.deadline.lock() {
            *deadline = waiting.then(|| tokio::time::Instant::now() + SEND_IDLE);
        }
    }
}
impl Drop for SendIdle {
    fn drop(&mut self) {
        self.waiting(false);
        self.task.abort();
    }
}

pub async fn send(
    site: Site,
    ip: IpAddr,
    c: Settings,
    info: FileInfo,
    h: HeaderMap,
    head: bool,
    disconnect: crate::app::Disconnect,
) -> Result<Response> {
    let dir = site.store.root.join("releases").join(info.release.as_ref());
    if !dir.symlink_metadata()?.is_dir() {
        return Err(INTERNAL);
    }
    let raw = existing_file(&dir.join(&info.id))?;
    if raw.metadata()?.len() != info.len {
        return Err(INTERNAL);
    }
    let mut file = tokio::fs::File::from_std(raw);
    let etag = format!("\"{}\"", info.digest);
    let mut ranges = h.get_all(header::RANGE).iter();
    let selection = match (ranges.next(), ranges.next()) {
        (Some(value), None) if h.get(header::IF_RANGE).is_none_or(|v| v == etag.as_str()) => {
            range(value.to_str().unwrap_or_default(), info.len)
        }
        _ => Selection::Full,
    };
    let (start, count, partial) = match selection {
        Selection::Full => (0, info.len, false),
        Selection::Partial(start, count) => (start, count, true),
        Selection::Unsatisfiable => {
            return Ok((
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{}", info.len))],
            )
                .into_response());
        }
    };
    let mut builder = Response::builder()
        .header(header::CONTENT_LENGTH, count)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ETAG, etag)
        .header("x-checksum-sha256", &info.digest)
        .header(
            header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename*=UTF-8''{}",
                crate::public::encode(&info.name)
            ),
        );
    if partial {
        builder = builder.status(206).header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{}/{}", start + count - 1, info.len),
        )
    }
    if !head && count == 0 {
        site.traffic.meter.lock().map_err(|_| INTERNAL)?.complete(
            reporting_day(now()),
            ip,
            &info,
            0,
            0,
        );
    }
    if head || count == 0 {
        return builder.body(Body::empty()).map_err(|_| INTERNAL);
    }
    let permit = site.traffic.enter(&site, ip, &c)?;
    file.seek(SeekFrom::Start(start)).await?;
    let idle = SendIdle::new(disconnect);
    let stream = async_stream::stream! {
        let _permit = permit;
        let mut remaining = count;
        let mut local = Bucket::default();
        while remaining > 0 {
            idle.waiting(false);
            let n = remaining.min(32768) as usize;
            let mut buf = vec![0; n];
            if let Err(e) = file.read_exact(&mut buf).await {
                yield Err(e);
                break
            }
            match site.traffic.admit(ip, &mut local, n, &c) {
                Ok(at) if at > Instant::now() => tokio::time::sleep_until(at.into()).await,
                Ok(_) => (),
                Err(e) => {
                    yield Err(e);
                    break
                }
            }
            remaining -= n as u64;
            if let Ok(mut meter) = site.traffic.meter.lock() {
                let day = reporting_day(now());
                meter.days.entry(day).or_default().release(&info.release).bytes += n as i64;
                if remaining == 0 {
                    meter.complete(day, ip, &info, start, count);
                }
            }
            idle.waiting(true);
            yield Ok(Bytes::from(buf))
        }
    };
    builder
        .body(Body::from_stream(stream))
        .map_err(|_| INTERNAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_ips_across_calendar_days() {
        assert_eq!(reporting_day(16 * 3600 - 1), 0);
        assert_eq!(reporting_day(16 * 3600), 1);
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute(
            "INSERT INTO projects(slug,name,updated) VALUES('demo','Demo',0)",
            [],
        )
        .unwrap();
        let file = FileInfo {
            id: "file".into(),
            len: 12,
            release: "x".into(),
            digest: String::new(),
            name: String::new(),
        };
        let day = reporting_day(now());
        let mut meter = Meter::default();
        for d in [day - 1, day] {
            meter.complete(d, "127.0.0.1".parse().unwrap(), &file, 0, 12);
        }
        for _ in 0..2 {
            persist(&db, &meter.days).unwrap();
        }
        let pair = |row: &rusqlite::Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
        assert_eq!(
            db.query_row("SELECT downloads,unique_ips FROM download_stats", [], pair)
                .unwrap(),
            (4, 1)
        );
        for d in [day - 1, day] {
            assert_eq!(
                db.query_row(
                    "SELECT downloads,unique_ips FROM download_days WHERE day=?",
                    [d],
                    pair
                )
                .unwrap(),
                (2, 1)
            );
        }
    }

    #[test]
    fn inactive_ips_expire_without_decrementing_the_counter() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let db = store.conn.lock().unwrap();
        let mut batch = Pending::default();
        batch.ips.insert("192.0.2.1".parse().unwrap());
        let days = BTreeMap::from([(reporting_day(now()), batch)]);
        persist(&db, &days).unwrap();
        db.execute("UPDATE download_ips SET last_seen=unixepoch()-89*86400", [])
            .unwrap();
        persist(&db, &days).unwrap();
        let seen: i64 = db
            .query_row("SELECT last_seen FROM download_ips", [], |r| r.get(0))
            .unwrap();
        prune_ips(&db, seen + IP_LIFETIME - 1).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM download_ips", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        prune_ips(&db, seen + IP_LIFETIME).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM download_ips", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
        persist(&db, &days).unwrap();
        assert_eq!(
            db.query_row("SELECT unique_ips FROM download_stats", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2
        );
    }

    #[test]
    fn late_download_after_project_deletion_only_counts_site_wide() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=ON;
            INSERT INTO projects(slug,name,updated) VALUES('demo','Recreated',0);
            INSERT INTO releases(id,project,version,owner,manifest,status,created,updated,channel)
            VALUES('new','demo','1','admin','','published',0,0,'stable');",
        )
        .unwrap();
        let day = reporting_day(now());
        let mut pending = Pending::default();
        for (id, bytes) in [("old", 100), ("new", 20)] {
            pending.releases.insert(
                id.into(),
                Totals {
                    bytes,
                    downloads: 1,
                },
            );
        }
        persist(&db, &BTreeMap::from([(day, pending)])).unwrap();
        let totals = db
            .query_row(
                "SELECT p.downloads,p.traffic,d.downloads,d.traffic FROM project_days p
             JOIN download_days d ON d.day=p.day WHERE project='demo'",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(totals, (1, 20, 2, 120));
    }

    #[test]
    fn single_ranges() {
        use Selection::*;
        assert_eq!(range("bytes=-2", 6), Partial(4, 2));
        assert_eq!(range("bytes=2-", 6), Partial(2, 4));
        assert_eq!(range("bytes=2-100", 6), Partial(2, 4));
        assert_eq!(range("bytes=6-", 6), Unsatisfiable);
        assert_eq!(range("bytes=999999999999999999999-", 6), Unsatisfiable);
        assert_eq!(range("bytes=0-", 0), Full);
        for v in [
            "bytes=-0",
            "bytes=3-1",
            "bytes=0-2,4-5",
            "items=1-",
            "bytes=+1-",
        ] {
            assert_eq!(range(v, 6), Full);
        }
    }
    #[test]
    fn default_bandwidth_limits() {
        let defaults: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.ip_mbps, 30);
        assert_eq!((defaults.mbps, defaults.connection_mbps), (100, 24));
        let now = Instant::now();
        let mut bucket = Bucket::default();
        bucket.reserve(defaults.ip_mbps, 3_750_000, now);
        assert_eq!(bucket.next, Some(now + Duration::from_secs(1)));
        let saved: Settings =
            serde_json::from_str(r#"{"mbps":0,"ip_mbps":0,"connection_mbps":0}"#).unwrap();
        assert_eq!(
            (saved.mbps, saved.ip_mbps, saved.connection_mbps),
            (0, 0, 0)
        );
    }

    #[test]
    fn shared_budget() {
        let mut gate = Bucket::default();
        let now = Instant::now();
        assert_eq!(gate.reserve(8, 1000, now), now);
        assert_eq!(gate.reserve(8, 1000, now), now + Duration::from_millis(1));
    }
}

#[test]
fn fragment_capacity_evicts_lru_locally_then_globally() {
    let mut meter = Meter::default();
    let mut file = FileInfo {
        release: "x".into(),
        id: String::new(),
        len: 10,
        digest: String::new(),
        name: String::new(),
    };
    let ip: IpAddr = "2001:db8::1".parse().unwrap();
    for n in 0..64 {
        file.id = n.to_string();
        meter.complete(1, ip, &file, 0, 1);
    }
    meter.fragments.get_mut(&(ip, "7".into())).unwrap().touched -= Duration::from_secs(2);
    file.id = "more".into();
    meter.complete(1, "2001:db8::2".parse().unwrap(), &file, 0, 1);
    assert_eq!(meter.fragments.len(), 64);
    assert!(!meter.fragments.contains_key(&(ip, "7".into())));
    // Two hosts sharing a limit must not complete each other's file.
    meter.complete(1, ip, &file, 1, 9);
    assert!(meter.days.is_empty());
    for n in 0..4032u32 {
        meter.fragments.insert(
            (std::net::Ipv4Addr::from(n).into(), "f".into()),
            Fragments {
                touched: Instant::now(),
                spans: vec![],
            },
        );
    }
    let oldest = (IpAddr::from([0, 0, 0, 4]), "f".to_owned());
    meter.fragments.get_mut(&oldest).unwrap().touched -= Duration::from_secs(2);
    meter.complete(1, [192, 0, 2, 1].into(), &file, 0, 1);
    assert_eq!(meter.fragments.len(), 4096);
    assert!(!meter.fragments.contains_key(&oldest));
    meter.complete(1, [192, 0, 2, 1].into(), &file, 1, 9);
    assert_eq!(meter.days[&1].releases["x"].downloads, 1);
}

//! Signed push and authenticated catch-up share one durable, idempotent queue.
use super::{MALFORMED, Provider, Subject, logout, provider, provider::json_body};
use crate::{auth::Admin, store::*};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use reqwest::Method;
use ring::hmac;
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct Change {
    sub: String,
    sid: Option<Uuid>,
}
impl Provider {
    pub(super) fn signal(&self, sub: &str, sid: Option<Uuid>) {
        let _ = self.changes.send(Change {
            sub: sub.to_owned(),
            sid,
        });
    }
}

pub async fn changes(State(s): State<Site>, Extension(admin): Extension<Admin>) -> Reply {
    let who = &admin.subject;
    let mut rx = provider(&s)?.changes.subscribe();
    s.read(|db| admin.check(db))?;
    let notified = tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            match rx.recv().await {
                Ok(e)
                    if (!e.sub.is_empty() && e.sub != who.sub)
                        || e.sid.is_some_and(|sid| sid != who.sid) =>
                {
                    continue;
                }
                _ => break,
            }
        }
    })
    .await
    .is_ok();
    Ok(Json(json!({"changed":notified})))
}

#[derive(Deserialize)]
struct Notice {
    id: Uuid,
    #[serde(rename = "type")]
    kind: String,
    user_id: i64,
    at: String,
    data: Value,
}
fn single<'a>(h: &'a HeaderMap, key: &str) -> Result<&'a str> {
    let mut values = h.get_all(key).iter();
    let text = values.next().and_then(|v| v.to_str().ok()).ok_or(AUTH)?;
    if values.next().is_some() {
        return Err(AUTH);
    }
    Ok(text)
}
pub(super) async fn receive(
    State(s): State<Site>,
    h: HeaderMap,
    body: Bytes,
) -> Result<StatusCode> {
    let p = provider(&s)?;
    let timestamp = single(&h, "x-dn7-time")?;
    let stamp = timestamp.parse::<i64>().map_err(|_| AUTH)?;
    if stamp.to_string() != timestamp || stamp.abs_diff(now()) > 300 {
        return Err(AUTH);
    }
    let signature = single(&h, "x-dn7-signature")?;
    if signature.len() != 64 || !signature.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AUTH);
    }
    let mut mac = [0; 32];
    for (i, out) in mac.iter_mut().enumerate() {
        *out = u8::from_str_radix(&signature[2 * i..2 * i + 2], 16).map_err(|_| AUTH)?;
    }
    let message = [timestamp.as_bytes(), b".", &body].concat();
    hmac::verify(p.event_key.as_ref().ok_or(DENIED)?, &message, &mac).map_err(|_| AUTH)?;
    let notice: Notice = serde_json::from_slice(&body).map_err(|_| MALFORMED)?;
    enqueue(&s, p, notice, false)?;
    Ok(StatusCode::NO_CONTENT)
}

fn enqueue(s: &Site, p: &Provider, n: Notice, pulled: bool) -> Result<()> {
    if n.id.is_nil() || n.user_id <= 0 || n.at.is_empty() || !n.data.is_object() {
        return Err(MALFORMED);
    }
    let sub = n.user_id.to_string();
    let id = n.id.to_string();
    let sid = match n.kind.as_str() {
        "session.revoked" => Some(
            Uuid::parse_str(n.data["sid"].as_str().ok_or(MALFORMED)?)
                .ok()
                .filter(|v| !v.is_nil())
                .ok_or(MALFORMED)?,
        ),
        "groups.changed" | "access.changed" | "grant.changed" | "account.removed"
        | "profile.updated" => None,
        _ => return Err(MALFORMED),
    };
    let accepted = s.db(|db| {
        let inserted = db.execute(
            "INSERT OR IGNORE INTO dn7_inbox(id,kind,sub,sid,received,next_try,ack)
            VALUES(?,?,?,?,?,?,?)",
            params![
                id,
                n.kind,
                sub,
                sid.map(|v| v.to_string()),
                now(),
                now(),
                pulled || n.kind == "account.removed"
            ],
        )?;
        if inserted == 0 {
            if pulled {
                // A successful push can still appear in catch-up if the HTTP reply was lost.
                db.execute(
                    "UPDATE dn7_inbox SET ack=1,done=NULL WHERE id=? AND result IS NOT 'failed'",
                    [&id],
                )?;
            }
            return Ok(false);
        }
        if let Some(sid) = sid {
            logout::end(
                db,
                &Subject {
                    sub: sub.clone(),
                    sid,
                },
                &format!("event:{id}"),
            )?;
        }
        if n.kind == "account.removed" {
            let result = remove_account(db, &sub, &id)?;
            db.execute(
                "UPDATE dn7_inbox SET result=?,sub=NULL WHERE id=?",
                params![result, id],
            )?;
        }
        Ok(true)
    })?;
    if accepted {
        p.signal(&sub, sid);
    }
    p.work.notify_one();
    Ok(())
}

fn remove_account(db: &Connection, sub: &str, id: &str) -> Result<&'static str> {
    db.execute(
        "INSERT OR IGNORE INTO dn7_logouts VALUES(?,?,?)",
        params![
            format!("removed:{id}"),
            sha(format!("removed:{sub}")),
            now() + 900
        ],
    )?;
    db.execute(
        "DELETE FROM dn7_flows WHERE session IN (SELECT digest FROM dn7_sessions WHERE sub=?1)
        OR browser IN (SELECT digest FROM dn7_sessions WHERE sub=?1)",
        [sub],
    )?;
    db.execute("UPDATE dn7_inbox SET sub=NULL,sid=NULL WHERE sub=?", [sub])?;
    let deleted = db.execute("DELETE FROM dn7_users WHERE sub=?", [sub])?;
    let retained: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE actor=?)",
        [format!("dn7_id:{sub}")],
        |r| r.get(0),
    )?;
    // Keep historical attribution. Never assert a statutory retention basis on an operator's behalf.
    if retained {
        eprintln!("DN7 ID account cleanup needs review: audit attribution retained");
        Ok("failed")
    } else if deleted > 0 {
        Ok("deleted")
    } else {
        Ok("no_data")
    }
}

#[derive(Deserialize)]
struct Waiting {
    items: Vec<Notice>,
}
pub(super) async fn catch_up(s: &Site) -> Result<()> {
    let p = provider(s)?;
    p.remote.discover().await?;
    let batch: Waiting = json_body(p.remote.basic(Method::GET, "/oauth/events")).await?;
    for notice in batch.items.into_iter().take(100) {
        if enqueue(s, p, notice, true).is_err() {
            eprintln!("DN7 ID event deferred");
        }
    }
    Ok(())
}
struct Work {
    id: String,
    kind: String,
    sub: Option<String>,
    ack: bool,
    result: Option<String>,
    attempts: u32,
}
async fn process(s: &Site, p: &Provider, w: &Work) -> Result<()> {
    if let Some(sub) = w.sub.as_deref()
        && !matches!(w.kind.as_str(), "account.removed" | "session.revoked")
    {
        let ids = s.read(|db| {
            let mut q = db.prepare("SELECT digest FROM dn7_sessions WHERE sub=? AND expires>?")?;
            Ok(q.query_map(params![sub, now()], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        // A delayed notification says only "check again". It never grants or
        // removes access, changes API keys, or counts as a user action.
        let mut updated = false;
        for id in ids {
            match p.authorize(s, &id, false).await {
                Ok(who) if w.kind == "profile.updated" && !updated => {
                    match p.sync_profile(s, &id, &who.subject).await {
                        Ok(()) => updated = true,
                        Err(e)
                            if matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(_) => (),
                Err(e) if matches!(e.0, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => (),
                Err(e) => return Err(e),
            }
        }
        if updated {
            p.signal(sub, None);
        }
    }
    if w.ack {
        let mut form = vec![("event_id", w.id.as_str())];
        if let Some(v) = &w.result {
            form.push(("result", v));
        }
        let _: Value = json_body(p.remote.basic(Method::POST, "/oauth/events").form(&form)).await?;
    }
    Ok(())
}

pub(super) async fn drain(s: &Site) -> Result<()> {
    let p = provider(s)?;
    let work = s.read(|db| {
        let mut q = db.prepare(
            "SELECT id,kind,sub,ack,result,attempts FROM dn7_inbox
            WHERE done IS NULL AND next_try<=? ORDER BY next_try,received LIMIT 100",
        )?;
        Ok(q.query_map([now()], |r| {
            Ok(Work {
                id: r.get(0)?,
                kind: r.get(1)?,
                sub: r.get(2)?,
                ack: r.get(3)?,
                result: r.get(4)?,
                attempts: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    for w in work {
        let success = process(s, p, &w).await.is_ok();
        s.db(|db| {
            if success {
                db.execute(
                    "UPDATE dn7_inbox SET sub=NULL,sid=NULL,done=? WHERE id=?",
                    params![now(), w.id],
                )?;
            } else {
                let delay = (5i64 << w.attempts.min(8)).min(900);
                db.execute(
                    "UPDATE dn7_inbox SET attempts=attempts+1,next_try=? WHERE id=?",
                    params![now() + delay, w.id],
                )?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn prune(s: &Site) -> Result<()> {
    s.db(|db| {
        let at = now();
        db.execute("DELETE FROM dn7_flows WHERE expires<=?", [at])?;
        db.execute("DELETE FROM dn7_sessions WHERE expires<=?", [at])?;
        db.execute("DELETE FROM dn7_logouts WHERE expires<=?", [at])?;
        db.execute(
            "DELETE FROM dn7_inbox WHERE done<? AND result IS NOT 'failed'",
            [at - 30 * 86400],
        )?;
        Ok(())
    })
}
pub async fn worker(s: Site) {
    let Ok(p) = provider(&s) else { return };
    let mut prune_at = 0;
    let mut poll_at = now() + 60;
    loop {
        if now() >= prune_at {
            if prune(&s).is_err() {
                eprintln!("DN7 ID session cleanup deferred");
            }
            prune_at = now() + 300;
        }
        if p.debug() {
            tokio::time::sleep(Duration::from_secs(300)).await;
            continue;
        }
        if now() >= poll_at {
            if catch_up(&s).await.is_err() {
                eprintln!("DN7 ID notification catch-up deferred");
            }
            poll_at = now() + 120;
        }
        if drain(&s).await.is_err() {
            eprintln!("DN7 ID notifications deferred");
        }
        tokio::select! {
            _=p.work.notified()=>(),
            _=tokio::time::sleep(Duration::from_secs(5))=>(),
        }
    }
}

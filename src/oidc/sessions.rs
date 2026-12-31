//! Session rotation is serialized per opaque browser session, never per site.
//! A live authorization decision belongs only to the request that obtained it.
use super::{
    MAX_SESSION, Provider, Subject, UNAVAILABLE,
    provider::{Issued, Profile},
};
use crate::store::*;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroize;

#[derive(Serialize, Deserialize)]
pub(super) struct Tokens {
    pub access: String,
    refresh: String,
    pub hint: String,
}
impl Drop for Tokens {
    fn drop(&mut self) {
        self.access.zeroize();
        self.refresh.zeroize();
        self.hint.zeroize();
    }
}
struct Session {
    who: Subject,
    tokens: Tokens,
    exp: i64,
}
fn context(digest: &str, who: &Subject) -> String {
    format!("session:{digest}:{}", who.binding())
}

impl Profile {
    fn save(&self, db: &Connection, login: bool) -> Result<()> {
        let at = now();
        db.execute(
            "INSERT INTO dn7_users(
                sub,username,nickname,picture,email_verified,mfa_enabled,first_login,last_login,updated
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?7,?7)
             ON CONFLICT(sub) DO UPDATE SET
                username=excluded.username,nickname=excluded.nickname,picture=excluded.picture,
                email_verified=excluded.email_verified,mfa_enabled=excluded.mfa_enabled,updated=?7,
                last_login=CASE WHEN ?8 THEN ?7 ELSE last_login END",
            params![
                self.sub, self.preferred_username, self.nickname, self.picture,
                self.email_verified, self.mfa_enabled, at, login
            ],
        )?;
        Ok(())
    }
}

impl Subject {
    pub fn check(&self, db: &Connection, id: &str) -> Result<()> {
        let current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM dn7_sessions
             WHERE digest=? AND sub=? AND sid=? AND expires>?)",
            params![id, self.sub, self.sid.to_string(), now()],
            |r| r.get(0),
        )?;
        if current { Ok(()) } else { Err(AUTH) }
    }
}

impl Provider {
    pub(super) fn establish(
        &self,
        s: &Site,
        who: &Subject,
        issued: Issued,
        access: &super::Access,
        profile: &Profile,
        source: super::LoginSource,
    ) -> Result<String> {
        let exp = access.exp;
        let raw = token()?;
        let id = sha(&raw);
        let tokens = Tokens {
            access: issued.access_token,
            refresh: issued.refresh_token,
            hint: issued.id_token.ok_or(AUTH)?,
        };
        let data = self.vault.seal(&context(&id, who), &tokens)?;
        s.db(|db| {
            let at = now();
            let closed: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM dn7_logouts WHERE binding IN (?,?) AND expires>?)",
                params![who.binding(), sha(format!("removed:{}", who.sub)), at],
                |r| r.get(0),
            )?;
            if closed || exp <= at {
                return Err(AUTH);
            }
            access.check(db)?;
            let old = match source {
                super::LoginSource::Redirect(previous) => previous,
                super::LoginSource::Browser { browser, digest } => {
                    super::browser::commit(db, &browser, &digest)?;
                    None
                }
            };
            if db.execute("UPDATE auth_policy SET issuer=?1,client_digest=?2 WHERE id=1
                AND ((issuer IS NULL AND client_digest IS NULL) OR (issuer=?1 AND client_digest=?2))",
                params![self.remote.issuer,sha(self.remote.client.as_bytes())])?!=1{return Err(UNAVAILABLE);}
            profile.save(db, true)?;
            db.execute(
                "DELETE FROM dn7_sessions WHERE digest=? OR expires<=?",
                params![old, at],
            )?;
            db.execute(
                "INSERT INTO dn7_sessions(digest,sub,sid,tokens,token_expires,expires)
                 VALUES(?,?,?,?,?,?)",
                params![
                    id,
                    who.sub,
                    who.sid.to_string(),
                    data,
                    exp,
                    at + MAX_SESSION
                ],
            )?;
            event(db, &who.actor(), "login", "")
        })?;
        Ok(raw)
    }

    fn read_session(&self, s: &Site, id: &str) -> Result<Session> {
        let (sub, sid, data, exp): (String, String, Vec<u8>, i64) = s.read(|db| {
            db.query_row(
                "SELECT sub,sid,tokens,token_expires FROM dn7_sessions
                 WHERE digest=? AND expires>? AND refreshing=0",
                params![id, now()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or(AUTH)
        })?;
        let who = Subject {
            sub,
            sid: Uuid::parse_str(&sid).map_err(|_| UNAVAILABLE)?,
        };
        let tokens = self
            .vault
            .open(&context(id, &who), data)
            .map_err(|_| UNAVAILABLE)?;
        Ok(Session { who, tokens, exp })
    }

    pub(super) fn take_tokens(&self, s: &Site, id: &str, who: &Subject) -> Result<Tokens> {
        s.db(|db| {
            who.check(db, id)?;
            let data: Vec<u8> = db.query_row(
                "DELETE FROM dn7_sessions WHERE digest=? RETURNING tokens",
                [id],
                |r| r.get(0),
            )?;
            event(db, &who.actor(), "logout", "")?;
            self.vault.open(&context(id, who), data)
        })
    }

    fn forget(&self, s: &Site, id: &str) -> Result<()> {
        s.db(|db| {
            db.execute("DELETE FROM dn7_sessions WHERE digest=?", [id])?;
            Ok(())
        })
    }

    async fn current(&self, s: &Site, id: &str) -> Result<Session> {
        let _guard = self.rotations.acquire(id).await?;
        let mut current = self.read_session(s, id)?;
        if current.exp > now() + 5 {
            return Ok(current);
        }
        self.remote.discover().await?;
        // Persist the single-use reservation before sending the request. There
        // is no safe retry after an ambiguous network or process failure.
        s.db(|db| {
            let reserved = db.execute(
                "UPDATE dn7_sessions SET refreshing=1
                 WHERE digest=? AND refreshing=0 AND expires>?",
                params![id, now()],
            )?;
            if reserved != 1 {
                return Err(AUTH);
            }
            Ok(())
        })?;
        let res = self
            .remote
            .exchange(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &current.tokens.refresh),
            ])
            .await;
        let issued = match res {
            Ok(data) if data.refresh_token != current.tokens.refresh => data,
            other => {
                self.forget(s, id)?;
                return Err(other.err().unwrap_or(UNAVAILABLE));
            }
        };
        current.tokens.access = issued.access_token;
        current.tokens.refresh = issued.refresh_token;
        current.exp = now() + issued.expires_in;
        let data = self
            .vault
            .seal(&context(id, &current.who), &current.tokens)?;
        s.db(|db| {
            let updated = db.execute(
                "UPDATE dn7_sessions SET refreshing=0,tokens=?,token_expires=?
                 WHERE digest=? AND refreshing=1 AND expires>?",
                params![data, current.exp, id, now()],
            )?;
            if updated != 1 {
                return Err(AUTH);
            }
            Ok(())
        })?;
        Ok(current)
    }

    pub async fn authorize(
        &self,
        s: &Site,
        id: &str,
        activity: bool,
    ) -> Result<crate::auth::Admin> {
        let authorize = |who: Subject, access: super::Access| {
            let admin = crate::auth::Admin {
                id: id.to_string(),
                subject: who,
                access,
            };
            s.read(|db| admin.check(db))?;
            Ok(admin)
        };
        let current = self.current(s, id).await?;
        match self
            .approve(&current.who, &current.tokens.access, activity)
            .await
        {
            Ok(access) => authorize(current.who, access),
            Err(e) if e.0 == AUTH.0 => {
                // A rotation by another request may have retired this access
                // token during introspection. Never erase its replacement.
                let _guard = self.rotations.acquire(id).await?;
                let latest = self.read_session(s, id)?;
                if current.tokens.access != latest.tokens.access {
                    drop(_guard);
                    let access = self
                        .approve(&latest.who, &latest.tokens.access, false)
                        .await?;
                    return authorize(latest.who, access);
                }
                self.forget(s, id)?;
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    pub(super) async fn credentials(&self, s: &Site, id: &str) -> Result<Tokens> {
        // Wait for a pending rotation between introspection and a profile/logout request.
        let _guard = self.rotations.acquire(id).await?;
        Ok(self.read_session(s, id)?.tokens)
    }

    pub(super) async fn sync_profile(&self, s: &Site, id: &str, who: &Subject) -> Result<()> {
        let t = self.credentials(s, id).await?;
        let profile = self.remote.profile(&t.access, &who.sub).await?;
        s.db(|db| {
            who.check(db, id)?;
            profile.save(db, false)
        })
    }
}

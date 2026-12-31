-- Keep legacy binaries from accepting the changed schema. The authoritative
-- version is the full release tag, including prerelease identifiers.
PRAGMA user_version=0;
CREATE TABLE distribution_version (
    id INTEGER PRIMARY KEY CHECK(id=1),
    version TEXT NOT NULL
);
DROP TABLE IF EXISTS sessions;
DROP TABLE IF EXISTS admin;
CREATE TABLE auth_policy (
    id INTEGER PRIMARY KEY CHECK(id=1),
    issuer TEXT,
    client_digest TEXT,
    environment TEXT CHECK(environment IN ('production','debug'))
);
INSERT INTO auth_policy(id) VALUES(1);
-- Empty by default. DN7 ID system administrators retain access regardless of this list.
CREATE TABLE admin_access_groups (group_id TEXT PRIMARY KEY NOT NULL);

-- Identity snapshots are for display and auditing. Never use them as grants.
CREATE TABLE dn7_users (
    sub TEXT PRIMARY KEY,
    username TEXT NOT NULL,
    nickname TEXT NOT NULL,
    picture TEXT,
    email_verified INTEGER NOT NULL,
    mfa_enabled INTEGER NOT NULL,
    first_login INTEGER NOT NULL,
    last_login INTEGER NOT NULL,
    updated INTEGER NOT NULL
);
CREATE TABLE dn7_sessions (
    digest TEXT PRIMARY KEY,
    sub TEXT NOT NULL REFERENCES dn7_users(sub) ON DELETE CASCADE,
    sid TEXT NOT NULL,
    tokens BLOB NOT NULL,
    token_expires INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    refreshing INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX dn7_user_sessions ON dn7_sessions(sub,sid);
CREATE TABLE dn7_flows (
    state TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK(kind IN ('login','logout','account')),
    browser TEXT NOT NULL,
    session TEXT,
    payload BLOB,
    expires INTEGER NOT NULL
);
CREATE INDEX dn7_flow_expiry ON dn7_flows(expires);

-- Keep only the fields needed for retries and identity-free receipts afterwards.
CREATE TABLE dn7_inbox (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    sub TEXT,
    sid TEXT,
    received INTEGER NOT NULL,
    next_try INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    ack INTEGER NOT NULL DEFAULT 0,
    result TEXT,
    done INTEGER
);
CREATE INDEX dn7_pending ON dn7_inbox(next_try) WHERE done IS NULL;
CREATE TABLE dn7_logouts (
    jti TEXT PRIMARY KEY,
    binding TEXT NOT NULL,
    expires INTEGER NOT NULL
);
CREATE INDEX dn7_ended ON dn7_logouts(binding);

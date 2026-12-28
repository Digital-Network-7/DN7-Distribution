-- DN7 Distribution. Reject unrelated databases even if their user_version is also 1.
PRAGMA application_id=0x444E3744;
PRAGMA user_version=1;

CREATE TABLE admin (
    id INTEGER PRIMARY KEY CHECK(id=1),
    password TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT 'admin'
);
CREATE TABLE sessions(digest TEXT PRIMARY KEY, expires INTEGER NOT NULL);
CREATE TABLE site (
    id INTEGER PRIMARY KEY CHECK(id=1),
    settings TEXT NOT NULL,
    traffic INTEGER NOT NULL DEFAULT 0
);
INSERT INTO site(id,settings) VALUES(1,'{}');
CREATE TABLE events (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    subject TEXT NOT NULL
);

CREATE TABLE projects (
    slug TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    updated INTEGER NOT NULL,
    limit_bytes INTEGER NOT NULL DEFAULT 0 CHECK(limit_bytes>=0),
    policy TEXT NOT NULL DEFAULT 'reject' CHECK(policy IN ('reject','auto'))
);
CREATE TABLE keys (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES projects(slug),
    name TEXT NOT NULL,
    digest TEXT UNIQUE NOT NULL,
    prefix TEXT NOT NULL,
    permissions TEXT NOT NULL,
    expires INTEGER,
    status TEXT NOT NULL DEFAULT 'active',
    used INTEGER,
    created INTEGER NOT NULL
);
CREATE INDEX project_keys ON keys(project);

CREATE TABLE releases (
    id TEXT PRIMARY KEY,
    project TEXT NOT NULL REFERENCES projects(slug),
    version TEXT NOT NULL,
    owner TEXT NOT NULL,
    manifest TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending','published','removed')),
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    channel TEXT NOT NULL CHECK(channel IN ('preview','stable','none')),
    keep INTEGER NOT NULL DEFAULT 0,
    published_order INTEGER NOT NULL DEFAULT 0,
    purge INTEGER NOT NULL DEFAULT 0,
    UNIQUE(project,version)
);
CREATE INDEX release_order ON releases(project,published_order);
CREATE TABLE files (
    id TEXT PRIMARY KEY,
    release TEXT NOT NULL REFERENCES releases(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    ready INTEGER NOT NULL DEFAULT 0,
    UNIQUE(release,path)
);
CREATE TABLE pointers (
    project TEXT NOT NULL REFERENCES projects(slug),
    name TEXT NOT NULL CHECK(name IN ('latest','preview')),
    locked TEXT,
    target TEXT,
    sequence INTEGER NOT NULL DEFAULT 0,
    expires INTEGER NOT NULL DEFAULT 0,
    document TEXT,
    signature TEXT,
    PRIMARY KEY(project,name)
);
CREATE TABLE signing (
    id INTEGER PRIMARY KEY CHECK(id=1),
    public_key BLOB NOT NULL CHECK(length(public_key)=32)
);
CREATE TABLE manifests (
    release TEXT PRIMARY KEY REFERENCES releases(id) ON DELETE CASCADE,
    document TEXT NOT NULL,
    signature TEXT NOT NULL,
    digest TEXT NOT NULL
);

CREATE TABLE download_stats (
    id INTEGER PRIMARY KEY CHECK(id=1),
    started INTEGER NOT NULL,
    salt BLOB NOT NULL CHECK(length(salt)=32),
    downloads INTEGER NOT NULL DEFAULT 0,
    unique_ips INTEGER NOT NULL DEFAULT 0
);
INSERT INTO download_stats(id,started,salt)
    VALUES(1,unixepoch(),randomblob(32));
CREATE TABLE download_ips (
    digest BLOB PRIMARY KEY CHECK(length(digest)=32),
    last_seen INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX download_ips_seen ON download_ips(last_seen);
CREATE TABLE daily_ips (
    day INTEGER NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    PRIMARY KEY(day,digest)
) WITHOUT ROWID;
CREATE TABLE download_days (
    day INTEGER PRIMARY KEY,
    downloads INTEGER NOT NULL,
    unique_ips INTEGER NOT NULL,
    traffic INTEGER NOT NULL
);
CREATE TABLE project_days (
    project TEXT NOT NULL REFERENCES projects(slug),
    day INTEGER NOT NULL,
    downloads INTEGER NOT NULL,
    traffic INTEGER NOT NULL,
    PRIMARY KEY(project,day)
) WITHOUT ROWID;
CREATE INDEX project_days_by_day ON project_days(day);

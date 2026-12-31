//! Migrate real signed legacy rows on disk. An invalid release must roll back the entire upgrade.
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use rusqlite::{Connection, params};
use serde_json::json;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{fs, path::Path, process::Command};

const PAYLOAD: &[u8] = b"linux binary";
const SEED: [u8; 32] = [9; 32];
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn fixture(level: u32) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::write(
        d.path().join("site.toml"),
        "[server]\nlisten=\"127.0.0.1:0\"\n",
    )
    .unwrap();
    let data = d.path().join("data");
    let release = "1".repeat(64);
    let file = "2".repeat(64);
    let dir = data.join("releases").join(&release);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(&file), PAYLOAD).unwrap();
    let seed = data.join("signing.key");
    fs::write(&seed, SEED).unwrap();
    #[cfg(unix)]
    fs::set_permissions(&seed, fs::Permissions::from_mode(0o600)).unwrap();
    let key = Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap();
    let public = key.public_key().as_ref();
    let db = Connection::open(data.join("distribution.sqlite3")).unwrap();
    for sql in [
        include_str!("../src/schema.sql"),
        include_str!("../src/v2.sql"),
        include_str!("../src/v3.sql"),
    ]
    .iter()
    .take(level as usize)
    {
        db.execute_batch(sql).unwrap();
    }
    // Legacy sites stored local login material; the current schema must not.
    db.execute_batch(
        "CREATE TABLE admin(id INTEGER PRIMARY KEY,password TEXT NOT NULL,username TEXT NOT NULL);
        CREATE TABLE sessions(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL);",
    )
    .unwrap();
    db.execute("INSERT INTO signing VALUES(1,?)", [public])
        .unwrap();
    db.execute_batch("INSERT INTO projects(slug,name,updated) VALUES('demo','demo',100);
        INSERT INTO pointers(project,name,locked,target,sequence) VALUES('demo','latest','v1.0.0','v1.0.0',1234);
        INSERT INTO releases(id,project,version,owner,manifest,status,created,updated,channel)
        VALUES('batch','demo','v2.0.0','admin','{}','pending',1,2,'stable');").unwrap();
    db.execute(
        "INSERT INTO releases(id,project,version,owner,manifest,status,created,updated,channel)
        VALUES(?,'demo','v1.0.0','admin','{}','published',1,100,'stable')",
        [&release],
    )
    .unwrap();
    let hash = hex(&Sha256::digest(PAYLOAD));
    let name = "app-linux-x86_64";
    db.execute(
        "INSERT INTO files(id,release,path,bytes,sha256,ready) VALUES(?,?,?,?,?,1)",
        params![file, release, name, PAYLOAD.len() as i64, hash],
    )
    .unwrap();
    let mut item = json!({"path":name,"bytes":PAYLOAD.len(),"sha256":hash});
    if level > 1 {
        db.execute("UPDATE files SET os=NULL,arch='aarch64'", [])
            .unwrap();
        item["os"] = json!(null);
        item["arch"] = json!("aarch64");
    }
    let id = hex(&Sha256::digest(public));
    let doc = json!({"format":1,"type":"manifest","algorithm":"Ed25519","key_id":id,
        "project":"demo","version":"v1.0.0","published_at":100,"channel":"stable","files":[item]})
    .to_string();
    let sig = json!({"format":1,"algorithm":"Ed25519","key_id":id,
        "signature":hex(key.sign(doc.as_bytes()).as_ref())})
    .to_string();
    db.execute(
        "INSERT INTO manifests VALUES (?,?,?,?)",
        params![release, doc, sig, hex(&Sha256::digest(doc.as_bytes()))],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO releases(id,project,version,owner,manifest,status,created,updated,channel)
         VALUES('gone','demo','v0.1.0','admin','{}','removed',1,2,'stable')",
    )
    .unwrap();
    db.execute(
        "INSERT INTO files(id,release,path,bytes,sha256,ready)
         VALUES('pending-file','batch','prepared',?1,?2,1),('removed-file','gone','removed',?1,?2,0)",
        params![PAYLOAD.len() as i64, hash],
    )
    .unwrap();
    let staging = data.join("staging/batch");
    fs::create_dir_all(&staging).unwrap();
    fs::write(staging.join("pending-file"), PAYLOAD).unwrap();
    d
}

fn migrate(root: &Path, success: bool) {
    let result = Command::new(env!("CARGO_BIN_EXE_dn7-distribution"))
        .current_dir(root)
        .args(["migrate", "--config", "site.toml"])
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        success,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn upgrades_preserve_signer_locks_overrides_and_pending_batches() {
    for level in 1..=3 {
        let d = fixture(level);
        let root = d.path();
        let fail = Command::new(env!("CARGO_BIN_EXE_dn7-distribution"))
            .current_dir(root)
            .args(["cleanup", "--config", "site.toml"])
            .output()
            .unwrap();
        assert!(!fail.status.success());
        migrate(root, true);
        migrate(root, true);
        let db = Connection::open(root.join("data/distribution.sqlite3")).unwrap();
        let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("PRAGMA user_version"), 0);
        assert_eq!(
            db.query_row("SELECT version FROM distribution_version", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            concat!("v", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
        assert_eq!(
            count(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('manifests','resolutions','manifest_filters')"
            ),
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM pragma_table_info('pointers')"),
            4
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM pointers WHERE name='latest' AND locked='v1.0.0' AND target=locked"
            ),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM releases WHERE status='pending'"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM releases WHERE status='published' AND updated=100"),
            1
        );
        assert_eq!(
            count(if level == 1 {
                "SELECT count(*) FROM files WHERE os='linux' AND arch='x86_64'"
            } else {
                "SELECT count(*) FROM files WHERE os IS NULL AND arch='aarch64'"
            }),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM files WHERE signature IS NOT NULL"),
            1
        );
        assert_eq!(
            count("SELECT count(*) FROM releases WHERE status='removed'"),
            1
        );
        assert_eq!(
            count(
                "SELECT count(*) FROM files WHERE signature IS NULL AND release IN ('batch','gone')"
            ),
            2
        );
        assert_eq!(
            fs::read(root.join("data/staging/batch/pending-file")).unwrap(),
            PAYLOAD
        );
        let sig: Vec<u8> = db
            .query_row(
                "SELECT signature FROM files WHERE signature IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap();
        UnparsedPublicKey::new(&ED25519, key.public_key().as_ref())
            .verify(&Sha256::digest(PAYLOAD), &sig)
            .unwrap();
        assert_eq!(fs::read(root.join("data/signing.key")).unwrap(), SEED);
    }
}

#[test]
fn v4_drops_local_accounts_keeps_audit_and_blocks_downgrade() {
    let d = fixture(3);
    let root = d.path();
    let db = Connection::open(root.join("data/distribution.sqlite3")).unwrap();
    db.execute_batch(include_str!("../src/v4.sql")).unwrap();
    db.execute_batch(
        "INSERT INTO sessions VALUES('existing',4000000000);
        INSERT INTO admin(id,password,username) VALUES(1,'old-hash','original');
        INSERT INTO events(at,actor,action,subject) VALUES(1,'admin','login','');",
    )
    .unwrap();
    let cleanup = || {
        Command::new(env!("CARGO_BIN_EXE_dn7-distribution"))
            .current_dir(root)
            .args(["cleanup", "--config", "site.toml"])
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!cleanup());
    migrate(root, true);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name IN ('admin','sessions')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT actor FROM events", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "admin"
    );
    db.execute(
        "UPDATE distribution_version SET version='v0.1.11-beta.2'",
        [],
    )
    .unwrap();
    assert!(!cleanup());
    migrate(root, true);
    assert_eq!(
        db.query_row("SELECT version FROM distribution_version", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        concat!("v", env!("CARGO_PKG_VERSION"))
    );
    db.execute(
        "UPDATE distribution_version SET version='v99.0.0-beta.1'",
        [],
    )
    .unwrap();
    assert!(!cleanup());
    migrate(root, false);
}

#[test]
fn local_login_removal_and_release_upgrade_commit_together() {
    let d = fixture(3);
    let root = d.path();
    let db = Connection::open(root.join("data/distribution.sqlite3")).unwrap();
    db.execute_batch(include_str!("../src/v4.sql")).unwrap();
    let signer = Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap();
    let signature = signer.sign(&Sha256::digest(PAYLOAD));
    db.execute(
        "UPDATE files SET signature=? WHERE arch='aarch64'",
        [signature.as_ref()],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO sessions VALUES('existing',4000000000);
         INSERT INTO admin(id,password,username) VALUES(1,'old-hash','original');
         INSERT INTO events(at,actor,action,subject) VALUES(1,'admin','login','');
         INSERT INTO keys(id,project,name,digest,prefix,permissions,created)
         VALUES('ci','demo','automation','old-digest','prefix','[]',1);
         CREATE TABLE dn7_inbox(dummy TEXT);",
    )
    .unwrap();
    fs::write(
        root.join("site.toml"),
        r#"[server]
listen="127.0.0.1:0"
public_origin="https://dist.dn7.cn"
[dn7_id]
client_id_file="client"
client_secret_file="secret"
event_secret_file="events"
"#,
    )
    .unwrap();
    let count = |sql: &str| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    migrate(root, false);
    assert_eq!(count("PRAGMA user_version"), 4);
    assert_eq!(
        count("SELECT count(*) FROM sqlite_master WHERE name='auth_policy'"),
        0
    );
    assert_eq!(count("SELECT count(*) FROM sessions"), 1);
    db.execute_batch("DROP TABLE dn7_inbox").unwrap();
    migrate(root, true);
    migrate(root, true);
    assert_eq!(
        count("SELECT count(*) FROM sqlite_master WHERE name IN ('admin','sessions')"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM pragma_table_info('auth_policy') WHERE name IN ('admin_group','require_dn7_id')"
        ),
        0
    );
    assert_eq!(count("SELECT count(*) FROM events WHERE actor='admin'"), 1);
    assert_eq!(
        count("SELECT count(*) FROM keys WHERE digest='old-digest' AND project='demo'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM releases WHERE status='published' AND updated=100"),
        1
    );
    let saved: Vec<u8> = db
        .query_row(
            "SELECT signature FROM files WHERE arch='aarch64'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(saved, signature.as_ref());
    assert_eq!(fs::read(root.join("data/signing.key")).unwrap(), SEED);
    fs::write(root.join("site.toml"), "[server]\nlisten='127.0.0.1:0'\n").unwrap();
    migrate(root, true);
    assert_eq!(count("SELECT count(*) FROM auth_policy"), 1);
}

#[test]
fn corruption_and_missing_keys_never_commit_partial_upgrades() {
    for damage in [
        "artifact",
        "manifest",
        "record",
        "key",
        "wrong key",
        "incomplete",
    ] {
        let d = fixture(3);
        let root = d.path();
        let data = root.join("data");
        let path = data.join("distribution.sqlite3");
        let db = Connection::open(&path).unwrap();
        match damage {
            "artifact" => fs::write(
                data.join("releases")
                    .join("1".repeat(64))
                    .join("2".repeat(64)),
                b"linux binarZ",
            )
            .unwrap(),
            "key" => fs::remove_file(data.join("signing.key")).unwrap(),
            "wrong key" => fs::write(data.join("signing.key"), [8u8; 32]).unwrap(),
            "record" => db.execute_batch("UPDATE files SET arch='x86'").unwrap(),
            "manifest" => db
                .execute_batch("UPDATE manifests SET signature='{}'")
                .unwrap(),
            _ => db.execute_batch("UPDATE files SET ready=0").unwrap(),
        }
        drop(db);
        migrate(root, false);
        let db = Connection::open(path).unwrap();
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM manifests", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        assert!(
            !db.prepare("SELECT * FROM files")
                .unwrap()
                .column_names()
                .any(|c| c == "signature")
        );
    }
}

#[test]
fn upgrade_from_v0111_keeps_identity_sessions_settings_and_release_data() {
    let d = fixture(3);
    let root = d.path();
    let db = Connection::open(root.join("data/distribution.sqlite3")).unwrap();
    db.execute_batch(include_str!("../src/v4.sql")).unwrap();
    db.execute_batch(include_str!("../src/v0.1.11.sql"))
        .unwrap();
    let signer = Ed25519KeyPair::from_seed_unchecked(&SEED).unwrap();
    let signature = signer.sign(&Sha256::digest(PAYLOAD));
    db.execute(
        "UPDATE files SET signature=? WHERE ready=1",
        [signature.as_ref()],
    )
    .unwrap();
    db.execute_batch(r#"
        INSERT INTO distribution_version VALUES(1,'v0.1.11');
        UPDATE site SET settings='{"title":"Example","github":"https://example.org","mbps":73}';
        UPDATE auth_policy SET issuer='https://id.dn7.cn',client_digest='bound',environment='production';
        INSERT INTO dn7_users VALUES('123','alice','Alice',NULL,1,1,10,11,12);
        INSERT INTO dn7_sessions VALUES('session','123','device',X'CAFE',4000000000,4000000010,0);
        INSERT INTO events(at,actor,action,subject) VALUES(11,'dn7_id:123','login','');
    "#).unwrap();
    let text = |sql: &str| {
        db.query_row(sql, [], |row| row.get::<_, String>(0))
            .unwrap()
    };
    let schema_sql = "SELECT group_concat(sql) FROM (SELECT sql FROM sqlite_schema ORDER BY rowid)";
    let schema = text(schema_sql);
    let settings = text("SELECT settings FROM site");
    let cleanup = Command::new(env!("CARGO_BIN_EXE_dn7-distribution"))
        .current_dir(root)
        .args(["cleanup", "--config", "site.toml"])
        .output()
        .unwrap();
    assert!(!cleanup.status.success());
    assert!(String::from_utf8_lossy(&cleanup.stderr).contains("migrate"));
    migrate(root, true);
    migrate(root, true);
    assert_eq!(
        text("SELECT version FROM distribution_version"),
        concat!("v", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(text(schema_sql), schema);
    assert_eq!(text("SELECT settings FROM site"), settings);
    assert_eq!(
        text("SELECT client_digest FROM auth_policy WHERE environment='production'"),
        "bound"
    );
    assert_eq!(
        text(
            "SELECT hex(tokens) FROM dn7_sessions JOIN dn7_users USING(sub) WHERE sid='device' AND nickname='Alice'"
        ),
        "CAFE"
    );
    assert_eq!(
        text("SELECT actor FROM events WHERE action='login'"),
        "dn7_id:123"
    );
    assert_eq!(
        text("SELECT lower(hex(signature)) FROM files WHERE ready=1"),
        hex(signature.as_ref())
    );
    assert_eq!(
        text("SELECT target FROM pointers WHERE name='latest' AND project='demo'"),
        "v1.0.0"
    );
}

#[test]
fn existing_identity_profiles_survive_the_explicit_consolidation_of_the_unreleased_schema() {
    let d = fixture(3);
    let root = d.path();
    let db = Connection::open(root.join("data/distribution.sqlite3")).unwrap();
    db.execute_batch(include_str!("../src/v4.sql")).unwrap();
    migrate(root, true);
    db.execute_batch("INSERT INTO dn7_users VALUES('123','alice','Alice',NULL,1,1,10,11,12);
        INSERT INTO events(at,actor,action,subject) VALUES(11,'dn7_id:123','login','');
        CREATE TABLE admin(id INTEGER PRIMARY KEY,password TEXT NOT NULL,username TEXT NOT NULL);
        CREATE TABLE sessions(digest TEXT PRIMARY KEY,expires INTEGER NOT NULL);
        ALTER TABLE auth_policy DROP COLUMN environment;
        ALTER TABLE auth_policy ADD COLUMN require_dn7_id INTEGER DEFAULT 1;
        ALTER TABLE auth_policy ADD COLUMN admin_group TEXT;
        UPDATE auth_policy SET issuer='https://id.dn7.cn',client_digest='bound',admin_group='legacy';
        DROP TABLE admin_access_groups;").unwrap();
    migrate(root, true);
    migrate(root, true);
    let count = |q: &str| db.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        count("SELECT count(*) FROM dn7_users WHERE nickname='Alice'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM events WHERE actor='dn7_id:123'"),
        1
    );
    assert_eq!(
        count("SELECT count(*) FROM sqlite_master WHERE name IN ('sessions','admin')"),
        0
    );
    assert_eq!(
        count(
            "SELECT count(*) FROM auth_policy WHERE client_digest='bound' AND environment='production'"
        ),
        1
    );
    assert_eq!(count("SELECT count(*) FROM admin_access_groups"), 0);
}

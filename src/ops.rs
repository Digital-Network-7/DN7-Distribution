//! Online cleanup and asynchronous file reclamation share a maintenance lock.
use crate::store::*;
use std::{fs, path::Path};

fn valid(id: &str) -> Result<()> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BAD);
    }
    Ok(())
}
pub fn remove_batch_files(root: &Path, id: &str) -> Result<()> {
    valid(id)?;
    // A crash before the publication commit can leave pending files in either tree.
    for base in ["staging", "releases"] {
        let path = root.join(base).join(id);
        if path.try_exists()? {
            if !path.symlink_metadata()?.is_dir() {
                return Err(BAD);
            }
            fs::remove_dir_all(path)?;
        }
    }
    Ok(())
}

pub fn cleanup(root: &Path) -> Result<()> {
    let _maintenance = Store::maintenance_lock(root)?;
    let store = Store::for_cleanup(root)?;
    let mut db = store.conn.lock().map_err(|_| INTERNAL)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let threshold = now() - 7 * 86400;
    let rows = rows(
        &tx,
        // The live service must observe removal in its public snapshot before unlinking.
        "SELECT id,status FROM releases WHERE (status='removed' AND (purge=0 OR NOT ?1))
         OR (status='pending' AND updated<?2)
         UNION ALL
         SELECT subject,'discarded' FROM events e WHERE action='discarded'
         AND NOT EXISTS (SELECT 1 FROM releases WHERE id=e.subject)",
        rusqlite::params![store.online, threshold],
    )?;
    for row in &rows {
        let id = row["id"].as_str().ok_or(INTERNAL)?;
        valid(id)?;
        if row["status"] == "pending" {
            tx.execute("DELETE FROM releases WHERE id=? AND status='pending'", [id])?;
            event(&tx, "admin", "discarded", id)?;
        } else if row["status"] == "removed" {
            tx.execute("UPDATE files SET ready=0 WHERE release=?", [id])?;
        }
    }
    event(&tx, "admin", "cleanup", "")?;
    tx.commit()?;
    drop(db);
    for row in rows {
        remove_batch_files(root, row["id"].as_str().ok_or(INTERNAL)?)?;
    }
    for e in fs::read_dir(root.join("uploads"))? {
        let e = e?;
        if e.file_type()?.is_file()
            && e.file_name().to_string_lossy().starts_with(".tmp")
            && (!store.online
                || e.metadata()?
                    .modified()?
                    .elapsed()
                    .is_ok_and(|age| age.as_secs() > 7 * 86400))
        {
            fs::remove_file(e.path())?
        }
    }
    Ok(())
}

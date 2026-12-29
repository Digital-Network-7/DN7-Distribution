-- Applied in a single transaction to both empty and existing v1 stores.
ALTER TABLE files ADD COLUMN os TEXT;
ALTER TABLE files ADD COLUMN arch TEXT;
CREATE TABLE resolutions (
    project TEXT NOT NULL,
    track TEXT NOT NULL,
    os TEXT NOT NULL,
    arch TEXT NOT NULL,
    version TEXT NOT NULL,
    expires INTEGER NOT NULL,
    document TEXT NOT NULL,
    signature TEXT NOT NULL,
    PRIMARY KEY(project,track,os,arch),
    FOREIGN KEY(project,track) REFERENCES pointers(project,name) ON DELETE CASCADE
) WITHOUT ROWID;
PRAGMA user_version=2;

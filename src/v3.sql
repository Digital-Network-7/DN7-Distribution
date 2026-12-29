-- An empty dimension represents an omitted filter, never an unknown file attribute.
CREATE TABLE manifest_filters (
    release TEXT NOT NULL REFERENCES manifests(release) ON DELETE CASCADE,
    os TEXT NOT NULL,
    arch TEXT NOT NULL,
    document TEXT NOT NULL,
    signature TEXT NOT NULL,
    PRIMARY KEY(release,os,arch),
    CHECK(os<>'' OR arch<>'')
) WITHOUT ROWID;
PRAGMA user_version=3;

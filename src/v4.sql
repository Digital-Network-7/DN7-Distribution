-- Legacy manifests are checked before this work. The migrator backfills and
-- verifies every published file signature before committing the transaction.
ALTER TABLE files ADD COLUMN signature BLOB
    CHECK(signature IS NULL OR (typeof(signature)='blob' AND length(signature)=64));

DROP TABLE manifest_filters;
DROP TABLE resolutions;
DROP TABLE manifests;
ALTER TABLE pointers DROP COLUMN document;
ALTER TABLE pointers DROP COLUMN signature;
ALTER TABLE pointers DROP COLUMN expires;
ALTER TABLE pointers DROP COLUMN sequence;
PRAGMA user_version=4;

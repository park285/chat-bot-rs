DROP TABLE draw_image_context;

CREATE TABLE draw_image_blobs (
    blob_id BLOB NOT NULL PRIMARY KEY CHECK (length(blob_id) = 32),
    owner_id BLOB NOT NULL CHECK (length(owner_id) = 32),
    image_data BLOB NOT NULL CHECK (length(image_data) BETWEEN 1 AND 20971520),
    mime_type TEXT NOT NULL CHECK (length(mime_type) BETWEEN 1 AND 128),
    metadata_json BLOB NOT NULL CHECK (length(metadata_json) BETWEEN 2 AND 65536),
    stored_at INTEGER NOT NULL,
    expires_at INTEGER,
    valid_until INTEGER NOT NULL
) STRICT;

CREATE INDEX draw_image_blobs_expiry ON draw_image_blobs (min(coalesce(expires_at, valid_until), valid_until));
CREATE INDEX draw_image_blobs_owner ON draw_image_blobs (owner_id);

CREATE TABLE draw_image_scopes (
    scope_id BLOB NOT NULL PRIMARY KEY CHECK (length(scope_id) = 32),
    blob_id BLOB NOT NULL REFERENCES draw_image_blobs (blob_id) ON DELETE CASCADE,
    owner_id BLOB NOT NULL CHECK (length(owner_id) = 32),
    stored_at INTEGER NOT NULL,
    expires_at INTEGER,
    valid_until INTEGER NOT NULL
) STRICT;

CREATE INDEX draw_image_scopes_blob ON draw_image_scopes (blob_id);
CREATE INDEX draw_image_scopes_expiry ON draw_image_scopes (min(coalesce(expires_at, valid_until), valid_until));

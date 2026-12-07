CREATE TABLE emoticon_packs (
    name TEXT NOT NULL PRIMARY KEY CHECK (
        length(name) BETWEEN 1 AND 64
        AND name NOT GLOB '*[^a-z0-9_-]*'
    ),
    command TEXT NOT NULL CHECK (length(trim(command)) > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    content_sha256 BLOB NOT NULL CHECK (length(content_sha256) = 32),
    updated_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE emoticon_categories (
    pack_name TEXT NOT NULL REFERENCES emoticon_packs (name) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    aliases_json TEXT NOT NULL CHECK (json_valid(aliases_json) AND json_type(aliases_json) = 'array'),
    PRIMARY KEY (pack_name, position)
) STRICT, WITHOUT ROWID;

CREATE TABLE emoticon_blobs (
    sha256 BLOB NOT NULL PRIMARY KEY CHECK (length(sha256) = 32),
    byte_len INTEGER NOT NULL CHECK (byte_len BETWEEN 1 AND 10485760),
    data BLOB NOT NULL CHECK (length(data) = byte_len)
) STRICT;

CREATE TABLE emoticon_items (
    pack_name TEXT NOT NULL REFERENCES emoticon_packs (name) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    item_key TEXT NOT NULL CHECK (length(trim(item_key)) > 0),
    category_position INTEGER NOT NULL CHECK (category_position >= 0),
    file_path TEXT NOT NULL CHECK (length(trim(file_path)) > 0),
    content_type TEXT NOT NULL CHECK (content_type IN (
        'image/jpeg', 'image/png', 'image/webp', 'image/gif', 'image/bmp', 'image/x-icon'
    )),
    blob_sha256 BLOB NOT NULL REFERENCES emoticon_blobs (sha256),
    PRIMARY KEY (pack_name, position),
    CONSTRAINT fk_emoticon_items_category
        FOREIGN KEY (pack_name, category_position)
        REFERENCES emoticon_categories (pack_name, position)
        ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE INDEX idx_emoticon_items_blob ON emoticon_items (blob_sha256);

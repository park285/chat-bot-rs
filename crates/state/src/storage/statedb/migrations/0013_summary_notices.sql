CREATE TABLE chat_summary_notices (
    room_hash BLOB NOT NULL CHECK (length(room_hash) = 32),
    body_hash BLOB NOT NULL CHECK (length(body_hash) = 32),
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (room_hash, body_hash)
) STRICT;

CREATE INDEX idx_summary_notice_expiration ON chat_summary_notices (expires_at);

CREATE TABLE chat_summary_legacy_rooms (
    room_id TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;

INSERT INTO chat_summary_legacy_rooms (room_id)
SELECT room_id FROM chat_summary_cursors
UNION ALL
SELECT room_id FROM chat_summary_deliveries WHERE state = 'sending'
UNION ALL
SELECT room_id FROM chat_summary_deliveries WHERE state = 'confirmed'
ON CONFLICT (room_id) DO NOTHING;

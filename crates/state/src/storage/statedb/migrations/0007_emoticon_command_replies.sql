CREATE TABLE emoticon_command_replies (
    canonical_message_id TEXT NOT NULL PRIMARY KEY CHECK (trim(canonical_message_id) <> ''),
    room_id TEXT NOT NULL CHECK (trim(room_id) <> ''),
    user_id TEXT NOT NULL CHECK (trim(user_id) <> ''),
    pack_name TEXT NOT NULL,
    pack_revision INTEGER NOT NULL CHECK (pack_revision > 0),
    item_key TEXT NOT NULL,
    content_sha256 BLOB NOT NULL CHECK (length(content_sha256) = 32),
    client_request_id TEXT NOT NULL CHECK (trim(client_request_id) <> ''),
    content_type TEXT NOT NULL,
    data BLOB NOT NULL,
    state TEXT NOT NULL DEFAULT 'prepared' CHECK (state IN ('prepared', 'handoff_completed', 'outcome_unknown', 'failed')),
    created_at INTEGER NOT NULL,
    CHECK ((state = 'prepared' AND length(data) BETWEEN 1 AND 10485760)
        OR (state <> 'prepared' AND length(data) = 0))
) STRICT;

CREATE TRIGGER delete_emoticon_command_reply
AFTER DELETE ON iris_webhook_inbox
WHEN OLD.scope = 'chatbotrs'
BEGIN
    DELETE FROM emoticon_command_replies WHERE canonical_message_id = OLD.message_id;
END;

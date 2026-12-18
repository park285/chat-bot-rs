ALTER TABLE chat_summary_cursors ADD COLUMN revision INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0);

CREATE TABLE chat_summary_deliveries (
    canonical_message_id TEXT NOT NULL PRIMARY KEY CHECK (trim(canonical_message_id) <> ''),
    client_request_id TEXT NOT NULL UNIQUE CHECK (trim(client_request_id) <> ''),
    room_id TEXT NOT NULL CHECK (trim(room_id) <> ''),
    user_id TEXT NOT NULL CHECK (trim(user_id) <> ''),
    thread_id TEXT NOT NULL,
    target_cursor INTEGER NOT NULL CHECK (target_cursor > 0),
    expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
    inbox_id INTEGER,
    operation TEXT NOT NULL CHECK (operation IN ('advance', 'rebase')),
    state TEXT NOT NULL CHECK (state IN ('sending', 'confirmed', 'applied', 'rejected')),
    updated_at INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX idx_summary_confirmation
    ON chat_summary_deliveries (room_id, user_id, thread_id) WHERE state = 'confirmed';

CREATE UNIQUE INDEX idx_summary_sending_range
    ON chat_summary_deliveries (room_id, user_id, thread_id, expected_revision, target_cursor) WHERE state = 'sending';

CREATE TRIGGER prune_summary_delivery AFTER DELETE ON iris_webhook_inbox
BEGIN
    DELETE FROM chat_summary_deliveries
    WHERE canonical_message_id = OLD.message_id AND state <> 'confirmed';
END;

CREATE TRIGGER prune_detached_summary AFTER UPDATE OF state ON chat_summary_deliveries
WHEN NEW.state = 'applied' AND NEW.inbox_id IS NOT NULL
 AND NOT EXISTS (SELECT 1 FROM iris_webhook_inbox WHERE id = NEW.inbox_id)
BEGIN
    DELETE FROM chat_summary_deliveries WHERE canonical_message_id = NEW.canonical_message_id;
END;

/* fragment:prepare */
CREATE TABLE IF NOT EXISTS chatbot_draw_context_0004 (scope_id BLOB NOT NULL PRIMARY KEY, owner_id BLOB NOT NULL, blob_id BLOB NOT NULL, image_data BLOB NOT NULL, mime_type TEXT NOT NULL, metadata_json BLOB NOT NULL, stored_at INTEGER NOT NULL, expires_at INTEGER, valid_until INTEGER NOT NULL) STRICT;

/* fragment:finish */
DROP TABLE chatbot_draw_context_0004;

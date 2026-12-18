INSERT INTO session_turn_applications (session_id, canonical_message_id, applied_at)
VALUES (?1, ?2, ?3)
ON CONFLICT (canonical_message_id) DO NOTHING

INSERT INTO session_catalog_active (room_id, user_id, session_id, expires_at, activation_id)
VALUES (?1, ?2, ?3, ?4, randomblob(16))
ON CONFLICT (room_id, user_id) DO UPDATE SET
    session_id = excluded.session_id, expires_at = excluded.expires_at,
    activation_id = excluded.activation_id

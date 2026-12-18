INSERT INTO nickname_projection_negative_queries (room_id, query, observed_head, expires_at)
VALUES (?1, ?2, ?3, ?5 + ?4)
ON CONFLICT (room_id, query) DO UPDATE SET
    observed_head = excluded.observed_head,
    expires_at = excluded.expires_at

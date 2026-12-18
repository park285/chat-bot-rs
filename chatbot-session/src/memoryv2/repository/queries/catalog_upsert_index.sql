INSERT INTO session_catalog_index (room_id, user_id, session_id, score, expires_at)
VALUES (?1, ?2, ?3, ?4, (SELECT expires_at FROM session_catalog_index WHERE room_id = ?1 AND user_id = ?2 LIMIT 1))
ON CONFLICT (room_id, user_id, session_id) DO UPDATE SET score = excluded.score WHERE NOT ?5

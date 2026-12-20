DELETE FROM nickname_projection_negative_queries
WHERE room_id = ?1 AND expires_at <= ?2

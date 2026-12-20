DELETE FROM nickname_projection_negative_queries
WHERE room_id = ?1
  AND query IN (
      SELECT query
      FROM nickname_projection_negative_queries
      WHERE room_id = ?1
      ORDER BY expires_at DESC, query DESC
      LIMIT -1 OFFSET ?2
  )

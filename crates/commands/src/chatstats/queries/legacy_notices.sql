SELECT applied_at_ms / 1000 FROM sqlitedb_migrations AS m
WHERE m.version = 13 AND m.applied_at_ms >= ?2
  AND EXISTS (SELECT 1 FROM chat_summary_legacy_rooms WHERE room_id = ?1)

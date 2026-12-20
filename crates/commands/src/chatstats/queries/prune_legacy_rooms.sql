DELETE FROM chat_summary_legacy_rooms
WHERE room_id IN (
    SELECT room_id FROM chat_summary_legacy_rooms ORDER BY room_id
    LIMIT CASE WHEN (SELECT applied_at_ms FROM sqlitedb_migrations WHERE version = 13) < ?1
               THEN 64 ELSE 0 END
)

INSERT INTO nickname_projection_events
    (room_id, source_log_id, user_id, previous_display_name, current_display_name, created_at_ms)
VALUES (?1, ?2, ?3, ?4, ?5, ?6)
ON CONFLICT (room_id, user_id, source_log_id) DO UPDATE SET
    previous_display_name = excluded.previous_display_name,
    current_display_name = excluded.current_display_name,
    created_at_ms = excluded.created_at_ms

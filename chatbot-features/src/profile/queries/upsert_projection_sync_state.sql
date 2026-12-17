INSERT INTO nickname_projection_sync_state
    (room_id, as_of_source_log_id, iris_head_source_log_id, complete, built_at, expires_at, status)
VALUES (?1, ?2, ?2, 1, ?5, ?5 + ?3, ?4)
ON CONFLICT (room_id) DO UPDATE SET
    as_of_source_log_id = excluded.as_of_source_log_id,
    iris_head_source_log_id = max(nickname_projection_sync_state.iris_head_source_log_id, excluded.iris_head_source_log_id),
    complete = 1,
    built_at = excluded.built_at,
    expires_at = excluded.expires_at,
    status = excluded.status

INSERT INTO nickname_projection_sync_state
    (room_id, as_of_source_log_id, iris_head_source_log_id, complete, built_at, expires_at, status)
VALUES (?1, 0, ?2, 0, ?3, ?3, 'stale')
ON CONFLICT (room_id) DO UPDATE SET
    iris_head_source_log_id = max(nickname_projection_sync_state.iris_head_source_log_id, excluded.iris_head_source_log_id)

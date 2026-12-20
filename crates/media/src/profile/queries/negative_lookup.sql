SELECT EXISTS (
    SELECT 1
    FROM nickname_projection_negative_queries AS n
    LEFT JOIN nickname_projection_sync_state AS s ON s.room_id = n.room_id
    WHERE n.room_id = ?1
      AND n.query = ?2
      AND n.expires_at > ?3
      AND n.observed_head >= coalesce(s.iris_head_source_log_id, 0)
)

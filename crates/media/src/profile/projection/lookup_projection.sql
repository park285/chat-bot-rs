WITH valid_state AS (
    SELECT EXISTS (
        SELECT 1
        FROM nickname_projection_sync_state
        WHERE room_id = ?1
          AND complete = 1
          AND expires_at > ?5
          AND as_of_source_log_id >= iris_head_source_log_id
          AND status = ?3
    ) AS valid
), history AS (
    SELECT user_id, previous_display_name, current_display_name, created_at_ms, source_log_id
    FROM (
        SELECT
            e.user_id,
            e.previous_display_name,
            e.current_display_name,
            e.created_at_ms,
            e.source_log_id,
            row_number() OVER (
                PARTITION BY e.user_id
                ORDER BY e.created_at_ms DESC, e.source_log_id DESC
            ) AS recency_rank
        FROM nickname_projection_events AS e
        WHERE e.room_id = ?1
          AND e.user_id IN (
              SELECT m.user_id
              FROM nickname_projection_events AS m
              WHERE (SELECT valid FROM valid_state)
                AND m.room_id = ?1
                AND (m.previous_display_name = ?2 OR m.current_display_name = ?2)
          )
    ) AS ranked
    WHERE recency_rank <= ?4
)
SELECT
    (SELECT valid FROM valid_state) AS projection_valid,
    h.user_id,
    h.previous_display_name,
    h.current_display_name,
    h.created_at_ms
FROM valid_state
LEFT JOIN history AS h ON true
ORDER BY h.user_id ASC NULLS LAST,
         h.created_at_ms DESC NULLS LAST,
         h.source_log_id DESC NULLS LAST

DELETE FROM admin_ai_observations WHERE id IN (
    SELECT id FROM admin_ai_observations
    WHERE started_at < ?1
    ORDER BY started_at, id
    LIMIT 1000
)

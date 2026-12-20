DELETE FROM observed_image_context WHERE scope_id IN (
    SELECT scope_id FROM observed_image_context
    WHERE min(coalesce(expires_at, valid_until), valid_until) <= ?2
    ORDER BY min(coalesce(expires_at, valid_until), valid_until) LIMIT ?1
)

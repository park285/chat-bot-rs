DELETE FROM observed_image_context WHERE scope_id IN (
    SELECT scope_id FROM observed_image_context INDEXED BY observed_image_context_age
    WHERE min(coalesce(expires_at, valid_until), valid_until) > ?1
    ORDER BY indexed_at_ms, scope_key
    LIMIT max((SELECT count(*) FROM observed_image_context WHERE min(coalesce(expires_at, valid_until), valid_until) > ?1) - ?2, 0)
)

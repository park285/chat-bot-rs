SELECT payload FROM observed_image_context
WHERE scope_id = ?1 AND min(coalesce(expires_at, valid_until), valid_until) > ?2

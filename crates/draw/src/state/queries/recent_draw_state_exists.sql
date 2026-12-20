SELECT EXISTS (
    SELECT 1 FROM draw_image_scopes
    WHERE scope_id IN (SELECT unhex(scopes.value) FROM json_each(?1) AS scopes)
        AND stored_at > ?2 AND min(coalesce(expires_at, valid_until), valid_until) > ?3
)

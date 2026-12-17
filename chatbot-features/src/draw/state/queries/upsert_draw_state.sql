INSERT INTO draw_image_scopes (scope_id, blob_id, owner_id, stored_at, expires_at, valid_until)
SELECT unhex(scopes.value), ?2, ?3, ?4, ?5, ?6 FROM json_each(?1) AS scopes WHERE true
ON CONFLICT (scope_id) DO UPDATE SET
    blob_id = excluded.blob_id,
    owner_id = excluded.owner_id,
    stored_at = excluded.stored_at,
    expires_at = excluded.expires_at,
    valid_until = excluded.valid_until

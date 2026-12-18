SELECT scopes.key + 1, b.blob_id, length(b.image_data), b.mime_type, b.metadata_json
FROM json_each(?1) AS scopes
JOIN draw_image_scopes AS s ON s.scope_id = unhex(scopes.value)
JOIN draw_image_blobs AS b ON b.blob_id = s.blob_id
WHERE min(coalesce(s.expires_at, s.valid_until), s.valid_until) > ?2
    AND min(coalesce(b.expires_at, b.valid_until), b.valid_until) > ?2
ORDER BY scopes.key

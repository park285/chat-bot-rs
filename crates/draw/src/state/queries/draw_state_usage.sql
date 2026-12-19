SELECT count(*), coalesce(sum(length(image_data) + length(metadata_json)), 0),
    count(*) FILTER (WHERE owner_id = ?2),
    coalesce(sum(length(image_data) + length(metadata_json)) FILTER (WHERE owner_id = ?2), 0)
FROM draw_image_blobs AS b
WHERE min(coalesce(b.expires_at, b.valid_until), b.valid_until) > ?3
    AND (
        NOT EXISTS (
            SELECT 1 FROM draw_image_scopes AS s
            WHERE s.blob_id = b.blob_id
                AND s.scope_id IN (SELECT unhex(scopes.value) FROM json_each(?1) AS scopes)
        )
        OR EXISTS (
            SELECT 1 FROM draw_image_scopes AS s
            WHERE s.blob_id = b.blob_id
                AND s.scope_id NOT IN (SELECT unhex(scopes.value) FROM json_each(?1) AS scopes)
        )
    )

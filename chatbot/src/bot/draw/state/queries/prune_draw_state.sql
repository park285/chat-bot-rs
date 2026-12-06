DELETE FROM draw_image_blobs WHERE blob_id IN (
    SELECT blob_id FROM draw_image_blobs
    WHERE min(coalesce(expires_at, valid_until), valid_until) <= ?2
    ORDER BY min(coalesce(expires_at, valid_until), valid_until) LIMIT ?1
)

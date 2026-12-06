DELETE FROM draw_image_blobs
WHERE NOT EXISTS (
    SELECT 1 FROM draw_image_scopes AS s WHERE s.blob_id = draw_image_blobs.blob_id
)

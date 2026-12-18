INSERT INTO draw_image_blobs (blob_id, owner_id, image_data, mime_type, metadata_json, stored_at, expires_at, valid_until)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
ON CONFLICT (blob_id) DO UPDATE SET
    owner_id = excluded.owner_id,
    image_data = excluded.image_data,
    mime_type = excluded.mime_type,
    metadata_json = excluded.metadata_json,
    stored_at = excluded.stored_at,
    expires_at = excluded.expires_at,
    valid_until = excluded.valid_until

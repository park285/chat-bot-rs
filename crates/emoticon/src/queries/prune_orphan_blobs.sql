DELETE FROM emoticon_blobs
WHERE NOT EXISTS (
    SELECT 1
    FROM emoticon_items
    WHERE emoticon_items.blob_sha256 = emoticon_blobs.sha256
);

SELECT position, item_key, category_position, file_path, content_type, blob_sha256
FROM emoticon_items
WHERE pack_name = ?1
ORDER BY position;

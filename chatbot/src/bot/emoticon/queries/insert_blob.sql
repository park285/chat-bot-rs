INSERT INTO emoticon_blobs (sha256, byte_len, data)
VALUES (?1, ?2, ?3)
ON CONFLICT (sha256) DO NOTHING;

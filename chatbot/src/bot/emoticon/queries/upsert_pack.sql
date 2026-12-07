INSERT INTO emoticon_packs (name, command, revision, content_sha256, updated_at)
VALUES (?1, ?2, 1, ?3, ?4)
ON CONFLICT (name) DO UPDATE SET
    command = excluded.command,
    revision = emoticon_packs.revision + 1,
    content_sha256 = excluded.content_sha256,
    updated_at = excluded.updated_at
RETURNING revision;

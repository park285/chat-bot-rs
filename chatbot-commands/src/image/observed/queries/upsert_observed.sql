INSERT INTO observed_image_context (scope_key, scope_id, payload, indexed_at_ms, stored_at, expires_at, valid_until)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
ON CONFLICT (scope_id) DO UPDATE SET
payload = excluded.payload, indexed_at_ms = excluded.indexed_at_ms, stored_at = excluded.stored_at,
expires_at = excluded.expires_at, valid_until = excluded.valid_until
WHERE observed_image_context.stored_at <= excluded.stored_at

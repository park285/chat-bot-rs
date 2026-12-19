INSERT INTO chatbot_admin_audit (created_utc, payload, expires_at) VALUES (?1, ?2,
(SELECT expires_at FROM chatbot_admin_audit WHERE expires_at IS NULL OR expires_at > ?3 ORDER BY id DESC LIMIT 1))

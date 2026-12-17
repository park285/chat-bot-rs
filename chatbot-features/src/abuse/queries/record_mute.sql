INSERT INTO chatbot_abuse_state (subject, kind, value, expires_at)
VALUES (?1, 'mute', 1, ?3 + ?2)
ON CONFLICT (subject, kind) DO UPDATE SET expires_at = excluded.expires_at

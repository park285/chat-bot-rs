INSERT INTO chatbot_abuse_state (subject, kind, value, expires_at)
VALUES (?1, 'vio', 1, ?3 + ?2)
ON CONFLICT (subject, kind) DO UPDATE SET
    value = iif(chatbot_abuse_state.expires_at <= ?3, 1, chatbot_abuse_state.value + 1),
    expires_at = iif(chatbot_abuse_state.expires_at > ?3, chatbot_abuse_state.expires_at, ?3 + ?2)
RETURNING value

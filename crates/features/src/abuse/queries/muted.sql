SELECT EXISTS (
    SELECT 1 FROM chatbot_abuse_state
    WHERE subject = ?1 AND kind = 'mute' AND (expires_at IS NULL OR expires_at > ?2)
)

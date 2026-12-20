DELETE FROM chatbot_abuse_state
WHERE rowid IN (
    SELECT rowid FROM chatbot_abuse_state WHERE expires_at <= ?2 ORDER BY expires_at LIMIT ?1
)

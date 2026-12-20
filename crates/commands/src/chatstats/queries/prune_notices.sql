DELETE FROM chat_summary_notices
WHERE rowid IN (
    SELECT rowid FROM chat_summary_notices
    WHERE expires_at <= ?1 ORDER BY expires_at LIMIT 64
)

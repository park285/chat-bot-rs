DELETE FROM chatbot_admin_audit WHERE id IN (
    SELECT id FROM chatbot_admin_audit WHERE created_utc < ?1 OR expires_at <= ?3
    ORDER BY id LIMIT ?2
)

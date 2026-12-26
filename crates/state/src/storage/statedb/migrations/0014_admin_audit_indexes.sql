CREATE INDEX IF NOT EXISTS idx_chatbot_admin_audit_created_utc_id
    ON chatbot_admin_audit (created_utc, id);
CREATE INDEX IF NOT EXISTS idx_chatbot_admin_audit_expires_at_id
    ON chatbot_admin_audit (expires_at, id);

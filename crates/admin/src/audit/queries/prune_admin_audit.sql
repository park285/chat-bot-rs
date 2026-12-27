WITH expired AS NOT MATERIALIZED (
    SELECT id FROM chatbot_admin_audit WHERE created_utc < (SELECT ?1)
    UNION ALL
    SELECT id FROM chatbot_admin_audit INDEXED BY idx_chatbot_admin_audit_expires_at_id
    WHERE expires_at <= (SELECT ?3) AND created_utc >= (SELECT ?1)
), overflow AS (
    SELECT 1 FROM expired LIMIT 1 OFFSET ?2
), by_expiry AS (
    SELECT id FROM expired LIMIT iif(EXISTS (SELECT 1 FROM overflow), 0, ?2)
), by_id AS (
    SELECT id FROM chatbot_admin_audit NOT INDEXED
    WHERE created_utc < ?1 OR expires_at <= ?3
    ORDER BY id LIMIT iif(EXISTS (SELECT 1 FROM overflow), ?2, 0)
)
DELETE FROM chatbot_admin_audit WHERE id IN (
    SELECT id FROM by_expiry UNION ALL SELECT id FROM by_id
)

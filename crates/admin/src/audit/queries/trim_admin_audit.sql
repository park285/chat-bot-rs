DELETE FROM chatbot_admin_audit WHERE id <=
(SELECT id FROM chatbot_admin_audit ORDER BY id DESC LIMIT 1 OFFSET ?1)

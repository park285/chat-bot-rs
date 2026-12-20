UPDATE chat_summary_deliveries SET state = ?3, updated_at = ?2
WHERE canonical_message_id = ?1 AND state = 'sending'

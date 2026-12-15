UPDATE chat_summary_deliveries SET state = 'applied', updated_at = ?2
WHERE canonical_message_id = ?1 AND state = 'confirmed'

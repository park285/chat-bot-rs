DELETE FROM session_context_parts WHERE session_id = ?1 AND part = 'applied_exchanges'
AND NOT EXISTS (SELECT 1 FROM session_context_items WHERE session_id = ?1 AND part = 'applied_exchanges')

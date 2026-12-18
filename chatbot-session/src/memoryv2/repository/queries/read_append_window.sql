SELECT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = ?1 AND room_id = ?2 AND user_id = ?3)
AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = ?1),
?4 <> '' AND (
    EXISTS (SELECT 1 FROM session_context_items WHERE session_id = ?1 AND part = 'applied_exchanges' AND item_key = ?4)
    OR EXISTS (SELECT 1 FROM session_turn_applications WHERE session_id = ?1 AND canonical_message_id = ?4)
),
(SELECT body FROM session_context_parts WHERE session_id = ?1 AND part = 'recent_meta'),
EXISTS (SELECT 1 FROM session_context_parts WHERE session_id = ?1 AND part = 'recent'),
(SELECT count(*) FROM session_context_parts WHERE session_id = ?1 AND part IN ('state', 'meta', 'segments')),
coalesce((SELECT ordinal FROM session_context_items WHERE session_id = ?1 AND part = 'recent' AND ordinal IS NOT NULL ORDER BY ordinal LIMIT 1), 0),
coalesce((SELECT ordinal FROM session_context_items WHERE session_id = ?1 AND part = 'recent' AND ordinal IS NOT NULL ORDER BY ordinal DESC LIMIT 1), 0)

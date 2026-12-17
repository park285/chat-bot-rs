SELECT p.part, iif(p.part = 'recent', i.body, p.body), coalesce(i.ordinal, 0) AS ordinal
FROM session_context_parts p LEFT JOIN session_context_items i ON p.part = 'recent' AND (p.session_id, p.part) = (i.session_id, i.part)
WHERE p.session_id = ?1 AND p.part IN ('recent', 'recent_meta', 'state', 'meta', 'segments') AND (p.expires_at IS NULL OR p.expires_at > ?2)
UNION ALL SELECT 'tombstone', '', 0 FROM session_deletion_tombstones WHERE session_id = ?1
ORDER BY 1, 3

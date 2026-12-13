SELECT i.session_id
FROM session_catalog_index AS i
JOIN session_metadata AS m
  ON m.room_id = i.room_id
 AND m.user_id = i.user_id
 AND m.session_id = i.session_id
WHERE i.room_id = ?1
  AND i.user_id = ?2
  AND (i.expires_at IS NULL OR i.expires_at > ?3)
  AND length(i.session_id) = 26
  AND substr(i.session_id, 1, 1) GLOB '[0-7]'
  AND upper(i.session_id) NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'
  AND NOT (m.pinned != 0 AND (m.pin_expires_at IS NULL OR m.pin_expires_at > ?3))
  AND NOT EXISTS (
      SELECT 1
      FROM session_deletion_tombstones AS t
      WHERE t.session_id = i.session_id
  )
  AND NOT EXISTS (
      SELECT 1
      FROM question_reply_outbox AS outbox
      WHERE outbox.active_session_id = i.session_id
        AND outbox.active_session_id <> ''
        AND outbox.state IN ('staged', 'delivered')
  )
  AND NOT EXISTS (
      SELECT 1
      FROM draw_operations AS draw
      WHERE draw.session_id = i.session_id
        AND draw.session_id <> ''
        AND draw.state IN ('reserved', 'provider_started')
  )
ORDER BY EXISTS (
             SELECT 1
             FROM session_catalog_active AS a
             WHERE a.room_id = i.room_id
               AND a.user_id = i.user_id
               AND a.session_id = i.session_id
               AND (a.expires_at IS NULL OR a.expires_at > ?3)
         ) ASC,
         EXISTS (
             SELECT 1
             FROM session_context_parts AS p
             WHERE p.session_id = i.session_id
               AND (p.expires_at IS NULL OR p.expires_at > ?3)
         ) ASC,
         i.score ASC,
         m.updated_at ASC,
         m.seq ASC,
         i.session_id ASC
LIMIT ?4

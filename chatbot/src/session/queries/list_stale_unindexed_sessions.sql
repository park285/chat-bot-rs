SELECT m.room_id, m.user_id, m.session_id
FROM session_metadata AS m
WHERE m.updated_at <= ?1
  AND length(m.session_id) = 26
  AND substr(m.session_id, 1, 1) GLOB '[0-7]'
  AND upper(m.session_id) NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'
  AND m.room_id <> ''
  AND trim(m.room_id, char(9, 10, 11, 12, 13, 32)) = m.room_id
  AND m.user_id <> ''
  AND trim(m.user_id, char(9, 10, 11, 12, 13, 32)) = m.user_id
  AND NOT (m.pinned != 0 AND (m.pin_expires_at IS NULL OR m.pin_expires_at > ?2))
  AND NOT EXISTS (
      SELECT 1
      FROM session_catalog_index AS i
      WHERE i.room_id = m.room_id
        AND i.user_id = m.user_id
        AND i.session_id = m.session_id
        AND (i.expires_at IS NULL OR i.expires_at > ?2)
  )
  AND NOT EXISTS (
      SELECT 1
      FROM session_catalog_active AS a
      WHERE a.room_id = m.room_id
        AND a.user_id = m.user_id
        AND a.session_id = m.session_id
        AND (a.expires_at IS NULL OR a.expires_at > ?2)
  )
  AND NOT EXISTS (
      SELECT 1
      FROM session_context_parts AS p
      WHERE p.session_id = m.session_id
        AND (p.expires_at IS NULL OR p.expires_at > ?2)
  )
  AND NOT EXISTS (
      SELECT 1
      FROM session_deletion_tombstones AS t
      WHERE t.session_id = m.session_id
  )
  AND NOT EXISTS (
      SELECT 1
      FROM question_reply_outbox AS outbox
      WHERE outbox.active_session_id = m.session_id
        AND outbox.active_session_id <> ''
        AND outbox.state IN ('staged', 'delivered')
  )
  AND NOT EXISTS (
      SELECT 1
      FROM draw_operations AS draw
      WHERE draw.session_id = m.session_id
        AND draw.session_id <> ''
        AND draw.state IN ('reserved', 'provider_started')
  )
ORDER BY m.updated_at ASC, m.seq ASC, m.session_id ASC
LIMIT ?3

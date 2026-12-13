WITH ranked AS (
    SELECT i.room_id,
           i.user_id,
           i.session_id,
           i.score,
           m.updated_at,
           m.seq,
           (m.pinned != 0 AND (m.pin_expires_at IS NULL OR m.pin_expires_at > ?2)) AS is_pinned,
           EXISTS (
               SELECT 1
               FROM session_catalog_active AS a
               WHERE a.room_id = i.room_id
                 AND a.user_id = i.user_id
                 AND a.session_id = i.session_id
                 AND (a.expires_at IS NULL OR a.expires_at > ?2)
           ) AS is_active,
           EXISTS (
               SELECT 1
               FROM session_context_parts AS p
               WHERE p.session_id = i.session_id
                 AND (p.expires_at IS NULL OR p.expires_at > ?2)
           ) AS has_live_context,
           EXISTS (
               SELECT 1
               FROM session_deletion_tombstones AS t
               WHERE t.session_id = i.session_id
           ) AS has_tombstone,
           EXISTS (
               SELECT 1
               FROM question_reply_outbox AS outbox
               WHERE outbox.active_session_id = i.session_id
                 AND outbox.active_session_id <> ''
                 AND outbox.state IN ('staged', 'delivered')
           ) AS has_pending_reply,
           EXISTS (
               SELECT 1
               FROM draw_operations AS draw
               WHERE draw.session_id = i.session_id
                 AND draw.session_id <> ''
                 AND draw.state IN ('reserved', 'provider_started')
           ) AS has_active_draw,
           (length(i.session_id) = 26
               AND substr(i.session_id, 1, 1) GLOB '[0-7]'
               AND upper(i.session_id) NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'
               AND i.room_id <> ''
               AND trim(i.room_id, char(9, 10, 11, 12, 13, 32)) = i.room_id
               AND i.user_id <> ''
               AND trim(i.user_id, char(9, 10, 11, 12, 13, 32)) = i.user_id) AS is_canonical
    FROM session_catalog_index AS i
    JOIN session_metadata AS m
      ON m.room_id = i.room_id
     AND m.user_id = i.user_id
     AND m.session_id = i.session_id
    WHERE i.expires_at IS NULL OR i.expires_at > ?2
),
ordered AS (
    SELECT room_id,
           user_id,
           session_id,
           score,
           updated_at,
           seq,
           is_pinned,
           is_active,
           has_live_context,
           has_tombstone,
           has_pending_reply,
           has_active_draw,
           is_canonical,
           ROW_NUMBER() OVER (
               PARTITION BY room_id, user_id
               ORDER BY is_pinned DESC,
                        is_active DESC,
                        has_tombstone DESC,
                        has_pending_reply DESC,
                        has_active_draw DESC,
                        is_canonical ASC,
                        has_live_context DESC,
                        score DESC,
                        updated_at DESC,
                        seq DESC,
                        session_id DESC
           ) AS keep_rank
    FROM ranked
)
SELECT room_id, user_id, session_id
FROM ordered
WHERE keep_rank > ?1
  AND NOT is_pinned
  AND NOT is_active
  AND NOT has_tombstone
  AND NOT has_pending_reply
  AND NOT has_active_draw
  AND is_canonical
ORDER BY has_live_context ASC, score ASC, updated_at ASC, seq ASC, session_id ASC
LIMIT ?3

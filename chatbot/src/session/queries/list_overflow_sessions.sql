WITH sessions AS NOT MATERIALIZED (
    SELECT i.room_id,
           i.user_id,
           i.session_id,
           i.score,
           m.updated_at,
           m.seq,
           EXISTS (
               SELECT 1
               FROM session_context_parts AS p
               WHERE p.session_id = i.session_id
                 AND (p.expires_at IS NULL OR p.expires_at > ?2)
           ) AS has_live_context,
           ((m.pinned != 0 AND (m.pin_expires_at IS NULL OR m.pin_expires_at > ?2))
            OR EXISTS (
               SELECT 1
               FROM session_catalog_active AS a
               WHERE a.room_id = i.room_id
                 AND a.user_id = i.user_id
                 AND a.session_id = i.session_id
                 AND (a.expires_at IS NULL OR a.expires_at > ?2)
           )
            OR EXISTS (
               SELECT 1
               FROM session_deletion_tombstones AS t
               WHERE t.session_id = i.session_id
           )
            OR EXISTS (
               SELECT 1
               FROM question_reply_outbox AS outbox
               WHERE outbox.active_session_id = i.session_id
                 AND outbox.active_session_id <> ''
                 AND outbox.state IN ('staged', 'delivered')
           )
            OR EXISTS (
               SELECT 1
               FROM draw_operations AS draw
               WHERE draw.session_id = i.session_id
                 AND draw.session_id <> ''
                 AND draw.state IN ('reserved', 'provider_started')
           )
            OR NOT (length(i.session_id) = 26
               AND substr(i.session_id, 1, 1) GLOB '[0-7]'
               AND upper(i.session_id) NOT GLOB '*[^0-9A-HJKMNP-TV-Z]*'
               AND i.room_id <> ''
               AND trim(i.room_id, char(9, 10, 11, 12, 13, 32)) = i.room_id
               AND i.user_id <> ''
               AND trim(i.user_id, char(9, 10, 11, 12, 13, 32)) = i.user_id)) AS protected
    FROM session_catalog_index AS i
    JOIN session_metadata AS m
      ON m.room_id = i.room_id
     AND m.user_id = i.user_id
     AND m.session_id = i.session_id
    WHERE i.expires_at IS NULL OR i.expires_at > ?2
),
excess AS MATERIALIZED (
    SELECT room_id, user_id
    FROM session_catalog_index
    WHERE ?3 IS NULL AND (expires_at IS NULL OR expires_at > ?2)
    GROUP BY room_id, user_id
    HAVING count(*) > ?1
),
ranked AS MATERIALIZED (
    SELECT s.*
    FROM excess AS x
    CROSS JOIN sessions AS s ON s.room_id = x.room_id AND s.user_id = x.user_id
),
ordered AS (
    SELECT *,
           ROW_NUMBER() OVER (
               PARTITION BY room_id, user_id
               ORDER BY protected DESC, has_live_context DESC,
                        score DESC, updated_at DESC, seq DESC, session_id DESC
           ) AS keep_rank
    FROM ranked
),
eligible AS (
    SELECT room_id, user_id, session_id, has_live_context, score, updated_at, seq
    FROM ordered
    WHERE NOT protected AND keep_rank > ?1
    UNION ALL
    SELECT c.room_id, c.user_id, c.session_id, c.has_live_context, c.score, c.updated_at, c.seq
    FROM json_each(?3) AS proposed
    CROSS JOIN sessions AS c ON c.session_id = (proposed.value ->> 2)
    WHERE c.room_id = (proposed.value ->> 0) AND c.user_id = (proposed.value ->> 1)
      AND NOT c.protected
      AND EXISTS (
          SELECT 1 FROM sessions AS other
          WHERE other.room_id = c.room_id AND other.user_id = c.user_id
            AND ((other.has_live_context, other.score, other.updated_at, other.seq, other.session_id)
               > (c.has_live_context, c.score, c.updated_at, c.seq, c.session_id)
              OR other.protected)
          LIMIT 1 OFFSET ?1 - 1
      )
)
SELECT room_id, user_id, session_id
FROM eligible
ORDER BY has_live_context ASC, score ASC, updated_at ASC, seq ASC, session_id ASC
LIMIT ?4

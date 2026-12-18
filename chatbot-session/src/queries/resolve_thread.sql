WITH candidates AS (
    SELECT metadata.session_id, metadata.room_id, metadata.user_id, metadata.thread_id,
           metadata.seq, metadata.preview, metadata.turn_count,
           metadata.pinned AND (metadata.pin_expires_at IS NULL OR metadata.pin_expires_at > ?4) AS pinned,
           metadata.created_at, metadata.updated_at,
           'exact_metadata' AS resolution_source, 0 AS resolution_priority
    FROM session_metadata AS metadata
    WHERE metadata.room_id = ?1
      AND metadata.user_id = ?2
      AND metadata.thread_id = ?3

    UNION ALL

    SELECT metadata.session_id, metadata.room_id, metadata.user_id, metadata.thread_id,
           metadata.seq, metadata.preview, metadata.turn_count,
           metadata.pinned AND (metadata.pin_expires_at IS NULL OR metadata.pin_expires_at > ?4) AS pinned,
           metadata.created_at, metadata.updated_at,
           'durable_binding' AS resolution_source, 1 AS resolution_priority
    FROM session_thread_bindings AS binding
    JOIN session_metadata AS metadata
      ON metadata.room_id = binding.room_id
     AND metadata.user_id = binding.user_id
     AND metadata.session_id = binding.session_id
    WHERE binding.room_id = ?1
      AND binding.user_id = ?2
      AND binding.thread_id = ?3
      AND binding.binding_kind = 'explicit_load'

    UNION ALL

    SELECT metadata.session_id, metadata.room_id, metadata.user_id, metadata.thread_id,
           metadata.seq, metadata.preview, metadata.turn_count,
           metadata.pinned AND (metadata.pin_expires_at IS NULL OR metadata.pin_expires_at > ?4) AS pinned,
           metadata.created_at, metadata.updated_at,
           'implicit_reply' AS resolution_source, 2 AS resolution_priority
    FROM session_thread_bindings AS binding
    JOIN session_metadata AS metadata
      ON metadata.room_id = binding.room_id
     AND metadata.user_id = binding.user_id
     AND metadata.session_id = binding.session_id
    WHERE binding.room_id = ?1
      AND binding.user_id = ?2
      AND binding.thread_id = ?3
      AND binding.binding_kind = 'implicit_reply'
)
SELECT session_id, room_id, user_id, thread_id, seq, coalesce(preview,''),
       turn_count, pinned, created_at, updated_at,
       resolution_source
FROM candidates
ORDER BY resolution_priority, updated_at DESC, seq DESC
LIMIT 1

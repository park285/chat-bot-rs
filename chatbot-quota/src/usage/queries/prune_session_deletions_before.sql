DELETE FROM session_deletion_tombstones
WHERE session_id IN (
    SELECT session_id
    FROM session_deletion_tombstones
    WHERE deleted_at < ?1
      AND state = 'deleted'
      AND NOT EXISTS (
          SELECT 1
          FROM session_metadata
          WHERE session_metadata.session_id = session_deletion_tombstones.session_id
      )
    ORDER BY deleted_at, session_id
    LIMIT ?2
)

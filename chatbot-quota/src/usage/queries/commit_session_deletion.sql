UPDATE session_deletion_tombstones
SET state = 'deleted',
    deleted_at = iif(state = 'deleting', ?2, deleted_at)
WHERE session_id = ?1
  AND state IN ('deleting', 'deleted')

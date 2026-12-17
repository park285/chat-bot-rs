INSERT INTO session_deletion_tombstones (session_id, state, deleted_at)
VALUES (?1, 'deleting', ?2)
ON CONFLICT (session_id) DO UPDATE SET state = session_deletion_tombstones.state

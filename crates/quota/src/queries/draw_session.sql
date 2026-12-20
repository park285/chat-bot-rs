SELECT session_id FROM draw_operations AS op
WHERE op.message_id = ?1 AND op.room_id = ?2 AND op.user_id = ?3
  AND op.state IN ('reserved', 'released') AND op.session_id <> ''
  AND NOT EXISTS (SELECT 1 FROM session_metadata WHERE session_id = op.session_id)
  AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = op.session_id)

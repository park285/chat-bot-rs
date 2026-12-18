DELETE FROM nickname_projection_events
WHERE room_id = ?1
  AND (previous_display_name = ?2 OR current_display_name = ?2)

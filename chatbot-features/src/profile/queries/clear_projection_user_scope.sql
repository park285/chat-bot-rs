DELETE FROM nickname_projection_events
WHERE room_id = ?1
  AND user_id IN (SELECT users.value FROM json_each(?2) AS users)

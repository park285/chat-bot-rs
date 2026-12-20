DELETE FROM session_catalog_index WHERE room_id = ?1 AND user_id = ?2 AND session_id IN (
    SELECT session_id FROM session_catalog_index WHERE room_id = ?1 AND user_id = ?2 AND session_id <> ?3
    ORDER BY score DESC, session_id DESC LIMIT -1 OFFSET ?4
)

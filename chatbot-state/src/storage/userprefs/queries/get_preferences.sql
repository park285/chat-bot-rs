SELECT thread_replies_enabled, persona_id
FROM user_preferences
WHERE user_id = ?1

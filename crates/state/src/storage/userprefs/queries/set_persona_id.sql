INSERT INTO user_preferences (user_id, persona_id, created_at, updated_at)
VALUES (?1, ?2, ?3, ?3)
ON CONFLICT (user_id) DO UPDATE
SET persona_id = excluded.persona_id,
    updated_at = excluded.updated_at

INSERT INTO session_context_parts (session_id, part, body) VALUES (?1, ?2, ?3)
ON CONFLICT (session_id, part) DO UPDATE SET body = excluded.body WHERE session_context_parts.body IS NOT excluded.body

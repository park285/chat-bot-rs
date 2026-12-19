INSERT INTO ai_usage_ledger (canonical_message_id, user_id, used_date, token_count, state, created_at)
VALUES (?1, ?2, ?3, ?4, 'pending', ?5)
ON CONFLICT (canonical_message_id) DO NOTHING

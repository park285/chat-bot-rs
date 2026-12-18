INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, command_effect)
VALUES (?1, 'long_text')
ON CONFLICT (inbox_id) DO UPDATE SET command_effect = excluded.command_effect
WHERE command_effect IS NULL

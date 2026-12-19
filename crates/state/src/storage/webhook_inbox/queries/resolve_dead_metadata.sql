UPDATE chatbot_webhook_inbox_metadata
SET resolved_at = ?2, resolved_by = ?3, resolution_disposition = 'closed_without_replay'
WHERE inbox_id IN (SELECT value FROM json_each(?1))
    AND resolved_at IS NULL AND resolved_by IS NULL AND resolution_disposition IS NULL

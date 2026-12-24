SELECT
    (SELECT count(*) FROM iris_webhook_inbox WHERE id IN (SELECT value FROM json_each(?1))),
    (SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE inbox_id IN (SELECT value FROM json_each(?1))),
    EXISTS (
        SELECT 1 FROM iris_webhook_inbox AS inbox
        JOIN chatbot_webhook_inbox_metadata AS metadata ON metadata.inbox_id = inbox.id
        LEFT JOIN question_reply_outbox AS outbox ON outbox.canonical_message_id = inbox.message_id
        WHERE inbox.id IN (SELECT value FROM json_each(?1)) AND (
            inbox.status <> 'manual_review'
            OR (outbox.canonical_message_id IS NOT NULL AND (
                outbox.state NOT IN ('staged', 'blocked')
                OR outbox.delivered_at IS NOT NULL
                OR (outbox.state = 'blocked' AND outbox.terminal_at IS NULL)
                OR outbox.artifact_format IS NOT '' OR outbox.artifact_file_name IS NOT ''
                OR outbox.artifact_content_type IS NOT '' OR length(outbox.artifact_content) IS NOT 0
            ))
            OR NOT (
                (metadata.resolved_at IS NULL AND metadata.resolved_by IS NULL AND metadata.resolution_disposition IS NULL)
                OR (metadata.resolved_at IS NOT NULL AND metadata.resolved_by IS NOT NULL
                    AND metadata.resolution_disposition IS NOT NULL
                    AND metadata.resolved_by = ?2
                    AND metadata.resolution_disposition = 'closed_without_replay'
                    AND (outbox.canonical_message_id IS NULL OR outbox.state = 'blocked'))
            )
        )
    ),
    (SELECT count(*) FROM iris_webhook_inbox AS inbox
     WHERE inbox.id IN (SELECT value FROM json_each(?1))
        AND NOT EXISTS (SELECT 1 FROM question_reply_outbox WHERE canonical_message_id = inbox.message_id))

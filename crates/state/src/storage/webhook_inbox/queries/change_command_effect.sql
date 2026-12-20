UPDATE chatbot_webhook_inbox_metadata AS m
SET command_effect = ?6
WHERE inbox_id = ?2
  AND EXISTS (
      SELECT 1
      FROM iris_webhook_inbox AS i
      LEFT JOIN question_reply_outbox AS q ON q.canonical_message_id = i.message_id
      WHERE i.scope = ?1 AND i.id = ?2 AND i.message_id = ?3
        AND i.status = 'processing' AND i.claim_token = ?4 AND i.lease_until > ?5
        AND CASE
            WHEN ?6 = 'provider_rejected' THEN m.command_effect IN ('generation', 'summary', 'grounding') AND q.state IS NULL
            WHEN ?6 IS NULL OR ?6 = 'image_delivered' THEN m.command_effect = ?7
            WHEN ?6 = 'long_text' THEN q.state = 'staged' AND q.reply_kind = 'notice' AND m.command_effect IS NULL
            WHEN ?6 = 'answer' THEN q.state = 'staged' AND (m.command_effect IS NULL OR m.command_effect = 'generation')
            ELSE m.command_effect IS NULL AND q.state IS NULL
        END
  )

ALTER TABLE chatbot_webhook_inbox_metadata ADD COLUMN command_effect TEXT
    CHECK (command_effect IN ('generation', 'grounding', 'provider_rejected', 'answer', 'long_text', 'image', 'image_delivered', 'summary', 'legacy'));

ALTER TABLE question_reply_outbox ADD COLUMN image_prompt INTEGER NOT NULL DEFAULT 0 CHECK (image_prompt IN (0, 1));

INSERT INTO chatbot_webhook_inbox_metadata (inbox_id, command_effect, last_error, retry_scheduled)
SELECT i.id, 'legacy', 'outcome_unknown', 0
FROM iris_webhook_inbox AS i
WHERE i.scope = 'chatbotrs' AND i.status IN ('pending', 'processing') AND i.attempts > 0
  AND NOT EXISTS (
      SELECT 1 FROM draw_operations
      WHERE message_id = i.message_id AND state NOT IN ('reserved', 'released')
  )
  AND NOT (
      i.status = 'pending' AND i.attempts = 1
      AND EXISTS (
          SELECT 1 FROM chatbot_webhook_inbox_metadata
          WHERE inbox_id = i.id AND last_error = 'rejected'
      )
      AND NOT EXISTS (SELECT 1 FROM question_reply_outbox WHERE canonical_message_id = i.message_id)
      AND NOT EXISTS (SELECT 1 FROM draw_operations WHERE message_id = i.message_id AND state <> 'released')
  )
  AND NOT EXISTS (SELECT 1 FROM emoticon_command_replies WHERE canonical_message_id = i.message_id)
  AND NOT EXISTS (
      SELECT 1 FROM question_reply_outbox
      WHERE canonical_message_id = i.message_id AND state <> 'staged'
  )
ON CONFLICT (inbox_id) DO UPDATE SET
    command_effect = excluded.command_effect, last_error = excluded.last_error, retry_scheduled = 0;

UPDATE iris_webhook_inbox
SET status = 'manual_review', payload = '{}', claim_token = NULL, lease_until = NULL,
    terminal_at = CAST(unixepoch('subsec') * 1000 AS INTEGER), terminal_reason = 'outcome_unknown',
    updated_at = CAST(unixepoch('subsec') * 1000 AS INTEGER)
WHERE id IN (SELECT inbox_id FROM chatbot_webhook_inbox_metadata WHERE command_effect = 'legacy');

CREATE VIEW chatbot_reply_usage AS
SELECT q.canonical_message_id, q.user_id,
       iif(q.total_tokens > 0, q.total_tokens, q.input_tokens + q.output_tokens) AS billable
FROM question_reply_outbox AS q
WHERE q.reply_kind = 'answer';

CREATE VIEW chatbot_reconciled_usage AS
SELECT q.canonical_message_id
FROM chatbot_reply_usage AS q
LEFT JOIN ai_usage_ledger AS l ON l.canonical_message_id = q.canonical_message_id
WHERE (q.billable = 0 AND l.canonical_message_id IS NULL)
   OR (l.user_id = q.user_id AND l.state = 'delivered' AND l.token_count = q.billable);

CREATE VIEW chatbot_unrecorded_summary_rejections AS
SELECT d.canonical_message_id, d.room_id, d.user_id, d.thread_id
FROM chat_summary_deliveries AS d
JOIN iris_webhook_inbox AS i ON i.id = d.inbox_id AND i.message_id = d.canonical_message_id
JOIN chatbot_webhook_inbox_metadata AS m ON m.inbox_id = i.id
WHERE d.state = 'sending' AND i.scope = 'chatbotrs' AND i.status = 'manual_review'
  AND i.terminal_reason = 'permanent' AND m.command_effect = 'summary';

CREATE VIEW chatbot_inbox_command_state AS
SELECT i.id, i.scope, i.message_id, i.claim_token, i.attempts, i.lease_until,
       m.command_effect,
       q.state AS reply_state,
       CASE
           WHEN m.command_effect IS NULL AND q.state IS NULL THEN NULL
           WHEN q.state = 'blocked' OR m.command_effect = 'provider_rejected' THEN 'permanent'
           WHEN q.state = 'finalized' AND m.command_effect = 'long_text' THEN 'permanent'
           WHEN q.state IN ('finalized', 'canceled') THEN 'finished'
           WHEN q.state = 'delivered' AND q.reply_kind = 'notice'
             THEN iif(m.command_effect = 'long_text', 'finalize_permanent', 'finalize')
           WHEN q.state = 'delivered' AND q.reply_kind = 'answer'
             AND EXISTS (
                 SELECT 1 FROM session_turn_applications AS a
                 JOIN session_metadata AS s ON s.session_id = a.session_id
                 WHERE a.canonical_message_id = q.canonical_message_id
                   AND a.session_id = q.active_session_id
                   AND s.room_id = q.room_id AND s.user_id = q.user_id
             )
             AND NOT EXISTS (SELECT 1 FROM session_deletion_tombstones WHERE session_id = q.active_session_id)
             AND EXISTS (
                 SELECT 1 FROM chatbot_reconciled_usage AS u
                 WHERE u.canonical_message_id = q.canonical_message_id
             ) THEN 'finalize'
           WHEN q.state = 'delivered' THEN 'delivered'
           WHEN q.state = 'staged' AND (m.command_effect IS NULL OR m.command_effect = 'generation') THEN 'staged'
           WHEN m.command_effect = 'summary' THEN coalesce((
               SELECT CASE state WHEN 'confirmed' THEN 'cursor' WHEN 'applied' THEN 'finished' WHEN 'rejected' THEN 'permanent' ELSE 'unknown' END
               FROM chat_summary_deliveries WHERE canonical_message_id = i.message_id AND inbox_id = i.id
           ), 'summarizing')
           WHEN m.command_effect = 'generation' THEN 'generating'
           WHEN m.command_effect = 'grounding' AND EXISTS (
               SELECT 1 FROM draw_operations WHERE message_id = i.message_id AND state IN ('handoff_completed', 'failed')
           ) THEN 'finished'
           WHEN m.command_effect = 'image_delivered' THEN 'finished'
           WHEN m.command_effect IS NOT NULL THEN 'unknown'
       END AS decision
FROM iris_webhook_inbox AS i
LEFT JOIN chatbot_webhook_inbox_metadata AS m ON m.inbox_id = i.id
LEFT JOIN question_reply_outbox AS q ON q.canonical_message_id = i.message_id;

DELETE FROM session_context_items
WHERE (session_id, part, item_key) IN (
    SELECT d.session_id, 'applied_exchanges', d.message_id
    FROM draw_operations AS d
    JOIN session_metadata AS s
      ON s.session_id = d.session_id AND s.room_id = d.room_id AND s.user_id = d.user_id
    WHERE d.state = 'handoff_completed'
      AND NOT EXISTS (
          SELECT 1 FROM iris_webhook_inbox AS i
          WHERE i.scope = 'chatbotrs' AND i.message_id = d.message_id AND i.status <> 'completed'
      )
      AND NOT EXISTS (
          SELECT 1 FROM question_reply_outbox WHERE canonical_message_id = d.message_id
      )
      AND NOT EXISTS (
          SELECT 1 FROM session_turn_applications WHERE canonical_message_id = d.message_id
      )
);

DELETE FROM session_context_parts AS p
WHERE part = 'applied_exchanges'
  AND session_id IN (SELECT session_id FROM draw_operations WHERE state = 'handoff_completed')
  AND NOT EXISTS (
      SELECT 1 FROM session_context_items AS i WHERE i.session_id = p.session_id AND i.part = p.part
  );

CREATE TRIGGER clear_finalized_exchange AFTER UPDATE OF state ON question_reply_outbox
WHEN NEW.state = 'finalized' AND NEW.reply_kind = 'answer'
 AND EXISTS (SELECT 1 FROM session_turn_applications WHERE session_id = NEW.active_session_id AND canonical_message_id = NEW.canonical_message_id)
BEGIN
    DELETE FROM session_context_items
    WHERE session_id = NEW.active_session_id AND part = 'applied_exchanges' AND item_key = NEW.canonical_message_id;
    DELETE FROM session_context_parts
    WHERE session_id = NEW.active_session_id AND part = 'applied_exchanges'
      AND NOT EXISTS (SELECT 1 FROM session_context_items WHERE session_id = NEW.active_session_id AND part = 'applied_exchanges');
END;

CREATE TRIGGER prune_applied_exchange AFTER DELETE ON session_turn_applications
BEGIN
    DELETE FROM session_context_items
    WHERE session_id = OLD.session_id AND part = 'applied_exchanges' AND item_key = OLD.canonical_message_id;
    DELETE FROM session_context_parts
    WHERE session_id = OLD.session_id AND part = 'applied_exchanges'
      AND NOT EXISTS (SELECT 1 FROM session_context_items WHERE session_id = OLD.session_id AND part = 'applied_exchanges');
END;

CREATE TRIGGER prune_reply_exchange AFTER DELETE ON question_reply_outbox
WHEN OLD.reply_kind = 'answer' AND OLD.active_session_id <> ''
BEGIN
    DELETE FROM session_context_items
    WHERE session_id = OLD.active_session_id AND part = 'applied_exchanges' AND item_key = OLD.canonical_message_id;
    DELETE FROM session_context_parts
    WHERE session_id = OLD.active_session_id AND part = 'applied_exchanges'
      AND NOT EXISTS (SELECT 1 FROM session_context_items WHERE session_id = OLD.active_session_id AND part = 'applied_exchanges');
END;

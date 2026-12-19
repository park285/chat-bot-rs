DELETE FROM draw_operations
WHERE message_id IN (
    SELECT d.message_id FROM draw_operations AS d
    WHERE d.state IN ('handoff_completed', 'failed', 'released') AND d.terminal_at < ?1
      AND NOT EXISTS (
          SELECT 1 FROM iris_webhook_inbox AS i
          WHERE i.scope = 'chatbotrs' AND i.message_id = d.message_id
      )
    ORDER BY d.terminal_at, d.message_id LIMIT ?2
)

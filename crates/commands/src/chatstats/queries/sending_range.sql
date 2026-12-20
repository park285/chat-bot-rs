SELECT EXISTS (
    SELECT 1 FROM chat_summary_deliveries
    WHERE room_id = ?1 AND user_id = ?2 AND thread_id = ?3
      AND expected_revision = ?4 AND target_cursor >= ?5 AND state = 'sending'
      AND (?6 = 0 OR operation = 'rebase' OR target_cursor = ?5)
)

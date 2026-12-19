CREATE INDEX idx_question_reply_outbox_active_session ON question_reply_outbox (active_session_id)
    WHERE active_session_id <> '';

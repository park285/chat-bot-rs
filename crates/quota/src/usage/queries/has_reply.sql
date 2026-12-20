SELECT EXISTS(SELECT 1 FROM question_reply_outbox WHERE canonical_message_id = ?1)

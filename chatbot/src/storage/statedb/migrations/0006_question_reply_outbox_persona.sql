ALTER TABLE question_reply_outbox
    ADD COLUMN persona TEXT NOT NULL DEFAULT ''
    CHECK (trim(persona) = persona AND (reply_kind <> 'notice' OR persona = ''));

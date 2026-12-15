CREATE INDEX idx_mention_active_expiration
    ON mention_digest_claims (coalesce(first_attempt_at, created_at), id)
    WHERE state IN ('preparing', 'ready');

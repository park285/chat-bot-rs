UPDATE mention_digest_claims
SET first_attempt_at = coalesce(first_attempt_at, ?2),
    updated_at = ?2
WHERE id = ?1
  AND state = 'ready'

UPDATE mention_digest_claims
SET attempts = attempts + 1,
    first_attempt_at = coalesce(first_attempt_at, ?2),
    last_attempt_at = ?2,
    updated_at = ?2,
    state = iif(attempts + 1 >= ?3, 'failed', state),
    completed_at = iif(attempts + 1 >= ?3, ?2, completed_at)
WHERE id = ?1
  AND state = 'ready'
RETURNING attempts, state

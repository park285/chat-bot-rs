UPDATE mention_digest_claims
SET state = 'failed',
    completed_at = ?2,
    updated_at = ?2
WHERE id = ?1
  AND state IN ('preparing', 'ready')

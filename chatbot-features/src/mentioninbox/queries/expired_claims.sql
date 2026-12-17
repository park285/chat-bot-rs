SELECT coalesce(first_attempt_at, created_at), id
FROM mention_digest_claims
WHERE state IN ('preparing', 'ready')
  AND coalesce(first_attempt_at, created_at) <= ?1
  AND (coalesce(first_attempt_at, created_at), id) > (?2, ?3)
ORDER BY coalesce(first_attempt_at, created_at), id
LIMIT ?4

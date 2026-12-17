UPDATE draw_operations
SET state = iif(state = 'reserved', 'released', 'outcome_unknown'),
    terminal_at = ?2, updated_at = ?2,
    terminal_reason = iif(state = 'reserved', 'unattempted_lease_expired', 'provider_claim_expired')
WHERE message_id IN (SELECT ids.value FROM json_each(?1) AS ids)
  AND state IN ('reserved', 'provider_started') AND claim_expires_at <= ?2
RETURNING user_id, quota_date, charged, state

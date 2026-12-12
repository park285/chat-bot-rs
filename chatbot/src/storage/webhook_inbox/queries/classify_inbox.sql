SELECT i.id, i.message_id, coalesce(i.claim_token, ''), i.attempts, i.lease_until,
    iif(
        e.state = 'failed', 'manual_review',
        coalesce(d.value, e.state) IN ('provider_started', 'outcome_unknown'), 'manual_review',
        coalesce(d.value, e.state) IN ('handoff_completed', 'failed') OR ?3, 'completed',
        ?4 > 0 AND i.attempts >= ?4, 'manual_review',
        'pending'
    ),
    iif(
        e.state = 'failed', 'permanent',
        coalesce(d.value, e.state) IN ('provider_started', 'outcome_unknown'), 'outcome_unknown',
        coalesce(d.value, e.state) IN ('handoff_completed', 'failed'), '',
        ?3, 'inbox age exceeded',
        ?4 > 0 AND i.attempts >= ?4, 'processing lease expired; max attempts exhausted',
        ''
    )
FROM iris_webhook_inbox AS i
LEFT JOIN json_each(?5) AS d ON d.key = i.message_id
LEFT JOIN emoticon_command_replies AS e ON e.canonical_message_id = i.message_id
WHERE i.scope = ?1
  AND i.id IN (SELECT ids.value FROM json_each(?2) AS ids)
  AND i.message_id NOT IN (SELECT blocked.value FROM json_each(?6) AS blocked)

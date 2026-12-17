WITH draw_map AS MATERIALIZED (
    SELECT key, value FROM json_each(?5)
),
evidence AS MATERIALIZED (
    SELECT i.id, i.message_id, coalesce(i.claim_token, '') AS token, i.attempts, i.lease_until,
           i.decision, e.state AS emoticon, coalesce(d.value, e.state) AS receipt
    FROM json_each(?2) AS ids
    CROSS JOIN chatbot_inbox_command_state AS i ON i.id = ids.value
    LEFT JOIN draw_map AS d ON d.key = i.message_id
    LEFT JOIN emoticon_command_replies AS e ON e.canonical_message_id = i.message_id
    WHERE i.scope = ?1
      AND i.message_id NOT IN (SELECT blocked.value FROM json_each(?6) AS blocked)
), classified AS MATERIALIZED (
    SELECT id, message_id, token, attempts, lease_until, decision,
           CASE
               WHEN emoticon = 'failed' OR decision IN ('permanent', 'finalize_permanent') THEN 'permanent'
               WHEN receipt IN ('provider_started', 'outcome_unknown')
                 OR decision IN ('unknown', 'summarizing','generating')
                 OR (?3 AND decision IN ('staged', 'delivered')) THEN 'outcome_unknown'
               WHEN receipt IN ('handoff_completed', 'failed')
                 OR decision IN ('finished', 'finalize', 'cursor') THEN 'complete'
               WHEN ?3 THEN 'inbox age exceeded'
               WHEN ?4 > 0 AND attempts >= ?4 THEN 'processing lease expired; max attempts exhausted'
               ELSE ''
           END AS reason
    FROM evidence
)
SELECT id, message_id, token, attempts, lease_until,
       CASE
           WHEN reason IN ('complete', 'inbox age exceeded') THEN 'completed'
           WHEN reason = '' THEN 'pending'
           ELSE 'manual_review'
       END,
       iif(reason = 'complete', '', reason), decision
FROM classified

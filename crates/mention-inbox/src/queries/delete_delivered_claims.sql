DELETE FROM mention_digest_claims
WHERE id IN (
    SELECT claim.id
    FROM mention_digest_claims AS claim
    WHERE claim.state IN ('delivered', 'failed')
      AND claim.completed_at < ?1
      AND NOT EXISTS (
          SELECT 1
          FROM mention_inbox_items AS item
          WHERE item.claim_id = claim.id
      )
    ORDER BY claim.completed_at, claim.id
    LIMIT ?2
)

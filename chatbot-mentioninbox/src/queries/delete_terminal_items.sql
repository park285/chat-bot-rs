DELETE FROM mention_inbox_items
WHERE id IN (
    SELECT id
    FROM mention_inbox_items
    WHERE consumed_at < ?1
      AND state IN ('delivered', 'ignored')
    ORDER BY consumed_at, id
    LIMIT ?2
)

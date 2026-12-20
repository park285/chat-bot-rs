DELETE FROM image_quota_usage
WHERE (user_id, used_date) IN (
    SELECT usage.user_id, usage.used_date
    FROM image_quota_usage AS usage
    WHERE usage.used_date < ?1
      AND NOT EXISTS (
          SELECT 1 FROM draw_operations AS d
          WHERE d.user_id = usage.user_id AND d.quota_date = usage.used_date
            AND d.charged AND d.state IN ('reserved', 'provider_started', 'outcome_unknown')
      )
    ORDER BY usage.used_date, usage.user_id
    LIMIT ?2
)

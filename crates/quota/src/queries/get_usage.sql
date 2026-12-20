SELECT usage_count
FROM image_quota_usage
WHERE user_id = ?1 AND used_date = ?2

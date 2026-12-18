UPDATE image_quota_usage SET usage_count = max(0, usage_count - ?3)
WHERE user_id = ?1 AND used_date = ?2

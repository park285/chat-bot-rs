INSERT INTO image_quota_usage (user_id, used_date, usage_count)
SELECT ?1, ?2, 1 WHERE ?3 >= 1
ON CONFLICT (user_id, used_date) DO UPDATE SET usage_count = image_quota_usage.usage_count + 1
WHERE image_quota_usage.usage_count < ?3
RETURNING usage_count

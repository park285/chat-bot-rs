SELECT provider, model, operation, started_at, duration_ms, outcome, usage_reported,
       input_tokens, output_tokens, cached_input_tokens, cache_write_tokens, reasoning_output_tokens,
       estimated_cost_nanousd, cost_complete, price_version, search_requests
FROM admin_ai_observations
WHERE started_at >= ?1 AND started_at < ?2

INSERT INTO admin_ai_observations (
    id, provider, model, operation, started_at, duration_ms, outcome, usage_reported,
    input_tokens, output_tokens, cached_input_tokens, cache_write_tokens, reasoning_output_tokens,
    estimated_cost_nanousd, cost_complete, price_version, search_requests, billing
)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
ON CONFLICT (id) DO NOTHING

CREATE TABLE chatbot_state_origin (
    singleton INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
    disposition TEXT NOT NULL CHECK (disposition IN ('fresh', 'imported')),
    source_target_id TEXT,
    recorded_at INTEGER NOT NULL,
    counts TEXT NOT NULL CHECK (json_valid(counts) AND json_type(counts) = 'object'),
    CHECK ((disposition = 'imported') = (source_target_id IS NOT NULL)),
    CHECK (disposition <> 'fresh' OR counts = '{}')
) STRICT;

CREATE TRIGGER chatbot_state_origin_sealed_update BEFORE UPDATE ON chatbot_state_origin
BEGIN
    SELECT RAISE(ABORT, 'state origin cannot be replaced or reopened');
END;

CREATE TRIGGER chatbot_state_origin_sealed_delete BEFORE DELETE ON chatbot_state_origin
BEGIN
    SELECT RAISE(ABORT, 'state origin cannot be replaced or reopened');
END;

CREATE TABLE admin_ai_observations (
    id TEXT NOT NULL PRIMARY KEY CHECK (length(id) = 36),
    provider TEXT NOT NULL CHECK (length(provider) BETWEEN 1 AND 128),
    model TEXT NOT NULL CHECK (length(model) BETWEEN 1 AND 128),
    operation TEXT NOT NULL CHECK (length(operation) BETWEEN 1 AND 128),
    started_at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL CHECK (duration_ms BETWEEN 0 AND 86400000),
    outcome TEXT NOT NULL CHECK (outcome IN ('succeeded', 'failed', 'canceled', 'unknown')),
    usage_reported INTEGER NOT NULL CHECK (usage_reported IN (0, 1)),
    input_tokens INTEGER NOT NULL CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL CHECK (output_tokens >= 0),
    cached_input_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL CHECK (cache_write_tokens >= 0),
    reasoning_output_tokens INTEGER NOT NULL,
    estimated_cost_nanousd INTEGER CHECK (estimated_cost_nanousd >= 0),
    cost_complete INTEGER NOT NULL CHECK (cost_complete IN (0, 1)),
    price_version TEXT NOT NULL,
    search_requests INTEGER NOT NULL CHECK (search_requests >= 0),
    billing TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(billing) AND json_type(billing) = 'object'),
    CHECK (cached_input_tokens BETWEEN 0 AND input_tokens),
    CHECK (reasoning_output_tokens BETWEEN 0 AND output_tokens),
    CHECK (NOT cost_complete OR estimated_cost_nanousd IS NOT NULL)
) STRICT;

CREATE INDEX idx_admin_ai_observations_started ON admin_ai_observations (started_at);

CREATE TABLE ai_usage_ledger (
    canonical_message_id TEXT NOT NULL PRIMARY KEY CHECK (trim(canonical_message_id) <> ''),
    user_id TEXT NOT NULL CHECK (trim(user_id) <> ''),
    used_date TEXT NOT NULL CHECK (used_date IS date(used_date)),
    token_count INTEGER NOT NULL CHECK (token_count > 0),
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'delivered')),
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_ai_usage_ledger_retention ON ai_usage_ledger (used_date, canonical_message_id);
CREATE INDEX idx_ai_usage_ledger_user_date ON ai_usage_ledger (user_id, used_date, state, token_count);

CREATE TABLE chat_summary_cursors (
    room_id TEXT NOT NULL,
    user_id TEXT NOT NULL DEFAULT '',
    thread_id TEXT NOT NULL DEFAULT '',
    last_message_id INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (room_id, user_id, thread_id)
) STRICT;

CREATE TABLE iris_webhook_inbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL CHECK (scope = 'chatbotgo'),
    message_id TEXT NOT NULL CHECK (length(trim(message_id)) > 0),
    ordering_key TEXT NOT NULL CHECK (length(trim(ordering_key)) > 0),
    payload TEXT NOT NULL CHECK (json_valid(payload) AND json_type(payload) = 'object'),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'processing', 'completed', 'manual_review')),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    available_at INTEGER NOT NULL,
    claim_token TEXT,
    lease_until INTEGER,
    terminal_at INTEGER,
    terminal_reason TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CONSTRAINT uq_iris_webhook_inbox_identity UNIQUE (scope, message_id),
    CONSTRAINT chatbot_inbox_terminal_payload CHECK (status NOT IN ('completed', 'manual_review') OR payload = '{}'),
    CONSTRAINT chk_iris_webhook_inbox_lease CHECK (
        (status = 'pending' AND claim_token IS NULL AND lease_until IS NULL AND terminal_at IS NULL)
        OR (status = 'processing' AND claim_token IS NOT NULL AND lease_until IS NOT NULL AND terminal_at IS NULL)
        OR (status IN ('completed', 'manual_review') AND claim_token IS NULL AND lease_until IS NULL AND terminal_at IS NOT NULL)
    ),
    CONSTRAINT chk_iris_webhook_inbox_terminal_reason CHECK (
        (status = 'manual_review' AND length(trim(coalesce(terminal_reason, ''))) > 0)
        OR (status = 'completed' AND (terminal_reason IS NULL OR length(trim(terminal_reason)) > 0))
        OR (status NOT IN ('manual_review', 'completed') AND terminal_reason IS NULL)
    )
) STRICT;

CREATE INDEX idx_chatbot_inbox_backlog ON iris_webhook_inbox (scope, status, created_at, terminal_at, attempts, id)
    WHERE status IN ('pending', 'processing', 'manual_review');
CREATE INDEX idx_iris_webhook_inbox_claim ON iris_webhook_inbox (scope, available_at, created_at, id)
    WHERE status IN ('pending', 'processing');
CREATE INDEX idx_iris_webhook_inbox_head ON iris_webhook_inbox (scope, ordering_key, created_at, id)
    WHERE status IN ('pending', 'processing');
CREATE INDEX idx_iris_webhook_inbox_head_by_id ON iris_webhook_inbox (scope, ordering_key, id)
    WHERE status IN ('pending', 'processing');
CREATE INDEX idx_iris_webhook_inbox_lease ON iris_webhook_inbox (scope, lease_until, id) WHERE status = 'processing';
CREATE INDEX idx_iris_webhook_inbox_pending_age ON iris_webhook_inbox (scope, created_at, id) WHERE status = 'pending';
CREATE INDEX idx_iris_webhook_inbox_prune ON iris_webhook_inbox (scope, terminal_at, id) WHERE status = 'completed';
CREATE INDEX idx_iris_webhook_inbox_prune_manual_review ON iris_webhook_inbox (scope, terminal_at, id) WHERE status = 'manual_review';

CREATE TABLE chatbot_webhook_inbox_metadata (
    inbox_id INTEGER NOT NULL PRIMARY KEY REFERENCES iris_webhook_inbox (id) ON DELETE CASCADE,
    last_error TEXT NOT NULL DEFAULT '',
    retry_scheduled INTEGER NOT NULL DEFAULT 0 CHECK (retry_scheduled IN (0, 1)),
    resolved_at INTEGER,
    resolved_by TEXT,
    resolution_disposition TEXT,
    CONSTRAINT chatbot_inbox_resolution_consistent CHECK (
        (resolved_at IS NULL AND resolved_by IS NULL AND resolution_disposition IS NULL)
        OR (resolved_at IS NOT NULL AND resolved_by IS NOT NULL AND resolution_disposition IS NOT NULL
            AND resolved_by = trim(resolved_by, ' ' || char(9, 10, 13, 12, 11))
            AND length(resolved_by) BETWEEN 1 AND 128
            AND resolution_disposition = 'closed_without_replay')
    )
) STRICT;

CREATE INDEX idx_chatbot_inbox_retry ON chatbot_webhook_inbox_metadata (inbox_id) WHERE retry_scheduled;

CREATE TRIGGER chatbot_inbox_resolution_guard_insert BEFORE INSERT ON chatbot_webhook_inbox_metadata
WHEN NEW.resolved_at IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM iris_webhook_inbox WHERE id = NEW.inbox_id AND status = 'manual_review')
BEGIN
    SELECT RAISE(ABORT, 'chatbot_inbox_resolution_consistent: inbox resolution requires manual_review');
END;

CREATE TRIGGER chatbot_inbox_resolution_guard_update BEFORE UPDATE ON chatbot_webhook_inbox_metadata
WHEN NEW.resolved_at IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM iris_webhook_inbox WHERE id = NEW.inbox_id AND status = 'manual_review')
BEGIN
    SELECT RAISE(ABORT, 'chatbot_inbox_resolution_consistent: inbox resolution requires manual_review');
END;

CREATE TRIGGER chatbot_inbox_resolved_state_guard BEFORE UPDATE OF status ON iris_webhook_inbox
WHEN OLD.status = 'manual_review' AND NEW.status IS NOT 'manual_review'
    AND EXISTS (SELECT 1 FROM chatbot_webhook_inbox_metadata WHERE inbox_id = NEW.id AND resolved_at IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'chatbot_inbox_resolution_consistent: resolved inbox must remain manual_review');
END;

CREATE TABLE draw_operations (
    message_id TEXT NOT NULL PRIMARY KEY CHECK (message_id <> ''),
    room_id TEXT NOT NULL CHECK (room_id <> ''),
    user_id TEXT NOT NULL CHECK (user_id <> ''),
    session_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    thread_scope INTEGER NOT NULL,
    quota_date TEXT NOT NULL CHECK (quota_date IS date(quota_date)),
    charged INTEGER NOT NULL CHECK (charged IN (0, 1)),
    remaining INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('reserved', 'provider_started', 'handoff_completed', 'failed', 'outcome_unknown', 'released')),
    claim_token TEXT NOT NULL CHECK (claim_token <> ''),
    claim_expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    terminal_reason TEXT NOT NULL DEFAULT '',
    terminal_at INTEGER,
    CHECK ((state IN ('reserved', 'provider_started')) = (terminal_at IS NULL))
) STRICT;

CREATE INDEX draw_operations_expired ON draw_operations (claim_expires_at) WHERE state IN ('reserved', 'provider_started');
CREATE INDEX draw_operations_terminal ON draw_operations (terminal_at) WHERE state IN ('handoff_completed', 'failed', 'released');
CREATE INDEX draw_operations_unresolved_quota ON draw_operations (user_id, quota_date)
    WHERE charged AND state IN ('reserved', 'provider_started', 'outcome_unknown');

CREATE TABLE image_quota_usage (
    user_id TEXT NOT NULL,
    used_date TEXT NOT NULL CHECK (used_date IS date(used_date)),
    usage_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, used_date)
) STRICT;

CREATE TABLE mention_digest_claims (
    id TEXT NOT NULL PRIMARY KEY CHECK (length(id) = 64 AND id NOT GLOB '*[^0-9a-f]*'),
    room_id TEXT NOT NULL CHECK (room_id GLOB '[1-9]*' AND room_id NOT GLOB '*[^0-9]*'),
    target_user_id TEXT NOT NULL CHECK (trim(target_user_id) <> ''),
    return_message_id TEXT NOT NULL CHECK (return_message_id GLOB '[1-9]*' AND return_message_id NOT GLOB '*[^0-9]*'),
    reply_thread_id TEXT NOT NULL CHECK (reply_thread_id GLOB '[1-9]*' AND reply_thread_id NOT GLOB '*[^0-9]*'),
    reply_thread_scope INTEGER NOT NULL DEFAULT 2 CHECK (reply_thread_scope = 2),
    returned_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'preparing' CHECK (state IN ('preparing', 'ready', 'delivered', 'failed')),
    markdown_body TEXT CHECK (markdown_body IS NULL OR length(markdown_body) <= 15000),
    body_sha256 TEXT CHECK (body_sha256 IS NULL OR (length(body_sha256) = 64 AND body_sha256 NOT GLOB '*[^0-9a-f]*')),
    remaining_count INTEGER NOT NULL DEFAULT 0 CHECK (remaining_count >= 0),
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    last_attempt_at INTEGER,
    completed_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    first_attempt_at INTEGER,
    rich_text INTEGER NOT NULL DEFAULT 0 CHECK (rich_text IN (0, 1)),
    CONSTRAINT mention_digest_claims_return_unique UNIQUE (room_id, target_user_id, return_message_id),
    CONSTRAINT mention_digest_claims_state_consistent CHECK (
        (state = 'preparing' AND markdown_body IS NULL AND body_sha256 IS NULL AND completed_at IS NULL)
        OR (state = 'ready' AND markdown_body IS NOT NULL AND body_sha256 IS NOT NULL AND completed_at IS NULL)
        OR (state = 'delivered' AND markdown_body IS NOT NULL AND body_sha256 IS NOT NULL AND completed_at IS NOT NULL)
        OR (state = 'failed' AND completed_at IS NOT NULL
            AND ((markdown_body IS NULL AND body_sha256 IS NULL) OR (markdown_body IS NOT NULL AND body_sha256 IS NOT NULL)))
    )
) STRICT;

CREATE INDEX idx_mention_digest_claims_completed ON mention_digest_claims (completed_at, id) WHERE completed_at IS NOT NULL;
CREATE UNIQUE INDEX idx_mention_digest_claims_one_active ON mention_digest_claims (room_id, target_user_id)
    WHERE state IN ('preparing', 'ready');

CREATE TRIGGER trg_mention_digest_first_attempt_at_insert AFTER INSERT ON mention_digest_claims
WHEN NEW.attempts > 0 AND NEW.first_attempt_at IS NULL
BEGIN
    UPDATE mention_digest_claims SET first_attempt_at = coalesce(NEW.last_attempt_at, NEW.updated_at) WHERE id = NEW.id;
END;

CREATE TRIGGER trg_mention_digest_first_attempt_at_update AFTER UPDATE ON mention_digest_claims
WHEN NEW.attempts > 0 AND NEW.first_attempt_at IS NULL
BEGIN
    UPDATE mention_digest_claims SET first_attempt_at = coalesce(NEW.last_attempt_at, NEW.updated_at) WHERE id = NEW.id;
END;

CREATE TABLE mention_inbox_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    room_id TEXT NOT NULL CHECK (room_id GLOB '[1-9]*' AND room_id NOT GLOB '*[^0-9]*'),
    target_user_id TEXT NOT NULL CHECK (trim(target_user_id) <> ''),
    source_message_id TEXT NOT NULL CHECK (source_message_id GLOB '[1-9]*' AND source_message_id NOT GLOB '*[^0-9]*'),
    sender_user_id TEXT NOT NULL CHECK (trim(sender_user_id) <> ''),
    sender_name_snapshot TEXT NOT NULL DEFAULT '' CHECK (length(sender_name_snapshot) <= 80),
    mentioned_at INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'claimed', 'delivered', 'ignored')),
    claim_id TEXT REFERENCES mention_digest_claims (id) ON DELETE RESTRICT,
    resolution_reason TEXT NOT NULL DEFAULT ''
        CHECK (resolution_reason IN ('', 'recent_return', 'expired', 'delivered', 'permanent_failure')),
    consumed_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    source_thread_scope INTEGER NOT NULL CHECK (source_thread_scope >= 0),
    source_thread_id TEXT,
    CONSTRAINT mention_inbox_items_source_unique UNIQUE (room_id, target_user_id, source_message_id),
    CONSTRAINT mention_inbox_items_source_thread_context_valid CHECK (
        (source_thread_scope IN (0, 1) AND source_thread_id IS NULL)
        OR (source_thread_scope >= 2 AND source_thread_id GLOB '[1-9]*' AND source_thread_id NOT GLOB '*[^0-9]*')
    ),
    CONSTRAINT mention_inbox_items_state_consistent CHECK (
        (state = 'pending' AND claim_id IS NULL AND consumed_at IS NULL AND resolution_reason = '')
        OR (state = 'claimed' AND claim_id IS NOT NULL AND consumed_at IS NULL AND resolution_reason = '')
        OR (state = 'delivered' AND claim_id IS NOT NULL AND consumed_at IS NOT NULL AND resolution_reason = 'delivered')
        OR (state = 'ignored' AND claim_id IS NULL AND consumed_at IS NOT NULL
            AND resolution_reason IN ('recent_return', 'expired', 'permanent_failure'))
    )
) STRICT;

CREATE INDEX idx_mention_inbox_items_claim ON mention_inbox_items (claim_id, mentioned_at, id) WHERE claim_id IS NOT NULL;
CREATE INDEX idx_mention_inbox_items_consumed ON mention_inbox_items (consumed_at, id) WHERE consumed_at IS NOT NULL;
CREATE INDEX idx_mention_inbox_items_pending ON mention_inbox_items (room_id, target_user_id, mentioned_at, id)
    WHERE state = 'pending';

CREATE TABLE nickname_projection_events (
    room_id TEXT NOT NULL,
    source_log_id INTEGER NOT NULL,
    user_id TEXT NOT NULL,
    previous_display_name TEXT NOT NULL DEFAULT '',
    current_display_name TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (room_id, user_id, source_log_id)
) STRICT;

CREATE INDEX idx_nickname_projection_current ON nickname_projection_events (room_id, current_display_name, source_log_id DESC);
CREATE INDEX idx_nickname_projection_previous ON nickname_projection_events (room_id, previous_display_name, source_log_id DESC);
CREATE INDEX idx_nickname_projection_user_history ON nickname_projection_events (room_id, user_id, created_at_ms DESC, source_log_id DESC);

CREATE TABLE nickname_projection_negative_queries (
    room_id TEXT NOT NULL,
    query TEXT NOT NULL,
    observed_head INTEGER NOT NULL DEFAULT 0,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (room_id, query)
) STRICT;

CREATE TABLE nickname_projection_sync_state (
    room_id TEXT NOT NULL PRIMARY KEY,
    as_of_source_log_id INTEGER NOT NULL DEFAULT 0,
    iris_head_source_log_id INTEGER NOT NULL DEFAULT 0,
    complete INTEGER NOT NULL DEFAULT 0 CHECK (complete IN (0, 1)),
    built_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE question_reply_outbox (
    canonical_message_id TEXT NOT NULL PRIMARY KEY CHECK (trim(canonical_message_id) <> ''),
    user_id TEXT NOT NULL CHECK (trim(user_id) <> ''),
    room_id TEXT NOT NULL CHECK (trim(room_id) <> ''),
    thread_id TEXT NOT NULL,
    thread_scope INTEGER NOT NULL CHECK (thread_scope >= 0),
    client_request_id TEXT NOT NULL CHECK (trim(client_request_id) <> ''),
    active_session_id TEXT NOT NULL DEFAULT '',
    session_thread_id TEXT NOT NULL DEFAULT '',
    reply_text TEXT NOT NULL CHECK (trim(reply_text) <> ''),
    storage_text TEXT NOT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    total_tokens INTEGER NOT NULL,
    cached_input_tokens INTEGER NOT NULL,
    reasoning_output_tokens INTEGER NOT NULL,
    model TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'staged' CHECK (state IN ('staged', 'delivered', 'blocked', 'finalized', 'canceled')),
    created_at INTEGER NOT NULL,
    delivered_at INTEGER,
    terminal_at INTEGER,
    artifact_format TEXT NOT NULL DEFAULT '',
    artifact_file_name TEXT NOT NULL DEFAULT '',
    artifact_content_type TEXT NOT NULL DEFAULT '',
    artifact_content BLOB NOT NULL DEFAULT x'',
    reply_kind TEXT NOT NULL DEFAULT 'answer' CHECK (reply_kind IN ('answer', 'notice')),
    rich_text INTEGER NOT NULL DEFAULT 0 CHECK (rich_text IN (0, 1)),
    CONSTRAINT question_reply_outbox_artifact_consistent CHECK (
        (artifact_format = '' AND artifact_file_name = '' AND artifact_content_type = '' AND length(artifact_content) = 0)
        OR (artifact_format IN ('html', 'txt', 'csv', 'code') AND trim(artifact_file_name) <> ''
            AND trim(artifact_content_type) <> '' AND length(artifact_content) BETWEEN 1 AND 262144)
    ),
    CONSTRAINT question_reply_outbox_delivery_time_consistent CHECK (
        (state IN ('staged', 'blocked', 'canceled') AND delivered_at IS NULL)
        OR (state IN ('delivered', 'finalized') AND delivered_at IS NOT NULL)
    ),
    CONSTRAINT question_reply_outbox_notice_no_effects CHECK (
        reply_kind <> 'notice' OR (storage_text = '' AND artifact_format = '' AND artifact_file_name = ''
            AND artifact_content_type = '' AND length(artifact_content) = 0 AND input_tokens = 0 AND output_tokens = 0
            AND total_tokens = 0 AND cached_input_tokens = 0 AND reasoning_output_tokens = 0 AND model = ''
            AND active_session_id = '' AND session_thread_id = '')
    ),
    CONSTRAINT question_reply_outbox_terminal_time_consistent CHECK (
        (state IN ('staged', 'delivered') AND terminal_at IS NULL)
        OR (state IN ('blocked', 'finalized', 'canceled') AND terminal_at IS NOT NULL)
    ),
    CONSTRAINT question_reply_outbox_tokens_nonnegative CHECK (
        input_tokens >= 0 AND output_tokens >= 0 AND total_tokens >= 0 AND cached_input_tokens >= 0 AND reasoning_output_tokens >= 0
    )
) STRICT;

CREATE INDEX idx_question_reply_outbox_active_retention ON question_reply_outbox (created_at, canonical_message_id)
    WHERE state IN ('staged', 'delivered');
CREATE INDEX idx_question_reply_outbox_terminal_retention ON question_reply_outbox (terminal_at, canonical_message_id)
    WHERE terminal_at IS NOT NULL;

CREATE TABLE session_deletion_tombstones (
    session_id TEXT NOT NULL PRIMARY KEY CHECK (trim(session_id) <> ''),
    state TEXT NOT NULL DEFAULT 'deleting' CHECK (state IN ('deleting', 'deleted')),
    deleted_at INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_session_deletion_tombstones_retention ON session_deletion_tombstones (deleted_at, session_id);

CREATE TABLE session_metadata (
    session_id TEXT NOT NULL PRIMARY KEY,
    room_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    thread_id TEXT NOT NULL DEFAULT '',
    seq INTEGER NOT NULL,
    preview TEXT,
    turn_count INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
    model TEXT NOT NULL DEFAULT '',
    temperature REAL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    pin_expires_at INTEGER,
    CONSTRAINT session_metadata_owner_session_key UNIQUE (room_id, user_id, session_id),
    CONSTRAINT session_metadata_room_id_user_id_seq_key UNIQUE (room_id, user_id, seq)
) STRICT;

CREATE INDEX idx_session_meta_pinned ON session_metadata (room_id, user_id) WHERE pinned;
CREATE INDEX idx_session_meta_thread ON session_metadata (room_id, user_id, thread_id);
CREATE INDEX idx_session_meta_user ON session_metadata (room_id, user_id, updated_at DESC);
CREATE INDEX session_catalog_pin_expiry ON session_metadata (pin_expires_at) WHERE pin_expires_at IS NOT NULL;

CREATE TABLE session_sequence_counters (
    room_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    next_seq INTEGER NOT NULL,
    PRIMARY KEY (room_id, user_id)
) STRICT;

CREATE TABLE session_thread_bindings (
    room_id TEXT NOT NULL CHECK (trim(room_id) <> ''),
    user_id TEXT NOT NULL CHECK (trim(user_id) <> ''),
    thread_id TEXT NOT NULL CHECK (trim(thread_id) <> ''),
    session_id TEXT NOT NULL CHECK (trim(session_id) <> ''),
    created_at INTEGER NOT NULL,
    binding_kind TEXT NOT NULL DEFAULT 'implicit_reply' CHECK (binding_kind IN ('implicit_reply', 'explicit_load')),
    PRIMARY KEY (room_id, user_id, thread_id),
    CONSTRAINT session_thread_bindings_owner_fkey FOREIGN KEY (room_id, user_id, session_id)
        REFERENCES session_metadata (room_id, user_id, session_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_session_thread_bindings_owner ON session_thread_bindings (room_id, user_id, session_id);

CREATE TRIGGER session_metadata_thread_immutable BEFORE UPDATE OF thread_id ON session_metadata
BEGIN
    SELECT RAISE(ABORT, 'session metadata thread_id is immutable');
END;

CREATE TRIGGER session_metadata_thread_guard BEFORE INSERT ON session_metadata
WHEN trim(NEW.thread_id) <> ''
BEGIN
    DELETE FROM session_thread_bindings
    WHERE room_id = trim(NEW.room_id) AND user_id = trim(NEW.user_id) AND thread_id = trim(NEW.thread_id)
        AND binding_kind = 'implicit_reply';
    SELECT RAISE(ABORT, 'PTB01: session metadata thread conflicts with an existing explicit binding')
    WHERE EXISTS (
        SELECT 1 FROM session_thread_bindings
        WHERE room_id = trim(NEW.room_id) AND user_id = trim(NEW.user_id) AND thread_id = trim(NEW.thread_id)
            AND binding_kind = 'explicit_load' AND session_id <> trim(NEW.session_id)
    );
    SELECT RAISE(ABORT, 'PTB01: session metadata thread conflicts with exact metadata')
    WHERE EXISTS (
        SELECT 1 FROM session_metadata
        WHERE room_id = trim(NEW.room_id) AND user_id = trim(NEW.user_id) AND thread_id = trim(NEW.thread_id)
            AND session_id <> trim(NEW.session_id)
    );
END;

CREATE TABLE session_turn_applications (
    session_id TEXT NOT NULL CHECK (trim(session_id) <> '') REFERENCES session_metadata (session_id) ON DELETE CASCADE,
    canonical_message_id TEXT NOT NULL PRIMARY KEY CHECK (trim(canonical_message_id) <> ''),
    applied_at INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_session_turn_applications_retention ON session_turn_applications (applied_at, canonical_message_id);
CREATE INDEX idx_session_turn_applications_session_id ON session_turn_applications (session_id);

CREATE TABLE user_preferences (
    user_id TEXT NOT NULL PRIMARY KEY,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    thread_replies_enabled INTEGER NOT NULL DEFAULT 1 CHECK (thread_replies_enabled IN (0, 1)),
    persona_id TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE session_context_parts (
    session_id TEXT NOT NULL REFERENCES session_metadata (session_id) ON DELETE CASCADE,
    part TEXT NOT NULL CHECK (part IN ('recent', 'recent_meta', 'state', 'meta', 'segments', 'applied_exchanges')),
    body TEXT NOT NULL DEFAULT '',
    expires_at INTEGER,
    PRIMARY KEY (session_id, part),
    CHECK ((part IN ('state', 'meta', 'recent_meta')) = (body <> ''))
) STRICT;

CREATE INDEX session_context_expiry ON session_context_parts (expires_at, session_id, part) WHERE expires_at IS NOT NULL;

CREATE TABLE session_context_items (
    session_id TEXT NOT NULL,
    part TEXT NOT NULL CHECK (part IN ('recent', 'segments', 'applied_exchanges')),
    item_key TEXT NOT NULL,
    ordinal INTEGER,
    body TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (session_id, part, item_key),
    FOREIGN KEY (session_id, part) REFERENCES session_context_parts (session_id, part) ON DELETE CASCADE,
    CHECK ((part = 'applied_exchanges') = (ordinal IS NULL)),
    CHECK ((part = 'applied_exchanges') = (body = ''))
) STRICT;

CREATE UNIQUE INDEX session_context_item_order ON session_context_items (session_id, part, ordinal) WHERE ordinal IS NOT NULL;

CREATE TABLE session_catalog_index (
    room_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    score REAL NOT NULL,
    expires_at INTEGER,
    PRIMARY KEY (room_id, user_id, session_id),
    FOREIGN KEY (room_id, user_id, session_id) REFERENCES session_metadata (room_id, user_id, session_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE session_catalog_active (
    room_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    expires_at INTEGER,
    PRIMARY KEY (room_id, user_id),
    FOREIGN KEY (room_id, user_id, session_id) REFERENCES session_metadata (room_id, user_id, session_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX session_catalog_order ON session_catalog_index (room_id, user_id, score DESC, session_id DESC);
CREATE INDEX session_catalog_index_expiry ON session_catalog_index (expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX session_catalog_active_expiry ON session_catalog_active (expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX session_catalog_active_owner ON session_catalog_active (room_id, user_id, session_id);

CREATE TABLE draw_image_context (
    scope_id BLOB NOT NULL PRIMARY KEY CHECK (length(scope_id) = 32),
    owner_id BLOB NOT NULL CHECK (length(owner_id) = 32),
    payload BLOB NOT NULL CHECK (length(payload) BETWEEN 1 AND 29360128),
    stored_at INTEGER NOT NULL,
    expires_at INTEGER,
    valid_until INTEGER NOT NULL
) STRICT;

CREATE INDEX draw_image_context_expiry ON draw_image_context (min(coalesce(expires_at, valid_until), valid_until));

CREATE TABLE observed_image_context (
    scope_key BLOB NOT NULL,
    scope_id BLOB NOT NULL PRIMARY KEY CHECK (length(scope_id) = 32),
    payload BLOB NOT NULL,
    indexed_at_ms INTEGER NOT NULL,
    stored_at INTEGER NOT NULL,
    expires_at INTEGER,
    valid_until INTEGER NOT NULL
) STRICT;

CREATE INDEX observed_image_context_expiry ON observed_image_context (min(coalesce(expires_at, valid_until), valid_until));
CREATE INDEX observed_image_context_age ON observed_image_context (indexed_at_ms);

CREATE TABLE chatbot_admin_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_utc TEXT NOT NULL,
    payload BLOB NOT NULL,
    expires_at INTEGER
) STRICT;

CREATE TABLE chatbot_abuse_state (
    subject TEXT NOT NULL,
    kind TEXT NOT NULL CONSTRAINT chatbot_abuse_kind CHECK (kind IN ('vio', 'mc', 'mute')),
    value INTEGER NOT NULL CONSTRAINT chatbot_abuse_value CHECK (value > 0 AND (kind <> 'mute' OR value = 1)),
    expires_at INTEGER,
    PRIMARY KEY (subject, kind)
) STRICT;

CREATE INDEX chatbot_abuse_expiry ON chatbot_abuse_state (expires_at) WHERE expires_at IS NOT NULL;

CREATE TABLE iris_nonce (
    scope TEXT NOT NULL,
    nonce_key TEXT NOT NULL CONSTRAINT chk_iris_nonce_digest CHECK (length(nonce_key) = 64 AND nonce_key NOT GLOB '*[^0-9a-f]*'),
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    CONSTRAINT pk_iris_nonce PRIMARY KEY (scope, nonce_key)
) STRICT;

CREATE INDEX idx_iris_nonce_prune ON iris_nonce (scope, expires_at);

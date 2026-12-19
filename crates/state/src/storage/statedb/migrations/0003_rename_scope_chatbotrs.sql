CREATE TEMP TABLE _tmp_inbox_metadata AS
SELECT inbox_id, last_error, retry_scheduled, resolved_at, resolved_by, resolution_disposition
FROM chatbot_webhook_inbox_metadata;

CREATE TEMP TABLE _tmp_inbox_seq AS
SELECT seq
FROM sqlite_sequence
WHERE name = 'iris_webhook_inbox';

DROP TRIGGER chatbot_inbox_resolution_guard_insert;
DROP TRIGGER chatbot_inbox_resolution_guard_update;
DROP TRIGGER chatbot_inbox_resolved_state_guard;

CREATE TABLE iris_webhook_inbox_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope TEXT NOT NULL CHECK (scope = 'chatbotrs'),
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

INSERT INTO iris_webhook_inbox_new (
    id, scope, message_id, ordering_key, payload, status, attempts,
    available_at, claim_token, lease_until, terminal_at, terminal_reason, created_at, updated_at
)
SELECT
    id,
    CASE WHEN scope = 'chatbotgo' THEN 'chatbotrs' ELSE scope END,
    message_id,
    ordering_key,
    payload,
    status,
    attempts,
    available_at,
    claim_token,
    lease_until,
    terminal_at,
    terminal_reason,
    created_at,
    updated_at
FROM iris_webhook_inbox;

DELETE FROM chatbot_webhook_inbox_metadata;
DROP TABLE iris_webhook_inbox;
ALTER TABLE iris_webhook_inbox_new RENAME TO iris_webhook_inbox;

DELETE FROM sqlite_sequence WHERE name = 'iris_webhook_inbox';
INSERT INTO sqlite_sequence (name, seq)
SELECT
    'iris_webhook_inbox',
    MAX(
        COALESCE((SELECT MAX(seq) FROM _tmp_inbox_seq), 0),
        COALESCE((SELECT MAX(id) FROM iris_webhook_inbox), 0)
    )
WHERE EXISTS (SELECT 1 FROM _tmp_inbox_seq)
   OR EXISTS (SELECT 1 FROM iris_webhook_inbox);
DROP TABLE _tmp_inbox_seq;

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

INSERT INTO chatbot_webhook_inbox_metadata (
    inbox_id, last_error, retry_scheduled, resolved_at, resolved_by, resolution_disposition
)
SELECT inbox_id, last_error, retry_scheduled, resolved_at, resolved_by, resolution_disposition
FROM _tmp_inbox_metadata;
DROP TABLE _tmp_inbox_metadata;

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

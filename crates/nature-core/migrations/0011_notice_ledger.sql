-- Phase 20 quiet gate and crash-safe notice ledger (RFC 0246 section 4).
--
-- Notice delivery is intentionally separate from the task-bound operations ledger: it has no
-- Task. The partial index is the storage-level concurrency boundary against duplicate delivery.
CREATE TABLE notice_topics (
    topic_id              TEXT PRIMARY KEY,
    source_id             TEXT NOT NULL,
    urgency               TEXT NOT NULL CHECK (urgency IN ('normal','urgent')),
    salience              INTEGER NOT NULL,
    ignore_count          INTEGER NOT NULL,
    last_notice_at_millis INTEGER,
    updated_at_millis     INTEGER NOT NULL
);

CREATE TABLE notice_intents (
    intent_id             TEXT PRIMARY KEY,
    topic_id              TEXT NOT NULL REFERENCES notice_topics (topic_id),
    urgency               TEXT NOT NULL CHECK (urgency IN ('normal','urgent')),
    dedupe_key            TEXT NOT NULL UNIQUE,
    headline              TEXT NOT NULL,
    state                 TEXT NOT NULL CHECK (state IN ('inbox','deferred','queued','closed')),
    reason                TEXT NOT NULL,
    deliver_after_millis  INTEGER,
    created_at_millis     INTEGER NOT NULL,
    updated_at_millis     INTEGER NOT NULL
);

CREATE TABLE notice_decisions (
    decision_id          TEXT PRIMARY KEY,
    intent_id            TEXT UNIQUE REFERENCES notice_intents (intent_id),
    topic_id             TEXT NOT NULL REFERENCES notice_topics (topic_id),
    source_id            TEXT NOT NULL,
    signal_key           TEXT NOT NULL,
    content_digest       BLOB NOT NULL CHECK (length(content_digest) = 32),
    urgency              TEXT NOT NULL CHECK (urgency IN ('normal', 'urgent')),
    decision             TEXT NOT NULL,
    reason               TEXT NOT NULL,
    deliver_after_millis INTEGER,
    decided_at_millis    INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_notice_decisions_signal
    ON notice_decisions (source_id, signal_key, content_digest);

CREATE TABLE notice_operations (
    operation_id         TEXT PRIMARY KEY,
    intent_id            TEXT NOT NULL REFERENCES notice_intents (intent_id),
    channel              TEXT NOT NULL,
    attempt              INTEGER NOT NULL,
    idempotency_key      TEXT NOT NULL UNIQUE,
    status               TEXT NOT NULL CHECK (status IN ('Pending','Executing','Succeeded','Failed','Unknown')),
    review_status        TEXT NOT NULL CHECK (review_status IN ('Unreviewed','ConfirmedSuccess','ConfirmedFailure','ManuallyClosed')),
    created_at_millis    INTEGER NOT NULL,
    started_at_millis    INTEGER,
    dispatched_at_millis INTEGER,
    finished_at_millis   INTEGER,
    result_summary       TEXT NOT NULL DEFAULT ''
);

CREATE TABLE notice_operation_reviews (
    review_id          TEXT PRIMARY KEY,
    operation_id       TEXT NOT NULL REFERENCES notice_operations (operation_id),
    reviewer           TEXT NOT NULL,
    reviewed_at        INTEGER NOT NULL,
    review_outcome     TEXT NOT NULL CHECK (review_outcome IN
        ('ConfirmedSuccess', 'ConfirmedFailure', 'ManuallyClosed')),
    evidence_type      TEXT NOT NULL CHECK (evidence_type IN
        ('ReadOnlyExternalQuery', 'IdempotentResultQuery', 'HumanVoucher')),
    evidence_ref       TEXT NOT NULL
);

CREATE UNIQUE INDEX idx_notice_operation_reviews_operation
    ON notice_operation_reviews (operation_id);

CREATE TABLE notice_events (
    event_id            TEXT PRIMARY KEY,
    intent_id           TEXT REFERENCES notice_intents (intent_id),
    operation_id        TEXT REFERENCES notice_operations (operation_id),
    event_kind          TEXT NOT NULL,
    payload             TEXT NOT NULL,
    created_at_millis   INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_notice_ops_pending
    ON notice_operations (intent_id)
    WHERE status IN ('Pending','Executing');

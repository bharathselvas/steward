CREATE TABLE operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    operation_type TEXT NOT NULL,
    target_installation_id TEXT NOT NULL,
    target_display_name TEXT,
    source TEXT,
    scope TEXT,
    state TEXT NOT NULL,
    preview_status TEXT NOT NULL,
    started_at_epoch_ms INTEGER,
    completed_at_epoch_ms INTEGER,
    outcome TEXT,
    error_code TEXT,
    error_message TEXT,
    preview_json TEXT NOT NULL
);

CREATE UNIQUE INDEX one_active_operation_per_installation
ON operations(target_installation_id)
WHERE state IN (
    'preparing',
    'awaiting_confirmation',
    'awaiting_authorization',
    'approved',
    'running'
);

CREATE INDEX operation_history_by_start
ON operations(started_at_epoch_ms DESC);

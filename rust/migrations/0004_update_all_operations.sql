CREATE TABLE update_all_operations (
    operation_id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL,
    started_at_epoch_ms INTEGER,
    completed_at_epoch_ms INTEGER,
    preview_json TEXT NOT NULL
);

CREATE INDEX update_all_history_by_start
ON update_all_operations(started_at_epoch_ms DESC);

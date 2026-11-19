CREATE TABLE operation_events (
    event_id INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT NOT NULL REFERENCES operations(operation_id) ON DELETE CASCADE,
    state TEXT NOT NULL,
    recorded_at_epoch_ms INTEGER NOT NULL,
    message TEXT
);

CREATE INDEX operation_events_by_operation
ON operation_events(operation_id, event_id);

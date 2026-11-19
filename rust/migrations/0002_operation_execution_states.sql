DROP INDEX one_active_operation_per_installation;

CREATE UNIQUE INDEX one_active_operation_per_installation
ON operations(target_installation_id)
WHERE state IN (
    'preparing',
    'validating_target',
    'preview_ready',
    'awaiting_confirmation',
    'awaiting_authorization',
    'approved',
    'running',
    'verifying_result'
);

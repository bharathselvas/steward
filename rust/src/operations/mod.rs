pub mod backend;
mod flatpak;
pub mod model;
mod preview;
mod snap;
mod store;

pub use model::{
    AffectedPackage, AuthorizationRequirement, ConfirmationStatus, DiskSpaceImpact,
    InstallationIdentity, OperationCommandResult, OperationError, OperationErrorCode,
    OperationHistoryEntry, OperationHistorySnapshot, OperationId, OperationOutcome,
    OperationPreview, OperationProgress, OperationResult, OperationState, OperationTarget,
    OperationType, OperationWarning, OperationWarningCode, PackageChangeKind, PreviewStatus,
    WarningSeverity,
};
pub use preview::preview_operation;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use self::store::OperationStore;
use model::OperationOutcome as Outcome;

static OPERATION_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn new_operation_id() -> OperationId {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let sequence = OPERATION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    OperationId {
        value: format!(
            "steward-{timestamp:x}-{:x}-{sequence:x}",
            std::process::id()
        ),
    }
}

pub(crate) fn installation_identity(value: String) -> InstallationIdentity {
    InstallationIdentity { value }
}

pub(crate) fn timestamp_epoch_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
}

pub(crate) fn progress(message: &str) -> model::OperationProgress {
    model::OperationProgress {
        completed: None,
        total: None,
        percent: None,
        message: message.to_owned(),
    }
}

pub(crate) fn cancelled_result() -> model::OperationResult {
    model::OperationResult {
        outcome: Outcome::Cancelled,
        completed_at_epoch_ms: timestamp_epoch_ms(),
        message: Some("Operation preview cancelled.".to_owned()),
        error: None,
    }
}

pub fn confirm_operation(operation_id: String) -> OperationCommandResult {
    update_operation(operation_id, OperationStore::confirm)
}

pub async fn cancel_operation(operation_id: String) -> OperationCommandResult {
    let operation = match OperationStore::open_default().and_then(|store| store.get(&operation_id))
    {
        Ok(operation) => operation,
        Err(error) => {
            return OperationCommandResult {
                operation_id: OperationId {
                    value: operation_id,
                },
                state: None,
                error: Some(error),
            };
        }
    };
    if operation.state == OperationState::Running
        && operation.target.source == Some(crate::inventory::InstallationSource::Snap)
    {
        return snap::cancel(operation_id).await;
    }
    update_operation(operation_id, OperationStore::cancel)
}

pub async fn execute_operation(operation_id: String) -> OperationPreview {
    let source = OperationStore::open_default()
        .and_then(|store| store.get(&operation_id))
        .map(|operation| operation.target.source);
    match source {
        Ok(Some(crate::inventory::InstallationSource::Snap)) => snap::execute(operation_id).await,
        _ => flatpak::execute(operation_id).await,
    }
}

pub fn operation_status(operation_id: String) -> OperationPreview {
    match OperationStore::open_default().and_then(|store| store.get(&operation_id)) {
        Ok(preview) => preview,
        Err(error) => flatpak::operation_error_preview(operation_id, error),
    }
}

pub async fn recover_interrupted_operations() -> OperationHistorySnapshot {
    let entries = match OperationStore::open_default().and_then(|store| store.history(200)) {
        Ok(entries) => entries,
        Err(error) => {
            return OperationHistorySnapshot {
                entries: Vec::new(),
                error: Some(error),
            };
        }
    };
    for entry in entries {
        if matches!(
            entry.state,
            OperationState::Running | OperationState::PartiallyCompleted
        ) {
            let operation = match OperationStore::open_default()
                .and_then(|store| store.get(&entry.operation_id.value))
            {
                Ok(operation) => operation,
                Err(error) => {
                    return OperationHistorySnapshot {
                        entries: Vec::new(),
                        error: Some(error),
                    };
                }
            };
            if operation.target.source == Some(crate::inventory::InstallationSource::Flatpak)
                && operation.state == OperationState::Running
            {
                if let Err(error) = flatpak::recover_interrupted(operation).await {
                    return OperationHistorySnapshot {
                        entries: Vec::new(),
                        error: Some(error),
                    };
                }
            } else if operation.target.source == Some(crate::inventory::InstallationSource::Snap) {
                if let Err(error) = snap::recover_interrupted(operation).await {
                    return OperationHistorySnapshot {
                        entries: Vec::new(),
                        error: Some(error),
                    };
                }
            } else if operation.state == OperationState::Running {
                return OperationHistorySnapshot {
                    entries: Vec::new(),
                    error: Some(OperationError {
                        code: OperationErrorCode::ExecutionDisabled,
                        message: "An interrupted operation uses a backend that cannot be reconciled automatically.".to_owned(),
                    }),
                };
            }
        }
    }
    operation_history(200)
}

pub fn operation_history(limit: u32) -> OperationHistorySnapshot {
    match OperationStore::open_default().and_then(|store| store.history(limit as usize)) {
        Ok(entries) => OperationHistorySnapshot {
            entries,
            error: None,
        },
        Err(error) => OperationHistorySnapshot {
            entries: Vec::new(),
            error: Some(error),
        },
    }
}

fn update_operation(
    operation_id: String,
    update: fn(&mut OperationStore, &str) -> Result<OperationPreview, OperationError>,
) -> OperationCommandResult {
    let result =
        OperationStore::open_default().and_then(|mut store| update(&mut store, &operation_id));
    match result {
        Ok(preview) => OperationCommandResult {
            operation_id: preview.operation_id,
            state: Some(preview.state),
            error: None,
        },
        Err(error) => OperationCommandResult {
            operation_id: OperationId {
                value: operation_id,
            },
            state: None,
            error: Some(error),
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn generated_operation_ids_are_unique_and_nonempty() {
        let first = super::new_operation_id();
        let second = super::new_operation_id();
        assert!(!first.value.is_empty());
        assert_ne!(first, second);
    }
}

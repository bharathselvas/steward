pub mod backend;
pub mod model;
mod preview;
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

pub fn cancel_operation(operation_id: String) -> OperationCommandResult {
    update_operation(operation_id, OperationStore::cancel)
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

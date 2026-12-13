use crate::inventory;
use crate::inventory::updates::{
    check_for_updates_with_inventory, UpdateAvailability, UpdateCheckStatus, UpdateRecord,
};

use super::model::{
    OperationError, OperationErrorCode, OperationId, OperationOutcome, OperationProgress,
    OperationState, OperationType, UpdateAllCommandResult, UpdateAllItem, UpdateAllItemState,
    UpdateAllPreview, UpdateAllState,
};
use super::store::OperationStore;
use super::timestamp_epoch_ms;

pub(crate) async fn preview() -> UpdateAllPreview {
    let inventory = inventory::discover().await;
    let snapshot = check_for_updates_with_inventory(inventory.clone()).await;
    let operation_id = super::new_operation_id();
    let mut batch = UpdateAllPreview {
        operation_id,
        state: UpdateAllState::Preparing,
        items: snapshot
            .results
            .iter()
            .map(|record| UpdateAllItem {
                update: record.clone(),
                state: match record.status {
                    UpdateAvailability::Available => UpdateAllItemState::Preparing,
                    UpdateAvailability::UpToDate => UpdateAllItemState::UpToDate,
                    UpdateAvailability::Unsupported => UpdateAllItemState::Unsupported,
                    UpdateAvailability::Unknown
                    | UpdateAvailability::BackendUnavailable
                    | UpdateAvailability::CheckFailed => UpdateAllItemState::CheckFailed,
                },
                operation_id: None,
                operation: None,
                error: record
                    .error
                    .as_ref()
                    .map(|error| map_update_error(error, &record.status)),
                remaining_pending: record.status == UpdateAvailability::Available,
            })
            .collect(),
        sources: snapshot.sources.clone(),
        active_operation_id: None,
        cancellation_requested: false,
        progress: None,
        started_at_epoch_ms: timestamp_epoch_ms(),
        completed_at_epoch_ms: None,
        error: None,
    };
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => return fail_batch(batch, error),
    };
    if let Err(error) = supersede_unconfirmed_batches(&mut store) {
        return fail_batch(batch, error);
    }
    if let Err(error) = store.persist_update_all(&batch) {
        return fail_batch(batch, error);
    }

    for index in 0..batch.items.len() {
        if batch.items[index].state != UpdateAllItemState::Preparing {
            continue;
        }
        let record = batch.items[index].update.clone();
        let child = super::preview::preview_operation_with_inventory(
            record.installation_id.clone(),
            OperationType::Update,
            inventory.clone(),
            Some(snapshot.clone()),
        )
        .await;
        batch.items[index].state = if child.state == OperationState::AwaitingConfirmation
            && child.preview_status != super::model::PreviewStatus::Unsupported
        {
            UpdateAllItemState::Ready
        } else if child.preview_status == super::model::PreviewStatus::Unsupported {
            UpdateAllItemState::Unsupported
        } else {
            UpdateAllItemState::Failed
        };
        batch.items[index].error = child.error.clone();
        batch.items[index].operation_id = Some(child.operation_id.clone());
        batch.items[index].operation = Some(child);
        if let Err(error) = store.update_update_all(&mut batch, &UpdateAllState::Preparing) {
            return fail_batch(batch, error);
        }
    }

    batch.state = UpdateAllState::AwaitingConfirmation;
    if let Err(error) = store.update_update_all(&mut batch, &UpdateAllState::Preparing) {
        return fail_batch(batch, error);
    }
    batch
}

pub(crate) fn status(operation_id: String) -> UpdateAllPreview {
    match OperationStore::open_default().and_then(|store| store.get_update_all(&operation_id)) {
        Ok(batch) => batch,
        Err(error) => failed_batch(
            OperationId {
                value: operation_id,
            },
            error,
        ),
    }
}

pub(crate) fn confirm(operation_id: String) -> UpdateAllCommandResult {
    let result = (|| {
        let mut store = OperationStore::open_default()?;
        let mut batch = store.get_update_all(&operation_id)?;
        if batch.state != UpdateAllState::AwaitingConfirmation {
            return Err(invalid_state(
                "Only a prepared Update All operation can be confirmed.",
            ));
        }
        if !batch
            .items
            .iter()
            .any(|item| item.state == UpdateAllItemState::Ready)
        {
            return Err(invalid_state(
                "There are no validated, supported application updates to execute.",
            ));
        }
        batch.state = UpdateAllState::Approved;
        store.update_update_all(&mut batch, &UpdateAllState::AwaitingConfirmation)?;
        Ok(batch.state)
    })();
    command_result(operation_id, result)
}

pub(crate) async fn cancel(operation_id: String) -> UpdateAllCommandResult {
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => return command_result(operation_id, Err(error)),
    };
    let mut batch = match store.get_update_all(&operation_id) {
        Ok(batch) => batch,
        Err(error) => return command_result(operation_id, Err(error)),
    };
    match batch.state {
        UpdateAllState::AwaitingConfirmation | UpdateAllState::Approved => {
            if let Err(error) = cancel_pending_batch(&mut store, &mut batch) {
                return command_result(operation_id, Err(error));
            }
        }
        UpdateAllState::Running => {
            batch.cancellation_requested = true;
            let active_operation_id = batch.active_operation_id.clone();
            if let Err(error) = store.update_update_all(&mut batch, &UpdateAllState::Running) {
                return command_result(operation_id, Err(error));
            }
            if let Some(active_operation_id) = active_operation_id {
                let result = super::cancel_operation(active_operation_id.value).await;
                if let Some(error) = result.error {
                    batch.error = Some(error.clone());
                    let _ = store.update_update_all(&mut batch, &UpdateAllState::Running);
                    return command_result(operation_id, Err(error));
                }
            }
        }
        _ => {
            return command_result(
                operation_id,
                Err(invalid_state(
                    "Only an unfinished Update All operation can be cancelled.",
                )),
            )
        }
    }
    command_result(operation_id, Ok(batch.state))
}

pub(crate) async fn execute(operation_id: String) -> UpdateAllPreview {
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => {
            return failed_batch(
                OperationId {
                    value: operation_id,
                },
                error,
            )
        }
    };
    let mut batch = match store.get_update_all(&operation_id) {
        Ok(batch) => batch,
        Err(error) => {
            return failed_batch(
                OperationId {
                    value: operation_id,
                },
                error,
            )
        }
    };
    if batch.state != UpdateAllState::Approved {
        return fail_batch(
            batch,
            invalid_state("Only a confirmed Update All operation can be executed."),
        );
    }
    batch.state = UpdateAllState::Running;
    if let Err(error) = store.update_update_all(&mut batch, &UpdateAllState::Approved) {
        return fail_batch(batch, error);
    }

    let total = batch
        .items
        .iter()
        .filter(|item| item.state == UpdateAllItemState::Ready)
        .count() as u64;
    let mut completed = 0u64;
    for index in 0..batch.items.len() {
        let current = match store.get_update_all(&operation_id) {
            Ok(current) => current,
            Err(error) => {
                batch.error = Some(error);
                break;
            }
        };
        if current.cancellation_requested {
            batch = current;
            break;
        }
        if batch.items[index].state != UpdateAllItemState::Ready {
            continue;
        }
        let Some(child_id) = batch.items[index].operation_id.clone() else {
            batch.items[index].state = UpdateAllItemState::Failed;
            batch.items[index].error = Some(invalid_state(
                "A validated update is missing its persisted child operation.",
            ));
            completed += 1;
            if let Err(error) = persist_running(&mut store, &mut batch, completed, total) {
                batch.error = Some(error);
                break;
            }
            continue;
        };
        batch.active_operation_id = Some(child_id.clone());
        if let Err(error) = persist_running(&mut store, &mut batch, completed, total) {
            batch.error = Some(error);
            break;
        }
        let confirmation = super::confirm_operation(child_id.value.clone());
        if let Some(error) = confirmation.error {
            batch.items[index].state = UpdateAllItemState::Failed;
            batch.items[index].error = Some(error);
            batch.active_operation_id = None;
            completed += 1;
            if let Err(error) = persist_running(&mut store, &mut batch, completed, total) {
                batch.error = Some(error);
                break;
            }
            continue;
        }
        let operation = super::execute_operation(child_id.value.clone()).await;
        batch.items[index].state = item_state_for_operation(&operation);
        batch.items[index].error = operation.error.clone().or_else(|| {
            operation
                .result
                .as_ref()
                .and_then(|result| result.error.clone())
        });
        batch.items[index].operation = Some(operation);
        batch.active_operation_id = None;
        completed += 1;
        if let Err(error) = persist_running(&mut store, &mut batch, completed, total) {
            batch.error = Some(error);
            break;
        }
    }

    if let Ok(current) = store.get_update_all(&operation_id) {
        batch.cancellation_requested |= current.cancellation_requested;
        if batch.error.is_none() {
            batch.error = current.error;
        }
    }
    cancel_unstarted_children(&mut store, &mut batch);
    batch.active_operation_id = None;
    batch.progress = Some(OperationProgress {
        completed: Some(completed),
        total: Some(total),
        percent: (total > 0).then(|| ((completed * 100) / total).min(100) as u8),
        message: "Refreshing inventory and update status.".to_owned(),
    });

    let refreshed_inventory = inventory::discover().await;
    let refreshed = check_for_updates_with_inventory(refreshed_inventory).await;
    batch.sources = refreshed.sources.clone();
    merge_remaining_updates(&mut batch.items, refreshed.results);
    batch.state = final_state(&batch);
    batch.completed_at_epoch_ms = timestamp_epoch_ms();
    batch.progress = None;
    if let Err(error) = store.update_update_all(&mut batch, &UpdateAllState::Running) {
        batch.state = UpdateAllState::Failed;
        batch.error = Some(error);
    }
    batch
}

pub(crate) async fn recover_interrupted() -> Result<(), OperationError> {
    let mut store = OperationStore::open_default()?;
    let batches = store.update_all_history(200)?;
    for mut batch in batches {
        if !matches!(
            batch.state,
            UpdateAllState::Preparing
                | UpdateAllState::AwaitingConfirmation
                | UpdateAllState::Approved
                | UpdateAllState::Running
        ) {
            continue;
        }
        let expected = batch.state.clone();
        let was_running = expected == UpdateAllState::Running;
        if let Some(active_id) = batch.active_operation_id.as_ref() {
            if let Ok(operation) = store.get(&active_id.value) {
                if let Some(item) = batch
                    .items
                    .iter_mut()
                    .find(|item| item.operation_id.as_ref() == Some(active_id))
                {
                    item.operation = Some(operation.clone());
                    item.state = match operation.result.as_ref().map(|result| &result.outcome) {
                        Some(OperationOutcome::Succeeded) => UpdateAllItemState::Succeeded,
                        Some(OperationOutcome::Cancelled) => UpdateAllItemState::Cancelled,
                        _ => UpdateAllItemState::Failed,
                    };
                    item.error = operation.error;
                }
            }
        }
        for item in &mut batch.items {
            if item.state == UpdateAllItemState::Ready
                || item.state == UpdateAllItemState::Preparing
            {
                item.state = UpdateAllItemState::Skipped;
            }
        }
        cancel_unstarted_children(&mut store, &mut batch);
        batch.state = if !was_running {
            UpdateAllState::Cancelled
        } else if batch
            .items
            .iter()
            .any(|item| item.state == UpdateAllItemState::Succeeded)
        {
            UpdateAllState::PartiallyCompleted
        } else {
            UpdateAllState::Failed
        };
        batch.active_operation_id = None;
        batch.progress = None;
        batch.completed_at_epoch_ms = timestamp_epoch_ms();
        batch.error = Some(invalid_state(
            "Steward restarted before Update All completed. Completed child operations were reconciled; remaining updates were not resumed automatically.",
        ));
        store.update_update_all(&mut batch, &expected)?;
    }
    Ok(())
}

fn persist_running(
    store: &mut OperationStore,
    batch: &mut UpdateAllPreview,
    completed: u64,
    total: u64,
) -> Result<(), OperationError> {
    batch.progress = Some(OperationProgress {
        completed: Some(completed),
        total: Some(total),
        percent: (total > 0).then(|| ((completed * 100) / total).min(100) as u8),
        message: "Executing updates sequentially.".to_owned(),
    });
    store.update_update_all(batch, &UpdateAllState::Running)
}

fn merge_remaining_updates(items: &mut Vec<UpdateAllItem>, refreshed: Vec<UpdateRecord>) {
    for record in refreshed {
        if let Some(item) = items
            .iter_mut()
            .find(|item| item.update.installation_id == record.installation_id)
        {
            item.remaining_pending = record.status == UpdateAvailability::Available;
            item.update = record;
        } else if record.status == UpdateAvailability::Available {
            items.push(UpdateAllItem {
                update: record,
                state: UpdateAllItemState::Skipped,
                operation_id: None,
                operation: None,
                error: None,
                remaining_pending: true,
            });
        }
    }
}

/// Cancels a batch that has not started executing, along with the child
/// previews it reserved.
fn cancel_pending_batch(
    store: &mut OperationStore,
    batch: &mut UpdateAllPreview,
) -> Result<(), OperationError> {
    let expected = batch.state.clone();
    batch.state = UpdateAllState::Cancelled;
    batch.cancellation_requested = true;
    batch.completed_at_epoch_ms = timestamp_epoch_ms();
    cancel_unstarted_children(store, batch);
    store.update_update_all(batch, &expected)
}

/// A new Update All preview replaces any earlier one the user never confirmed
/// (for example, they left the screen). Approved or running batches still
/// block a new one.
fn supersede_unconfirmed_batches(store: &mut OperationStore) -> Result<(), OperationError> {
    for mut stale in store.update_all_history(200)? {
        if stale.state != UpdateAllState::AwaitingConfirmation {
            continue;
        }
        match cancel_pending_batch(store, &mut stale) {
            Ok(()) => {}
            Err(error) if error.code == OperationErrorCode::InvalidStateTransition => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn cancel_unstarted_children(store: &mut OperationStore, batch: &mut UpdateAllPreview) {
    for item in &mut batch.items {
        if item.state != UpdateAllItemState::Ready && item.state != UpdateAllItemState::Preparing {
            continue;
        }
        if let Some(operation_id) = item.operation_id.as_ref() {
            match store.get(&operation_id.value) {
                Ok(operation)
                    if matches!(
                        operation.state,
                        OperationState::AwaitingConfirmation
                            | OperationState::AwaitingAuthorization
                            | OperationState::Approved
                    ) =>
                {
                    if let Err(error) = store.cancel(&operation_id.value) {
                        item.error = Some(error);
                    }
                }
                Err(error) => item.error = Some(error),
                _ => {}
            }
        }
        item.state = UpdateAllItemState::Skipped;
    }
}

fn final_state(batch: &UpdateAllPreview) -> UpdateAllState {
    let any_succeeded = batch
        .items
        .iter()
        .any(|item| item.state == UpdateAllItemState::Succeeded);
    let incomplete = batch.items.iter().any(|item| {
        matches!(
            item.state,
            UpdateAllItemState::Failed
                | UpdateAllItemState::Unsupported
                | UpdateAllItemState::CheckFailed
                | UpdateAllItemState::Skipped
                | UpdateAllItemState::Cancelled
                | UpdateAllItemState::Preparing
        ) || item.remaining_pending
    }) || batch
        .sources
        .iter()
        .any(|source| source.status != UpdateCheckStatus::Checked);
    if batch.cancellation_requested {
        if any_succeeded {
            UpdateAllState::PartiallyCompleted
        } else {
            UpdateAllState::Cancelled
        }
    } else if batch
        .items
        .iter()
        .any(|item| item.state == UpdateAllItemState::Failed)
    {
        if any_succeeded {
            UpdateAllState::PartiallyCompleted
        } else {
            UpdateAllState::Failed
        }
    } else if incomplete {
        UpdateAllState::PartiallyCompleted
    } else {
        UpdateAllState::Completed
    }
}

fn item_state_for_operation(operation: &super::model::OperationPreview) -> UpdateAllItemState {
    match operation.result.as_ref().map(|result| &result.outcome) {
        Some(OperationOutcome::Succeeded) => UpdateAllItemState::Succeeded,
        Some(OperationOutcome::Cancelled) => UpdateAllItemState::Cancelled,
        _ => UpdateAllItemState::Failed,
    }
}

fn map_update_error(
    error: &crate::inventory::UpdateError,
    status: &UpdateAvailability,
) -> OperationError {
    OperationError {
        code: if *status == UpdateAvailability::BackendUnavailable {
            OperationErrorCode::BackendUnavailable
        } else {
            OperationErrorCode::PreviewFailed
        },
        message: error.message.clone(),
    }
}

fn command_result(
    operation_id: String,
    result: Result<UpdateAllState, OperationError>,
) -> UpdateAllCommandResult {
    match result {
        Ok(state) => UpdateAllCommandResult {
            operation_id: OperationId {
                value: operation_id,
            },
            state: Some(state),
            error: None,
        },
        Err(error) => UpdateAllCommandResult {
            operation_id: OperationId {
                value: operation_id,
            },
            state: None,
            error: Some(error),
        },
    }
}

fn failed_batch(operation_id: OperationId, error: OperationError) -> UpdateAllPreview {
    UpdateAllPreview {
        operation_id,
        state: UpdateAllState::Failed,
        items: Vec::new(),
        sources: Vec::new(),
        active_operation_id: None,
        cancellation_requested: false,
        progress: None,
        started_at_epoch_ms: timestamp_epoch_ms(),
        completed_at_epoch_ms: timestamp_epoch_ms(),
        error: Some(error),
    }
}

fn fail_batch(mut batch: UpdateAllPreview, error: OperationError) -> UpdateAllPreview {
    batch.state = UpdateAllState::Failed;
    batch.completed_at_epoch_ms = timestamp_epoch_ms();
    batch.error = Some(error);
    batch
}

fn invalid_state(message: &str) -> OperationError {
    OperationError {
        code: OperationErrorCode::InvalidStateTransition,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{InstallationScope, InstallationSource};
    use crate::inventory::updates::{UpdateErrorCode, UpdateSourceStatus, UpdateTargetKind};

    fn record(status: UpdateAvailability, id: &str) -> UpdateRecord {
        UpdateRecord {
            installation_id: id.to_owned(),
            application_identifier: Some(id.to_owned()),
            package_name: Some(id.to_owned()),
            display_name: id.to_owned(),
            source: InstallationSource::Flatpak,
            scope: InstallationScope::User,
            installed_version: Some("1.0".to_owned()),
            available_version: None,
            available_revision: None,
            available_commit: None,
            architecture: Some("x86_64".to_owned()),
            available_origin: Some("flathub".to_owned()),
            target_kind: UpdateTargetKind::Application,
            status,
            error: None,
        }
    }

    fn batch(items: Vec<UpdateAllItem>) -> UpdateAllPreview {
        UpdateAllPreview {
            operation_id: OperationId {
                value: "batch-test".to_owned(),
            },
            state: UpdateAllState::Running,
            items,
            sources: Vec::new(),
            active_operation_id: None,
            cancellation_requested: false,
            progress: None,
            started_at_epoch_ms: Some(1),
            completed_at_epoch_ms: None,
            error: None,
        }
    }

    fn item(state: UpdateAllItemState, status: UpdateAvailability) -> UpdateAllItem {
        UpdateAllItem {
            update: record(status, "app"),
            state,
            operation_id: None,
            operation: None,
            error: None,
            remaining_pending: false,
        }
    }

    #[test]
    fn final_state_preserves_partial_failure_and_check_uncertainty() {
        let partial = batch(vec![
            item(UpdateAllItemState::Succeeded, UpdateAvailability::UpToDate),
            item(UpdateAllItemState::Failed, UpdateAvailability::Available),
        ]);
        assert_eq!(final_state(&partial), UpdateAllState::PartiallyCompleted);

        let failed_check = batch(vec![item(
            UpdateAllItemState::CheckFailed,
            UpdateAvailability::CheckFailed,
        )]);
        assert_eq!(
            final_state(&failed_check),
            UpdateAllState::PartiallyCompleted
        );

        let mut failed_source = batch(vec![item(
            UpdateAllItemState::Succeeded,
            UpdateAvailability::UpToDate,
        )]);
        failed_source.sources.push(UpdateSourceStatus {
            source: InstallationSource::Snap,
            scope: InstallationScope::System,
            status: UpdateCheckStatus::Unavailable,
            checked_at_epoch_ms: None,
            message: Some("snapd is unavailable".to_owned()),
            error: None,
        });
        assert_eq!(
            final_state(&failed_source),
            UpdateAllState::PartiallyCompleted
        );

        let no_updates = batch(vec![item(
            UpdateAllItemState::UpToDate,
            UpdateAvailability::UpToDate,
        )]);
        assert_eq!(final_state(&no_updates), UpdateAllState::Completed);
    }

    #[test]
    fn refreshed_status_marks_remaining_updates_instead_of_reporting_success() {
        let mut items = vec![item(
            UpdateAllItemState::Succeeded,
            UpdateAvailability::Available,
        )];
        let mut still_pending = record(UpdateAvailability::Available, "app");
        still_pending.available_version = Some("2.0".to_owned());
        merge_remaining_updates(&mut items, vec![still_pending]);
        assert!(items[0].remaining_pending);
        assert_eq!(
            final_state(&batch(items)),
            UpdateAllState::PartiallyCompleted
        );
    }

    #[test]
    fn new_preview_supersedes_an_unconfirmed_batch_but_not_a_running_one() {
        let directory = std::env::temp_dir().join(format!(
            "steward-update-all-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or_default()
        ));
        let mut store =
            OperationStore::open(directory.join("history.sqlite3")).expect("SQLite database");
        let mut abandoned = batch(Vec::new());
        abandoned.operation_id.value = "abandoned".to_owned();
        abandoned.state = UpdateAllState::AwaitingConfirmation;
        store
            .persist_update_all(&abandoned)
            .expect("persist abandoned");

        supersede_unconfirmed_batches(&mut store).expect("supersede");
        let stored = store.get_update_all("abandoned").expect("stored batch");
        assert_eq!(stored.state, UpdateAllState::Cancelled);
        assert!(stored.cancellation_requested);

        let mut running = batch(Vec::new());
        running.operation_id.value = "running".to_owned();
        store.persist_update_all(&running).expect("persist running");
        supersede_unconfirmed_batches(&mut store).expect("supersede");
        assert_eq!(
            store
                .get_update_all("running")
                .expect("running batch")
                .state,
            UpdateAllState::Running
        );
        drop(store);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn failed_metadata_check_is_not_up_to_date() {
        let error = crate::inventory::UpdateError {
            code: UpdateErrorCode::QueryFailed,
            message: "metadata unavailable".to_owned(),
        };
        assert_eq!(
            map_update_error(&error, &UpdateAvailability::CheckFailed).message,
            "metadata unavailable"
        );
        assert_ne!(
            UpdateAllItemState::CheckFailed,
            UpdateAllItemState::UpToDate
        );
    }
}

use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::{sleep, Instant};

use crate::inventory::backends::snap::{
    installed_snap, SnapRecord, SnapRequestError, SnapdClient, SnapdResponse,
};
use crate::inventory::model::{InstallationScope, InstallationSource, InstalledApplication};
use crate::inventory::updates::{
    check_for_updates_with_inventory, UpdateAvailability, UpdateRecord,
};

use super::model::{
    AffectedPackage, AuthorizationRequirement, ConfirmationStatus, OperationError,
    OperationErrorCode, OperationOutcome, OperationPreview, OperationResult, OperationState,
    OperationType, OperationWarningCode, PackageChangeKind, PreviewStatus, WarningSeverity,
};
use super::store::OperationStore;
use super::{preview, progress};

const CHANGE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const POLL_INTERVAL: Duration = Duration::from_millis(700);
const MAX_MESSAGE_CHARS: usize = 500;

#[derive(Debug, Deserialize)]
struct Change {
    #[serde(default)]
    status: String,
    #[serde(default)]
    ready: bool,
    #[serde(default)]
    err: Option<String>,
    #[serde(default)]
    tasks: Vec<Task>,
}

#[derive(Debug, Deserialize)]
struct Task {
    #[serde(default)]
    status: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    progress: Option<TaskProgress>,
}

#[derive(Debug, Deserialize)]
struct TaskProgress {
    #[serde(default)]
    done: u64,
    #[serde(default)]
    total: u64,
    #[serde(default)]
    label: Option<String>,
}

pub(crate) async fn build_preview(
    mut operation: OperationPreview,
    application: &InstalledApplication,
    update: Option<&UpdateRecord>,
) -> OperationPreview {
    let Some(name) = application.package_name.as_deref() else {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Snap package name is missing from inventory.",
            PreviewStatus::Unsupported,
        );
    };
    if !valid_snap_name(name) {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Snap package name contains invalid characters.",
            PreviewStatus::Unsupported,
        );
    }
    if name == "snapd" {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::PreviewUnsupported,
            "Steward will not remove snapd.",
            PreviewStatus::Unsupported,
        );
    }

    let installed = match installed_snap(name).await {
        Ok(Some(installed)) => installed,
        Ok(None) => {
            return preview::failed_preview_from(
                operation,
                OperationErrorCode::InvalidTarget,
                "The selected Snap is no longer installed.",
                PreviewStatus::Unsupported,
            );
        }
        Err(error) => {
            return preview::failed_preview_from(
                operation,
                OperationErrorCode::BackendUnavailable,
                &request_error_message(error),
                PreviewStatus::Unsupported,
            );
        }
    };
    if !application_matches_snap(application, &installed) {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "The live Snap name, stable identity, application, revision, or tracking channel does not match inventory.",
            PreviewStatus::Unsupported,
        );
    }
    if installed.id.as_deref().map_or(true, str::is_empty) {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "snapd did not provide a stable Snap identity required for safe targeting.",
            PreviewStatus::Unsupported,
        );
    }

    let Some(revision) = nonempty(installed.revision.clone()) else {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "snapd did not provide the installed revision required for safe targeting.",
            PreviewStatus::Unsupported,
        );
    };
    let Some(installed_version) = nonempty(installed.version.clone()) else {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "snapd did not provide the installed version required for a safe preview.",
            PreviewStatus::Unsupported,
        );
    };
    let tracking_channel = nonempty(installed.tracking_channel.clone());
    if tracking_channel.is_none() {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "snapd did not provide the configured tracking channel required for safe targeting.",
            PreviewStatus::Unsupported,
        );
    }

    operation.target.installation = super::installation_identity(format!("snap:{name}"));
    operation.target.backend_identity = installed.id.clone();
    operation.target.application_identifier = application.application_identifier.clone();
    operation.target.branch = tracking_channel.clone();
    operation.target.installed_version = Some(installed_version);
    operation.target.installed_revision = Some(revision.clone());

    let change = match &operation.operation_type {
        OperationType::Update => {
            let Some(update) = update else {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::NoActionNeeded,
                    "No Snap refresh candidate exists for this installation.",
                    PreviewStatus::Unsupported,
                );
            };
            if update.status != UpdateAvailability::Available
                || update.source != InstallationSource::Snap
                || update.scope != InstallationScope::System
                || update.package_name.as_deref() != Some(name)
                || update.installation_id != application.installation_id
                || update.installed_version != application.version
            {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::InvalidTarget,
                    "The Snap refresh candidate does not match the selected installed Snap.",
                    PreviewStatus::Unsupported,
                );
            }
            if update.available_version.is_none() && update.available_revision.is_none() {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::InvalidTarget,
                    "snapd did not provide a candidate version or revision; the refresh cannot be bound to this approval.",
                    PreviewStatus::Unsupported,
                );
            }
            operation.target.proposed_version = update.available_version.clone();
            operation.target.proposed_revision = update.available_revision.clone();
            PackageChangeKind::Update
        }
        OperationType::Uninstall => PackageChangeKind::Remove,
    };

    operation.affected_packages.push(AffectedPackage {
        package_name: name.to_owned(),
        architecture: nonempty(installed.architecture.clone()),
        installed_version: nonempty(installed.version.clone()),
        proposed_version: operation.target.proposed_version.clone(),
        change,
        is_target: true,
    });
    operation.state = OperationState::AwaitingConfirmation;
    operation.preview_status = PreviewStatus::Incomplete;
    operation.confirmation_status = ConfirmationStatus::Pending;
    operation.authorization_requirement = AuthorizationRequirement::PolkitRequired;
    operation.dependency_effects_complete = false;
    operation.warnings.push(preview::warning(
        OperationWarningCode::IncompletePreview,
        WarningSeverity::Caution,
        "snapd provides no read-only transaction plan. Only the selected Snap is requested; related work exposed by snapd will be reported from its change tasks.",
    ));
    if operation.operation_type == OperationType::Uninstall {
        operation.warnings.push(preview::warning(
            OperationWarningCode::UserDataRetention,
            WarningSeverity::Information,
            "Removal uses snapd's normal non-purge behavior. snapd may create a restorable data snapshot; the original data is not left in place, and snapshot behavior is governed by snapd configuration.",
        ));
    }
    operation.preview_text = Some(format!(
        "Snap: {name}\nInstalled version: {}\nInstalled revision: {revision}\nTracking channel: {}\nRequested action: {}\nThe preview is incomplete; snapd's transaction effects are not fully enumerable before execution.",
        operation.target.installed_version.as_deref().unwrap_or("unknown"),
        tracking_channel.as_deref().unwrap_or("unknown"),
        match &operation.operation_type {
            OperationType::Update => "refresh exactly this Snap",
            OperationType::Uninstall => "remove exactly this Snap without purge",
        }
    ));
    operation.target.preview_fingerprint = match preview_fingerprint(&operation) {
        Ok(value) => Some(value),
        Err(error) => {
            return preview::failed_preview_from(
                operation,
                error.code,
                &error.message,
                PreviewStatus::Unsupported,
            );
        }
    };
    operation
}

pub(crate) async fn execute(operation_id: String) -> OperationPreview {
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let saved = match store.get(&operation_id) {
        Ok(preview) => preview,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    if saved.target.source != Some(InstallationSource::Snap)
        || saved.preview_status == PreviewStatus::Unsupported
        || saved.confirmation_status != ConfirmationStatus::Confirmed
    {
        return fail_pending(
            &mut store,
            saved,
            OperationErrorCode::InvalidStateTransition,
            "Execution requires explicit confirmation of a supported Snap preview.",
        );
    }
    if !fingerprint_matches(&saved) {
        return fail_pending(
            &mut store,
            saved,
            OperationErrorCode::InvalidTarget,
            "The stored Snap preview identity is invalid. Create a new preview.",
        );
    }
    match validate_current_target(&saved).await {
        Ok(_) => {}
        Err(error) => {
            return fail_pending(&mut store, saved, error.code, &error.message);
        }
    }

    let mut running = match store.begin_execution(&operation_id) {
        Ok(preview) => preview,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let initial_progress = progress(
        "Submitting one Snap operation to snapd; interactive Polkit authorization may be requested.",
    );
    running.progress = Some(initial_progress.clone());
    if let Err(error) = store.update_progress(&operation_id, initial_progress) {
        return fail_running(&mut store, running, error);
    }

    let name = match snap_name(&running) {
        Ok(name) => name,
        Err(error) => return fail_running(&mut store, running, error),
    };
    let action = match &running.operation_type {
        OperationType::Update => "refresh",
        OperationType::Uninstall => "remove",
    };
    let body = match action_request_body(action) {
        Ok(body) => body,
        Err(error) => return fail_running(&mut store, running, error),
    };
    let client = SnapdClient::system();
    let response = match client
        .request("POST", &format!("/v2/snaps/{name}"), Some(&body), true)
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return mark_uncertain(
                &mut store,
                running,
                OperationError {
                    code: OperationErrorCode::BackendUnavailable,
                    message: format!(
                        "Could not confirm snapd's response to the request. The operation may have started; inspect snapd before retrying. {}",
                        request_error_message(error)
                    ),
                },
            );
        }
    };
    let envelope = match parse_envelope(&response) {
        Ok(envelope) => envelope,
        Err(error) => return mark_uncertain(&mut store, running, error),
    };
    if let Some(error) = api_error(response.status, &envelope) {
        return fail_running(&mut store, running, error);
    }
    let Some(change_id) = envelope.get("change").and_then(Value::as_str) else {
        return mark_uncertain(
            &mut store,
            running,
            operation_error(
                OperationErrorCode::PreviewFailed,
                "snapd accepted a response without a change ID; the transaction state is unknown and must be inspected before retrying.",
            ),
        );
    };
    if !valid_change_id(change_id) || response.status != 202 {
        return mark_uncertain(
            &mut store,
            running,
            operation_error(
                OperationErrorCode::PreviewFailed,
                "snapd returned an invalid asynchronous change response; the transaction state is unknown.",
            ),
        );
    }
    if let Err(error) = store.set_snap_change_id(&operation_id, change_id.to_owned()) {
        return mark_uncertain(&mut store, running, error);
    }
    running.snap_change_id = Some(change_id.to_owned());

    match monitor_change(&mut store, &running, change_id, &client).await {
        Ok(change) => finalize_change(&mut store, running, change).await,
        Err(error) => mark_uncertain(&mut store, running, error),
    }
}

pub(crate) async fn cancel(operation_id: String) -> super::model::OperationCommandResult {
    let operation = match OperationStore::open_default().and_then(|store| store.get(&operation_id))
    {
        Ok(operation) => operation,
        Err(error) => return command_result(operation_id, None, Some(error)),
    };
    let Some(change_id) = operation.snap_change_id.as_deref() else {
        return command_result(
            operation_id,
            Some(operation.state),
            Some(operation_error(
                OperationErrorCode::CancellationUnsupported,
                "snapd has not returned a change ID yet; Steward cannot safely cancel this request.",
            )),
        );
    };
    if operation.state != OperationState::Running || !valid_change_id(change_id) {
        return command_result(
            operation_id,
            Some(operation.state),
            Some(operation_error(
                OperationErrorCode::CancellationUnsupported,
                "Only a running Snap operation with a valid snapd change ID can be aborted.",
            )),
        );
    }
    let body = br#"{"action":"abort"}"#;
    let response = match SnapdClient::system()
        .request(
            "POST",
            &format!("/v2/changes/{change_id}"),
            Some(body),
            true,
        )
        .await
    {
        Ok(response) => response,
        Err(error) => {
            return command_result(
                operation_id,
                Some(operation.state),
                Some(operation_error(
                    OperationErrorCode::BackendUnavailable,
                    &request_error_message(error),
                )),
            );
        }
    };
    let envelope = match parse_envelope(&response) {
        Ok(envelope) => envelope,
        Err(error) => return command_result(operation_id, Some(operation.state), Some(error)),
    };
    match api_error(response.status, &envelope) {
        Some(error) => command_result(operation_id, Some(operation.state), Some(error)),
        None => {
            let progress = super::model::OperationProgress {
                completed: None,
                total: None,
                percent: None,
                message:
                    "Abort requested from Steward. snapd may still finish or leave partial changes; monitoring continues."
                        .to_owned(),
            };
            let result = OperationStore::open_default()
                .and_then(|mut store| store.update_progress(&operation_id, progress));
            match result {
                Ok(()) => command_result(operation_id, Some(OperationState::Running), None),
                Err(error) => {
                    command_result(operation_id, Some(OperationState::Running), Some(error))
                }
            }
        }
    }
}

pub(crate) async fn recover_interrupted(
    mut operation: OperationPreview,
) -> Result<OperationPreview, OperationError> {
    if !matches!(
        operation.state,
        OperationState::Running | OperationState::PartiallyCompleted
    ) {
        return Ok(operation);
    }
    let mut store = OperationStore::open_default()?;
    if operation.state == OperationState::PartiallyCompleted {
        operation = store.resume_for_reconciliation(&operation.operation_id.value)?;
    }
    if let Some(change_id) = operation.snap_change_id.clone() {
        match monitor_change(&mut store, &operation, &change_id, &SnapdClient::system()).await {
            Ok(change) => Ok(finalize_change(&mut store, operation, change).await),
            Err(error) => Ok(mark_uncertain(&mut store, operation, error)),
        }
    } else {
        let current = verify_final_state(&operation).await?;
        let (state, outcome, message) = if current == FinalState::Satisfied {
            (
                OperationState::Completed,
                OperationOutcome::Succeeded,
                "Recovered after restart; the requested Snap state is present.",
            )
        } else {
            (
                OperationState::PartiallyCompleted,
                OperationOutcome::Partial,
                "Steward restarted before a snapd change ID was saved. The final state is not sufficient to determine whether the transaction is still active; inspect snapd before retrying.",
            )
        };
        finish(&mut store, operation, state, outcome, message, None)
    }
}

async fn validate_current_target(
    operation: &OperationPreview,
) -> Result<SnapRecord, OperationError> {
    let name = snap_name(operation)?;
    let installed = installed_snap(name)
        .await
        .map_err(map_request_error)?
        .ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                "The selected Snap is no longer installed.",
            )
        })?;
    if installed.name != name
        || installed.id != operation.target.backend_identity
        || installed.revision.as_deref() != operation.target.installed_revision.as_deref()
        || installed.version != operation.target.installed_version
        || installed.tracking_channel != operation.target.branch
        || installed.status.as_deref() != Some("active")
        || !selected_app_exists(
            &installed,
            operation.target.application_identifier.as_deref(),
        )
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The Snap name, identity, application, installed revision, version, or tracking channel changed since preview. Create a new preview.",
        ));
    }
    if operation.operation_type == OperationType::Update {
        let inventory = crate::inventory::discover().await;
        let updates = check_for_updates_with_inventory(inventory).await;
        let candidate = updates.results.iter().find(|candidate| {
            candidate.source == InstallationSource::Snap
                && candidate.package_name.as_deref() == Some(name)
                && candidate.status == UpdateAvailability::Available
        });
        if !candidate.is_some_and(|candidate| {
            candidate.available_version == operation.target.proposed_version
                && candidate.available_revision == operation.target.proposed_revision
        }) {
            return Err(operation_error(
                OperationErrorCode::InvalidTarget,
                "The Snap refresh candidate changed since preview. Create a new preview.",
            ));
        }
    }
    Ok(installed)
}

async fn monitor_change(
    store: &mut OperationStore,
    operation: &OperationPreview,
    change_id: &str,
    client: &SnapdClient,
) -> Result<Change, OperationError> {
    if !valid_change_id(change_id) {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The persisted snapd change ID is invalid.",
        ));
    }
    let deadline = Instant::now() + CHANGE_TIMEOUT;
    loop {
        if Instant::now() >= deadline {
            return Err(operation_error(
                OperationErrorCode::PreviewFailed,
                "Timed out monitoring snapd. The change ID is retained in history; inspect its state before retrying.",
            ));
        }
        if let Ok(response) = client
            .request("GET", &format!("/v2/changes/{change_id}"), None, false)
            .await
        {
            let envelope = parse_envelope(&response)?;
            if let Some(error) = api_error(response.status, &envelope) {
                return Err(error);
            }
            let change: Change =
                serde_json::from_value(envelope.get("result").cloned().unwrap_or(Value::Null))
                    .map_err(|error| {
                        operation_error(
                            OperationErrorCode::PreviewFailed,
                            &format!("snapd returned an invalid change status: {error}"),
                        )
                    })?;
            if is_terminal_change(&change) {
                return Ok(change);
            }
            let next_progress = change_progress(&change);
            if let Some(next_progress) = next_progress {
                store.update_progress(&operation.operation_id.value, next_progress)?;
            }
        }
        sleep(POLL_INTERVAL).await;
    }
}

async fn finalize_change(
    store: &mut OperationStore,
    operation: OperationPreview,
    change: Change,
) -> OperationPreview {
    let final_state = verify_final_state(&operation).await;
    let daemon_done = change.status == "Done";
    let aborted = matches!(change.status.as_str(), "Abort" | "Undone");
    let daemon_error = nonempty(change.err.clone());
    let (state, outcome, message, error) = match final_state {
        Ok(FinalState::Satisfied) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            success_message(&operation),
            None,
        ),
        Ok(FinalState::Unchanged) if aborted => (
            OperationState::Cancelled,
            OperationOutcome::Cancelled,
            "snapd aborted the change and the original Snap state remains. Cancellation does not imply rollback.",
            None,
        ),
        Ok(FinalState::Unchanged) if daemon_error.is_some() || !daemon_done => {
            let error = operation_error(
                OperationErrorCode::PreviewFailed,
                daemon_error.as_deref().unwrap_or("snapd did not complete the requested change."),
            );
            (
                OperationState::Failed,
                OperationOutcome::Failed,
                "snapd did not reach the requested final Snap state.",
                Some(error),
            )
        }
        Ok(FinalState::Unchanged) => {
            let error = operation_error(
                OperationErrorCode::PreviewFailed,
                "snapd reported completion, but the installed Snap state did not change as requested.",
            );
            (
                OperationState::Failed,
                OperationOutcome::Failed,
                "The requested Snap state was not verified.",
                Some(error),
            )
        }
        Ok(FinalState::Other) => {
            let error = operation_error(
                OperationErrorCode::PreviewFailed,
                daemon_error
                    .as_deref()
                    .unwrap_or("snapd left the selected Snap in an unexpected state."),
            );
            (
                OperationState::PartiallyCompleted,
                OperationOutcome::Partial,
                "snapd finished, but the requested final Snap state could not be verified. Inspect the installation before retrying.",
                Some(error),
            )
        }
        Err(error) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "snapd finished, but Steward could not verify the resulting Snap state.",
            Some(error),
        ),
    };
    let operation_id = operation.operation_id.value.clone();
    finish(store, operation, state, outcome, message, error)
        .unwrap_or_else(|error| super::flatpak::operation_error_preview(operation_id, error))
}

async fn verify_final_state(operation: &OperationPreview) -> Result<FinalState, OperationError> {
    let name = snap_name(operation)?;
    let installed = installed_snap(name).await.map_err(map_request_error)?;
    match &operation.operation_type {
        OperationType::Uninstall => match installed {
            None => Ok(FinalState::Satisfied),
            Some(current)
                if current.id == operation.target.backend_identity
                    && current.revision.as_deref()
                        == operation.target.installed_revision.as_deref() =>
            {
                Ok(FinalState::Unchanged)
            }
            Some(_) => Ok(FinalState::Other),
        },
        OperationType::Update => {
            let Some(current) = installed else {
                return Ok(FinalState::Other);
            };
            let same_channel = current.tracking_channel == operation.target.branch;
            let expected_revision = operation.target.proposed_revision.as_deref();
            let new_revision =
                current.revision.as_deref() != operation.target.installed_revision.as_deref();
            let revision_matches = new_revision
                && expected_revision.map_or(true, |revision| {
                    current.revision.as_deref() == Some(revision)
                });
            let version_matches = operation
                .target
                .proposed_version
                .as_ref()
                .map_or(true, |version| current.version.as_ref() == Some(version));
            if current.id == operation.target.backend_identity
                && same_channel
                && revision_matches
                && version_matches
            {
                Ok(FinalState::Satisfied)
            } else if current.id == operation.target.backend_identity
                && current.revision == operation.target.installed_revision
                && current.version == operation.target.installed_version
            {
                Ok(FinalState::Unchanged)
            } else {
                Ok(FinalState::Other)
            }
        }
    }
}

fn finish(
    store: &mut OperationStore,
    mut operation: OperationPreview,
    state: OperationState,
    outcome: OperationOutcome,
    message: &str,
    error: Option<OperationError>,
) -> Result<OperationPreview, OperationError> {
    if operation.state == OperationState::Running {
        operation = store.begin_verification(operation)?;
    }
    operation.state = state;
    operation.completed_at_epoch_ms = super::timestamp_epoch_ms();
    operation.error = error.clone();
    operation.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: operation.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    store.finish(operation)
}

fn fail_pending(
    store: &mut OperationStore,
    saved: OperationPreview,
    code: OperationErrorCode,
    message: &str,
) -> OperationPreview {
    match store.fail_pending(&saved.operation_id.value, code, message) {
        Ok(preview) => preview,
        Err(error) => super::flatpak::operation_error_preview(saved.operation_id.value, error),
    }
}

fn fail_running(
    store: &mut OperationStore,
    running: OperationPreview,
    error: OperationError,
) -> OperationPreview {
    let operation_id = running.operation_id.value.clone();
    let message = error.message.clone();
    finish(
        store,
        running,
        OperationState::Failed,
        OperationOutcome::Failed,
        &message,
        Some(error),
    )
    .unwrap_or_else(|error| super::flatpak::operation_error_preview(operation_id, error))
}

fn mark_uncertain(
    store: &mut OperationStore,
    running: OperationPreview,
    error: OperationError,
) -> OperationPreview {
    let operation_id = running.operation_id.value.clone();
    let message = error.message.clone();
    finish(
        store,
        running,
        OperationState::PartiallyCompleted,
        OperationOutcome::Partial,
        &message,
        Some(error),
    )
    .unwrap_or_else(|error| super::flatpak::operation_error_preview(operation_id, error))
}

fn parse_envelope(response: &SnapdResponse) -> Result<Value, OperationError> {
    serde_json::from_slice(&response.body).map_err(|error| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("snapd returned invalid JSON: {error}"),
        )
    })
}

fn api_error(http_status: u16, envelope: &Value) -> Option<OperationError> {
    let api_status = envelope
        .get("status-code")
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(http_status);
    if (200..300).contains(&http_status) && (200..300).contains(&api_status) {
        return None;
    }
    let message = envelope
        .pointer("/result/message")
        .and_then(Value::as_str)
        .filter(|message| !message.trim().is_empty())
        .unwrap_or("snapd rejected the request")
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_MESSAGE_CHARS)
        .collect::<String>();
    let (code, context) = match (http_status, api_status) {
        (401 | 403, _) | (_, 401 | 403) => (
            OperationErrorCode::AuthorizationUnavailable,
            "snapd denied authorization",
        ),
        (409, _) | (_, 409) => (
            OperationErrorCode::InvalidStateTransition,
            "snapd reports a conflicting operation",
        ),
        (404, _) | (_, 404) => (
            OperationErrorCode::InvalidTarget,
            "snapd could not find the requested target or change",
        ),
        _ => (
            OperationErrorCode::PreviewFailed,
            "snapd API request failed",
        ),
    };
    Some(operation_error(code, &format!("{context}: {message}")))
}

fn change_progress(change: &Change) -> Option<super::model::OperationProgress> {
    let active = change
        .tasks
        .iter()
        .find(|task| matches!(task.status.as_str(), "Doing" | "Do" | "Wait" | "Hold"))
        .or_else(|| change.tasks.iter().find(|task| !task.status.eq("Done")))?;
    let progress = active.progress.as_ref();
    let totals = change
        .tasks
        .iter()
        .filter_map(|task| task.progress.as_ref())
        .filter(|progress| progress.total > 0)
        .fold((0u64, 0u64), |(done, total), progress| {
            (
                done.saturating_add(progress.done),
                total.saturating_add(progress.total),
            )
        });
    let percent =
        (totals.1 > 0).then(|| ((totals.0.saturating_mul(100) / totals.1).min(100)) as u8);
    let detail = active
        .summary
        .as_deref()
        .or_else(|| progress.and_then(|progress| progress.label.as_deref()))
        .unwrap_or("snapd transaction is running");
    Some(super::model::OperationProgress {
        completed: (totals.1 > 0).then_some(totals.0),
        total: (totals.1 > 0).then_some(totals.1),
        percent,
        message: format!("Snap: {}", truncate(detail)),
    })
}

fn is_terminal_change(change: &Change) -> bool {
    change.ready
        || matches!(
            change.status.as_str(),
            "Done" | "Error" | "Abort" | "Undone"
        )
}

fn application_matches_snap(application: &InstalledApplication, snap: &SnapRecord) -> bool {
    application.source == InstallationSource::Snap
        && application.scope == InstallationScope::System
        && snap.snap_type.as_deref() == Some("app")
        && snap.status.as_deref() == Some("active")
        && !snap.apps.is_empty()
        && snap.name == application.package_name.as_deref().unwrap_or_default()
        && snap.id == application.backend_identity
        && snap.version == application.version
        && snap.revision == application.revision
        && snap.tracking_channel == application.branch
        && selected_app_exists(snap, application.application_identifier.as_deref())
        && snap.apps.iter().any(|app| {
            let expected_id = app
                .common_id
                .clone()
                .unwrap_or_else(|| format!("{}:{}", snap.name, app.name));
            application.installation_id == format!("snap:{}:{}", snap.name, app.name)
                && application.application_identifier.as_deref() == Some(expected_id.as_str())
        })
}

fn selected_app_exists(snap: &SnapRecord, application_id: Option<&str>) -> bool {
    let Some(application_id) = application_id else {
        return false;
    };
    snap.apps.iter().any(|app| {
        app.common_id.as_deref() == Some(application_id)
            || format!("{}:{}", snap.name, app.name) == application_id
    })
}

fn snap_name(operation: &OperationPreview) -> Result<&str, OperationError> {
    let Some(name) = operation.target.installation.value.strip_prefix("snap:") else {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The Snap operation identity is malformed.",
        ));
    };
    if !valid_snap_name(name) {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The Snap operation name contains invalid characters.",
        ));
    }
    Ok(name)
}

fn valid_snap_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_change_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 32 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn preview_fingerprint(operation: &OperationPreview) -> Result<String, OperationError> {
    serde_json::to_string(&(
        &operation.operation_id.value,
        &operation.operation_type,
        &operation.target.installation.value,
        &operation.target.backend_identity,
        &operation.target.application_identifier,
        &operation.target.branch,
        &operation.target.installed_version,
        &operation.target.installed_revision,
        &operation.target.proposed_version,
        &operation.target.proposed_revision,
    ))
    .map_err(|error| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("Could not bind Snap operation preview: {error}"),
        )
    })
}

fn action_request_body(action: &str) -> Result<Vec<u8>, OperationError> {
    if !matches!(action, "refresh" | "remove") {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Unsupported Snap operation action.",
        ));
    }
    serde_json::to_vec(&json!({ "action": action })).map_err(|error| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("Could not encode the Snap operation request: {error}"),
        )
    })
}

fn fingerprint_matches(operation: &OperationPreview) -> bool {
    preview_fingerprint(operation).is_ok_and(|fingerprint| {
        operation.target.preview_fingerprint.as_deref() == Some(fingerprint.as_str())
    })
}

fn success_message(operation: &OperationPreview) -> &'static str {
    match &operation.operation_type {
        OperationType::Update => {
            "snapd refreshed exactly the selected Snap and the resulting revision, version, and tracking channel were verified."
        }
        OperationType::Uninstall => {
            "snapd removed exactly the selected Snap using normal non-purge behavior. Automatic snapshot behavior depends on snapd configuration."
        }
    }
}

fn map_request_error(error: SnapRequestError) -> OperationError {
    let (code, message) = match error {
        SnapRequestError::Unavailable(message) => (OperationErrorCode::BackendUnavailable, message),
        SnapRequestError::Failed(message) => (OperationErrorCode::PreviewFailed, message),
    };
    operation_error(code, &message)
}

fn request_error_message(error: SnapRequestError) -> String {
    match error {
        SnapRequestError::Unavailable(message) | SnapRequestError::Failed(message) => message,
    }
}

fn operation_error(code: OperationErrorCode, message: &str) -> OperationError {
    OperationError {
        code,
        message: message.to_owned(),
    }
}

fn command_result(
    operation_id: String,
    state: Option<OperationState>,
    error: Option<OperationError>,
) -> super::model::OperationCommandResult {
    super::model::OperationCommandResult {
        operation_id: super::OperationId {
            value: operation_id,
        },
        state,
        error,
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

fn truncate(message: &str) -> String {
    message
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_MESSAGE_CHARS)
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum FinalState {
    Satisfied,
    Unchanged,
    Other,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operations::model::{InstallationIdentity, OperationTarget};
    use std::path::PathBuf;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::UnixListener;

    #[test]
    fn snap_and_change_ids_are_restricted_to_safe_path_components() {
        assert!(valid_snap_name("ghostty"));
        assert!(!valid_snap_name("../ghostty"));
        assert!(!valid_snap_name("ghostty/other"));
        assert!(valid_change_id("123"));
        assert!(!valid_change_id("../123"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn polls_pending_change_until_snapd_reports_success() {
        let (client, server, socket_path) = mock_change_server(vec![
            json!({
                "type": "sync",
                "status-code": 200,
                "result": {
                    "id": "42",
                    "status": "Doing",
                    "ready": false,
                    "tasks": [{
                        "status": "Doing",
                        "summary": "Refresh snap",
                        "progress": {"done": 3, "total": 5}
                    }]
                }
            }),
            json!({
                "type": "sync",
                "status-code": 200,
                "result": {"id": "42", "status": "Done", "ready": true}
            }),
        ])
        .await;
        let path = temporary_store_path();
        let mut store = OperationStore::open(&path).expect("operation store");
        let operation = running_snap_operation(&mut store, "poll-success");

        let change = monitor_change(&mut store, &operation, "42", &client)
            .await
            .expect("completed snapd change");
        assert_eq!(change.status, "Done");
        assert_eq!(
            store
                .get("poll-success")
                .expect("persisted progress")
                .progress
                .as_ref()
                .and_then(|progress| progress.percent),
            Some(60)
        );
        server.await.expect("mock snapd server");
        drop(store);
        clean_store(&path);
        std::fs::remove_file(socket_path).expect("remove mock socket");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn returns_snapd_failure_state_and_error_without_success_fallback() {
        let (client, server, socket_path) = mock_change_server(vec![json!({
            "type": "sync",
            "status-code": 200,
            "result": {
                "id": "43",
                "status": "Error",
                "ready": true,
                "err": "refresh failed"
            }
        })])
        .await;
        let path = temporary_store_path();
        let mut store = OperationStore::open(&path).expect("operation store");
        let operation = running_snap_operation(&mut store, "poll-failure");

        let change = monitor_change(&mut store, &operation, "43", &client)
            .await
            .expect("terminal snapd change");
        assert_eq!(change.status, "Error");
        assert_eq!(change.err.as_deref(), Some("refresh failed"));
        server.await.expect("mock snapd server");
        drop(store);
        clean_store(&path);
        std::fs::remove_file(socket_path).expect("remove mock socket");
    }

    #[cfg(unix)]
    async fn mock_change_server(
        responses: Vec<Value>,
    ) -> (SnapdClient, tokio::task::JoinHandle<()>, PathBuf) {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "steward-change-test-{}-{unique:x}.sock",
            std::process::id()
        ));
        let listener = UnixListener::bind(&path).expect("mock Unix socket");
        let server = tokio::spawn(async move {
            for value in responses {
                let (mut stream, _) = listener.accept().await.expect("poll request");
                let mut request = [0; 512];
                let count = stream.read(&mut request).await.expect("read poll request");
                assert!(String::from_utf8_lossy(&request[..count]).starts_with("GET /v2/changes/"));
                let body = serde_json::to_vec(&value).expect("JSON fixture");
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream
                    .write_all(headers.as_bytes())
                    .await
                    .expect("write poll headers");
                stream.write_all(&body).await.expect("write poll body");
                stream.shutdown().await.expect("close poll response");
            }
        });
        (
            SnapdClient::for_socket(path.to_string_lossy().into_owned()),
            server,
            path,
        )
    }

    fn running_snap_operation(store: &mut OperationStore, id: &str) -> OperationPreview {
        let target = OperationTarget {
            installation: InstallationIdentity {
                value: "snap:example".to_owned(),
            },
            display_name: Some("Example".to_owned()),
            source: Some(InstallationSource::Snap),
            scope: Some(InstallationScope::System),
            installation_location: None,
            application_identifier: Some("org.example.App".to_owned()),
            architecture: None,
            branch: Some("latest/stable".to_owned()),
            origin: None,
            backend_identity: Some("snap-store-id".to_owned()),
            installed_version: Some("1.0".to_owned()),
            installed_revision: Some("10".to_owned()),
            installed_commit: None,
            proposed_version: Some("2.0".to_owned()),
            proposed_revision: Some("20".to_owned()),
            proposed_commit: None,
            preview_fingerprint: None,
        };
        let mut preview = preview::empty_preview(
            super::super::OperationId {
                value: id.to_owned(),
            },
            OperationType::Update,
            target,
            AuthorizationRequirement::PolkitRequired,
        );
        preview.state = OperationState::AwaitingConfirmation;
        preview.preview_status = PreviewStatus::Incomplete;
        preview.confirmation_status = ConfirmationStatus::Pending;
        store.persist_preview(&preview).expect("save operation");
        store.confirm(id).expect("confirm operation");
        store.begin_execution(id).expect("start operation");
        store
            .set_snap_change_id(id, "42".to_owned())
            .expect("save change ID");
        store.get(id).expect("running operation")
    }

    fn temporary_store_path() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "steward-snap-operations-{}-{unique:x}",
                std::process::id()
            ))
            .join("history.sqlite3")
    }

    fn clean_store(path: &std::path::Path) {
        if let Some(directory) = path.parent() {
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    #[test]
    fn parses_change_progress_without_inventing_a_percentage() {
        let change: Change = serde_json::from_value(json!({
            "id": "17",
            "status": "Doing",
            "ready": false,
            "tasks": [{
                "status": "Doing",
                "summary": "Download snap",
                "progress": {"done": 4, "total": 10, "label": "download"}
            }]
        }))
        .expect("change response");
        let progress = change_progress(&change).expect("progress");
        assert_eq!(progress.percent, Some(40));
        assert_eq!(progress.completed, Some(4));
        assert!(progress.message.contains("Download snap"));
    }

    #[test]
    fn pending_change_without_counters_has_no_invented_percentage() {
        let change: Change = serde_json::from_value(json!({
            "status": "Doing",
            "ready": false,
            "tasks": [{"status": "Doing", "summary": "Waiting for authorization"}]
        }))
        .expect("change response");
        let progress = change_progress(&change).expect("pending task progress");
        assert_eq!(progress.percent, None);
        assert_eq!(progress.completed, None);
        assert!(progress.message.contains("Waiting for authorization"));
    }

    #[test]
    fn removal_request_body_does_not_enable_purge() {
        let body: Value =
            serde_json::from_slice(&action_request_body("remove").expect("valid remove request"))
                .expect("JSON body");
        assert!(body.get("purge").is_none());
        assert_eq!(body.get("action").and_then(Value::as_str), Some("remove"));
    }

    #[test]
    fn maps_authorization_and_conflict_responses() {
        let denied = api_error(
            403,
            &json!({
                "status-code": 403,
                "result": {"message": "authorization denied"}
            }),
        )
        .expect("authorization error");
        assert_eq!(denied.code, OperationErrorCode::AuthorizationUnavailable);

        let conflict = api_error(
            409,
            &json!({
                "status-code": 409,
                "result": {"message": "change in progress"}
            }),
        )
        .expect("conflict error");
        assert_eq!(conflict.code, OperationErrorCode::InvalidStateTransition);
    }

    #[test]
    fn snap_response_requires_change_id_for_async_acceptance() {
        let response = SnapdResponse {
            status: 202,
            body: br#"{"type":"async","status-code":202,"change":"12"}"#.to_vec(),
        };
        let envelope = parse_envelope(&response).expect("envelope");
        assert_eq!(envelope.get("change").and_then(Value::as_str), Some("12"));
        assert!(api_error(response.status, &envelope).is_none());
    }

    #[test]
    fn terminal_change_statuses_are_not_confused_with_pending_tasks() {
        for status in ["Done", "Error", "Abort"] {
            let change: Change = serde_json::from_value(json!({
                "status": status,
                "ready": true
            }))
            .expect("change response");
            assert!(is_terminal_change(&change));
        }
        let pending: Change = serde_json::from_value(json!({
            "status": "Doing",
            "ready": false,
            "tasks": [{"status": "Wait", "summary": "Waiting for snapd"}]
        }))
        .expect("pending change");
        assert!(!is_terminal_change(&pending));
        assert!(change_progress(&pending).is_some());
    }

    #[test]
    fn target_revision_changes_invalidate_approved_preview_fingerprint() {
        let target = OperationTarget {
            installation: InstallationIdentity {
                value: "snap:example".to_owned(),
            },
            display_name: Some("Example".to_owned()),
            source: Some(InstallationSource::Snap),
            scope: Some(InstallationScope::System),
            installation_location: None,
            application_identifier: Some("org.example.App".to_owned()),
            architecture: None,
            branch: Some("latest/stable".to_owned()),
            origin: None,
            backend_identity: Some("snap-store-id".to_owned()),
            installed_version: Some("1.0".to_owned()),
            installed_revision: Some("10".to_owned()),
            installed_commit: None,
            proposed_version: Some("2.0".to_owned()),
            proposed_revision: Some("20".to_owned()),
            proposed_commit: None,
            preview_fingerprint: None,
        };
        let mut operation = preview::empty_preview(
            super::super::OperationId {
                value: "test-snap-preview".to_owned(),
            },
            OperationType::Update,
            target,
            AuthorizationRequirement::PolkitRequired,
        );
        operation.target.preview_fingerprint =
            Some(preview_fingerprint(&operation).expect("fingerprint"));
        assert!(fingerprint_matches(&operation));

        operation.target.installed_revision = Some("11".to_owned());
        assert!(!fingerprint_matches(&operation));
    }

    #[test]
    fn stale_snap_revision_or_store_identity_is_rejected() {
        let application = InstalledApplication::read_only(
            "snap:example:example".to_owned(),
            "Example".to_owned(),
            InstallationSource::Snap,
            InstallationScope::System,
            crate::inventory::model::ApplicationMetadata {
                application_identifier: Some("org.example.App".to_owned()),
                package_name: Some("example".to_owned()),
                backend_identity: Some("snap-store-id".to_owned()),
                version: Some("1.0".to_owned()),
                revision: Some("10".to_owned()),
                branch: Some("latest/stable".to_owned()),
                ..Default::default()
            },
        );
        let snap: SnapRecord = serde_json::from_value(json!({
            "name": "example",
            "id": "snap-store-id",
            "type": "app",
            "status": "active",
            "version": "1.0",
            "revision": "10",
            "tracking-channel": "latest/stable",
            "apps": [{"name": "example", "common-id": "org.example.App"}]
        }))
        .expect("snap detail");
        assert!(application_matches_snap(&application, &snap));

        let mut stale = application;
        stale.revision = Some("9".to_owned());
        assert!(!application_matches_snap(&stale, &snap));
    }
}

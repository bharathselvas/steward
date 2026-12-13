use std::ffi::OsString;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::inventory::backends::command::{output, output_error, string_arguments, CommandError};
use crate::inventory::model::{
    InstallationScope, InstallationSource, InstalledApplication, InventorySnapshot,
};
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

const FLATPAK_EXECUTABLE: &str = "/usr/bin/flatpak";
const FLATPAK_QUERY_TIMEOUT: Duration = Duration::from_secs(30);
const FLATPAK_OPERATION_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_PROCESS_OUTPUT_BYTES: usize = 8 * 1024;
const MAX_PROGRESS_MESSAGE_CHARS: usize = 240;

pub(crate) async fn build_preview(
    mut operation: OperationPreview,
    application: &InstalledApplication,
    update: Option<&UpdateRecord>,
) -> OperationPreview {
    let Some(application_id) = application.application_identifier.as_deref() else {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Flatpak application ID is missing from inventory.",
            PreviewStatus::Unsupported,
        );
    };
    if !valid_application_id(application_id) {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Flatpak application ID contains invalid characters.",
            PreviewStatus::Unsupported,
        );
    }
    let (Some(architecture), Some(branch), Some(origin)) = (
        application.architecture.as_deref(),
        application.branch.as_deref(),
        application.origin.as_deref(),
    ) else {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Flatpak architecture, branch, or origin is missing; a scoped operation cannot be bound safely.",
            PreviewStatus::Unsupported,
        );
    };
    if !valid_component(architecture) || !valid_flatpak_name(branch) || !valid_flatpak_name(origin)
    {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Flatpak architecture, branch, or origin contains invalid characters.",
            PreviewStatus::Unsupported,
        );
    }
    let scope = match &application.scope {
        InstallationScope::User => InstallationScope::User,
        InstallationScope::System => InstallationScope::System,
        InstallationScope::Unknown => {
            return preview::failed_preview_from(
                operation,
                OperationErrorCode::InvalidTarget,
                "Flatpak installation scope is unknown.",
                PreviewStatus::Unsupported,
            );
        }
    };
    let expected_installation_id = format!(
        "flatpak:{}:{application_id}:{architecture}:{branch}",
        scope_name(&scope)
    );
    if application.installation_id != expected_installation_id {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "Flatpak installation identity does not match its application ID, architecture, branch, and scope.",
            PreviewStatus::Unsupported,
        );
    }

    let installed = match installed_ref(&scope, application_id, architecture, branch).await {
        Ok(installed) => installed,
        Err(error) => {
            return preview::failed_preview_from(
                operation,
                error.code,
                &error.message,
                PreviewStatus::Unsupported,
            );
        }
    };
    let expected_ref = format!("app/{application_id}/{architecture}/{branch}");
    if installed.reference != expected_ref || installed.origin != origin {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "The live Flatpak ref or origin no longer matches the selected installation.",
            PreviewStatus::Unsupported,
        );
    }

    operation.target.installed_commit = Some(installed.commit);
    operation.target.application_identifier = Some(application_id.to_owned());
    operation.target.architecture = Some(architecture.to_owned());
    operation.target.branch = Some(branch.to_owned());
    operation.target.origin = Some(origin.to_owned());
    operation.target.installed_version = application.version.clone();

    let change = match operation.operation_type {
        OperationType::Update => {
            let Some(update) = update else {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::NoActionNeeded,
                    "No update candidate exists for this Flatpak installation.",
                    PreviewStatus::Unsupported,
                );
            };
            if update.status != UpdateAvailability::Available
                || update.installation_id != application.installation_id
                || update.source != InstallationSource::Flatpak
                || update.scope != scope
                || update.application_identifier.as_deref() != Some(application_id)
                || update.architecture.as_deref() != Some(architecture)
                || update.available_origin.as_deref() != Some(origin)
            {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::InvalidTarget,
                    "The update candidate does not match the selected Flatpak installation.",
                    PreviewStatus::Unsupported,
                );
            }
            let remote_commit = match remote_commit(&scope, origin, &expected_ref).await {
                Ok(commit) => commit,
                Err(error) => {
                    return preview::failed_preview_from(
                        operation,
                        error.code,
                        &error.message,
                        PreviewStatus::Unsupported,
                    );
                }
            };
            if !valid_commit(&remote_commit) {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::PreviewFailed,
                    "Flatpak did not provide a complete candidate commit identity.",
                    PreviewStatus::Unsupported,
                );
            }
            if !candidate_commit_matches(update.available_commit.as_deref(), &remote_commit) {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::InvalidTarget,
                    "The update listing commit does not match the exact remote candidate.",
                    PreviewStatus::Unsupported,
                );
            }
            operation.target.proposed_version = update.available_version.clone();
            operation.target.proposed_commit = Some(remote_commit);
            PackageChangeKind::Update
        }
        OperationType::Uninstall => PackageChangeKind::Remove,
    };

    operation.affected_packages.push(AffectedPackage {
        package_name: application_id.to_owned(),
        architecture: Some(architecture.to_owned()),
        installed_version: application.version.clone(),
        proposed_version: operation.target.proposed_version.clone(),
        change,
        is_target: true,
    });
    operation.state = OperationState::AwaitingConfirmation;
    operation.preview_status = PreviewStatus::Incomplete;
    operation.confirmation_status = ConfirmationStatus::Pending;
    operation.dependency_effects_complete = false;
    operation.warnings.push(preview::warning(
        OperationWarningCode::IncompletePreview,
        WarningSeverity::Caution,
        "Flatpak 1.18.4 has no read-only transaction-plan option. The preview binds the exact application ref and reports the known direct change, but cannot enumerate all runtime/dependency effects or final disk usage.",
    ));
    operation.warnings.push(preview::warning(
        OperationWarningCode::DependenciesNotResolved,
        WarningSeverity::Caution,
        "Updates may deploy required runtime changes. Related refs are explicitly excluded; dependencies are not cleaned up.",
    ));
    if operation.operation_type == OperationType::Uninstall {
        operation.warnings.push(preview::warning(
            OperationWarningCode::UserDataRetention,
            WarningSeverity::Information,
            "Application data is preserved: uninstall will not use --delete-data. Related refs and unused runtimes are left installed.",
        ));
    }
    operation.target.preview_fingerprint = match preview_fingerprint(&operation) {
        Ok(fingerprint) => Some(fingerprint),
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
        Err(error) => return operation_error_preview(operation_id, error),
    };
    let saved = match store.get(&operation_id) {
        Ok(preview) => preview,
        Err(error) => return operation_error_preview(operation_id, error),
    };
    if saved.target.source != Some(InstallationSource::Flatpak) {
        return failed_saved(
            &mut store,
            saved,
            OperationErrorCode::PreviewUnsupported,
            "Steward cannot execute operations for this package source.",
        );
    }
    if saved.preview_status == PreviewStatus::Unsupported
        || saved.confirmation_status != ConfirmationStatus::Confirmed
    {
        return failed_saved(
            &mut store,
            saved,
            OperationErrorCode::InvalidStateTransition,
            "Execution requires explicit confirmation of a supported Flatpak preview.",
        );
    }
    let expected_fingerprint = match preview_fingerprint(&saved) {
        Ok(fingerprint) => fingerprint,
        Err(error) => {
            return failed_saved(&mut store, saved, error.code, &error.message);
        }
    };
    if saved.target.preview_fingerprint.as_deref() != Some(expected_fingerprint.as_str()) {
        return failed_saved(
            &mut store,
            saved,
            OperationErrorCode::InvalidTarget,
            "The stored preview identity is invalid. Create a new preview.",
        );
    }

    let inventory = crate::inventory::discover().await;
    let application = match preview::resolve_installation(
        &inventory,
        &saved.target.installation.value,
    ) {
        Ok(application) if installation_matches(&saved, application) => application.clone(),
        _ => {
            return failed_saved(
                &mut store,
                saved,
                OperationErrorCode::InvalidTarget,
                "The installed application, scope, origin, or version changed since preview. Create a new preview.",
            );
        }
    };
    if let Err(error) = validate_preview_is_current(&saved, &application, inventory).await {
        return failed_saved(&mut store, saved, error.code, &error.message);
    }

    let mut running = match store.begin_execution(&operation_id) {
        Ok(preview) => preview,
        Err(error) => return operation_error_preview(operation_id, error),
    };
    running.progress = Some(progress(
        "Flatpak transaction started. A system operation may request authorization through Polkit.",
    ));
    if let Err(error) = store.update_progress(&operation_id, running.progress.clone().unwrap()) {
        return fail_running(&mut store, running, error);
    }

    let arguments = match operation_arguments(&running) {
        Ok(arguments) => arguments,
        Err(error) => return fail_running(&mut store, running, error),
    };
    let process_result = run_transaction(&operation_id, arguments).await;
    let (status_success, process_error) = match process_result {
        Ok(result) => (result.success, result.error),
        Err(error) => (false, Some(error)),
    };

    running = match store.begin_verification(running) {
        Ok(preview) => preview,
        Err(error) => return operation_error_preview(operation_id, error),
    };
    let verification = verify_final_state(&running).await;
    let (state, outcome, message, error) = match (verification, status_success) {
        (Ok(true), true) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "Flatpak transaction completed and the installation state was verified.",
            None,
        ),
        (Ok(true), false) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "Flatpak reported a process error, but the requested final installation state was verified.",
            None,
        ),
        (Ok(false), _) => {
            let error = process_error.unwrap_or_else(|| OperationError {
                code: OperationErrorCode::PreviewFailed,
                message: "The requested final Flatpak installation state was not observed."
                    .to_owned(),
            });
            (
                OperationState::Failed,
                OperationOutcome::Failed,
                "Flatpak operation did not reach the requested final state.",
                Some(error),
            )
        }
        (Err(verification_error), _) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "Could not verify the final Flatpak state. Inspect the installation before retrying.",
            Some(verification_error),
        ),
    };
    running.state = state;
    running.completed_at_epoch_ms = super::timestamp_epoch_ms();
    running.error = error.clone();
    running.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: running.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    match store.finish(running.clone()) {
        Ok(preview) => preview,
        Err(error) => operation_error_preview(operation_id, error),
    }
}

pub(crate) async fn recover_interrupted(
    preview: OperationPreview,
) -> Result<OperationPreview, OperationError> {
    if preview.state != OperationState::Running {
        return Ok(preview);
    }
    let mut store = OperationStore::open_default()?;
    let mut operation = store.begin_verification(preview)?;
    let verification = verify_final_state(&operation).await;
    let (state, outcome, message, error) = match verification {
        Ok(true) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "Recovered after restart; the requested Flatpak state is present.",
            None,
        ),
        Ok(false) => (
            OperationState::Failed,
            OperationOutcome::Failed,
            "Steward restarted during the operation; the requested Flatpak state is not present.",
            None,
        ),
        Err(error) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "Steward restarted during the operation and could not verify the final Flatpak state.",
            Some(error),
        ),
    };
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

fn installation_matches(operation: &OperationPreview, application: &InstalledApplication) -> bool {
    operation.target.application_identifier == application.application_identifier
        && operation.target.scope.as_ref() == Some(&application.scope)
        && operation.target.architecture == application.architecture
        && operation.target.branch == application.branch
        && operation.target.origin == application.origin
        && operation.target.installed_version == application.version
}

async fn validate_preview_is_current(
    operation: &OperationPreview,
    application: &InstalledApplication,
    inventory: InventorySnapshot,
) -> Result<(), OperationError> {
    let scope = scope_from_target(operation)?;
    let app_id = required_target(&operation.target.application_identifier, "application ID")?;
    let architecture = required_target(&operation.target.architecture, "architecture")?;
    let branch = required_target(&operation.target.branch, "branch")?;
    let origin = required_target(&operation.target.origin, "origin")?;
    if !valid_application_id(app_id)
        || !valid_component(architecture)
        || !valid_flatpak_name(branch)
        || !valid_flatpak_name(origin)
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Flatpak application ID, architecture, branch, or origin is invalid.",
        ));
    }
    let installed = installed_ref(&scope, app_id, architecture, branch).await?;
    let expected_ref = format!("app/{app_id}/{architecture}/{branch}");
    if installed.reference != expected_ref
        || installed.origin != origin
        || Some(installed.commit.as_str()) != operation.target.installed_commit.as_deref()
        || !installation_matches(operation, application)
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The Flatpak installation changed since preview; operation rejected.",
        ));
    }
    if operation.operation_type == OperationType::Update {
        let update_snapshot = check_for_updates_with_inventory(inventory).await;
        let candidate = update_snapshot
            .results
            .iter()
            .find(|record| record.installation_id == operation.target.installation.value)
            .ok_or_else(|| {
                operation_error(
                    OperationErrorCode::InvalidTarget,
                    "Flatpak update candidate is no longer available.",
                )
            })?;
        if candidate.status != UpdateAvailability::Available
            || candidate.available_version != operation.target.proposed_version
            || candidate.available_origin.as_deref() != Some(origin)
        {
            return Err(operation_error(
                OperationErrorCode::InvalidTarget,
                "Flatpak update candidate changed since preview; create a new preview.",
            ));
        }
        let proposed_commit =
            required_target(&operation.target.proposed_commit, "candidate commit")?;
        if !candidate_commit_matches(candidate.available_commit.as_deref(), proposed_commit) {
            return Err(operation_error(
                OperationErrorCode::InvalidTarget,
                "The update listing commit changed since preview; create a new preview.",
            ));
        }
        let expected_ref = format!("app/{app_id}/{architecture}/{branch}");
        let current_remote_commit = remote_commit(&scope, origin, &expected_ref).await?;
        if current_remote_commit != proposed_commit {
            return Err(operation_error(
                OperationErrorCode::InvalidTarget,
                "The remote candidate commit changed since preview; create a new preview.",
            ));
        }
    }
    Ok(())
}

async fn verify_final_state(operation: &OperationPreview) -> Result<bool, OperationError> {
    let inventory = crate::inventory::discover().await;
    let app_id = required_target(&operation.target.application_identifier, "application ID")?;
    let scope = scope_from_target(operation)?;
    let found = inventory.applications.iter().find(|application| {
        application.source == InstallationSource::Flatpak
            && application.installation_id == operation.target.installation.value
            && application.scope == scope
            && application.application_identifier.as_deref() == Some(app_id)
            && application.architecture == operation.target.architecture
            && application.branch == operation.target.branch
    });
    match operation.operation_type {
        OperationType::Uninstall => Ok(found.is_none()),
        OperationType::Update => {
            let Some(application) = found else {
                return Ok(false);
            };
            let architecture = required_target(&operation.target.architecture, "architecture")?;
            let branch = required_target(&operation.target.branch, "branch")?;
            let origin = required_target(&operation.target.origin, "origin")?;
            let installed = installed_ref(&scope, app_id, architecture, branch).await?;
            Ok(installed.origin == origin
                && Some(installed.commit.as_str()) == operation.target.proposed_commit.as_deref()
                && operation
                    .target
                    .proposed_version
                    .as_ref()
                    .map_or(true, |version| {
                        application.version.as_ref() == Some(version)
                    }))
        }
    }
}

async fn installed_ref(
    scope: &InstallationScope,
    app_id: &str,
    architecture: &str,
    branch: &str,
) -> Result<InstalledRef, OperationError> {
    let scope_flag = scope_flag(scope)?;
    if !valid_application_id(app_id)
        || !valid_component(architecture)
        || !valid_flatpak_name(branch)
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Flatpak ref contains invalid command arguments.",
        ));
    }
    let arguments = string_arguments(&[
        "info",
        "--show-ref",
        "--show-commit",
        "--show-origin",
        scope_flag,
        &format!("--arch={architecture}"),
        app_id,
        branch,
    ]);
    let result = output(FLATPAK_EXECUTABLE, &arguments, FLATPAK_QUERY_TIMEOUT)
        .await
        .map_err(command_error)?;
    if !result.status.success() {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            &sanitize_process_error(&output_error(&result)),
        ));
    }
    let fields = String::from_utf8_lossy(&result.stdout)
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if fields.len() != 3 || !valid_commit(&fields[2]) {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            "Flatpak returned an unexpected installed ref, origin, or commit response.",
        ));
    }
    Ok(InstalledRef {
        reference: fields[0].clone(),
        origin: fields[1].clone(),
        commit: fields[2].clone(),
    })
}

async fn remote_commit(
    scope: &InstallationScope,
    origin: &str,
    ref_name: &str,
) -> Result<String, OperationError> {
    let scope_flag = scope_flag(scope)?;
    if !valid_flatpak_name(origin)
        || !ref_name
            .strip_prefix("app/")
            .and_then(|ref_name| ref_name.split_once('/'))
            .is_some_and(|(app_id, rest)| {
                valid_application_id(app_id)
                    && rest.split_once('/').is_some_and(|(architecture, branch)| {
                        valid_component(architecture) && valid_flatpak_name(branch)
                    })
            })
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Flatpak remote or ref contains invalid command arguments.",
        ));
    }
    let arguments =
        string_arguments(&["remote-info", "--show-commit", scope_flag, origin, ref_name]);
    let result = output(FLATPAK_EXECUTABLE, &arguments, FLATPAK_QUERY_TIMEOUT)
        .await
        .map_err(command_error)?;
    if !result.status.success() {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            &sanitize_process_error(&output_error(&result)),
        ));
    }
    let commit = String::from_utf8_lossy(&result.stdout).trim().to_owned();
    if !valid_commit(&commit) {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            "Flatpak remote metadata did not provide a complete candidate commit.",
        ));
    }
    Ok(commit)
}

fn operation_arguments(operation: &OperationPreview) -> Result<Vec<OsString>, OperationError> {
    let scope = scope_from_target(operation)?;
    let scope_flag = scope_flag(&scope)?;
    let app_id = required_target(&operation.target.application_identifier, "application ID")?;
    let architecture = required_target(&operation.target.architecture, "architecture")?;
    let branch = required_target(&operation.target.branch, "branch")?;
    if !valid_application_id(app_id)
        || !valid_component(architecture)
        || !valid_flatpak_name(branch)
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The Flatpak ref contains invalid command arguments.",
        ));
    }

    let arch_flag = format!("--arch={architecture}");
    let mut args = match operation.operation_type {
        OperationType::Update => {
            let commit = required_target(&operation.target.proposed_commit, "candidate commit")?;
            if !valid_commit(commit) {
                return Err(operation_error(
                    OperationErrorCode::InvalidTarget,
                    "The candidate commit is invalid.",
                ));
            }
            vec![
                "update".to_owned(),
                "--app".to_owned(),
                "--no-related".to_owned(),
                "--assumeyes".to_owned(),
                scope_flag.to_owned(),
                arch_flag,
                format!("--commit={commit}"),
                app_id.to_owned(),
                branch.to_owned(),
            ]
        }
        OperationType::Uninstall => vec![
            "uninstall".to_owned(),
            "--app".to_owned(),
            "--no-related".to_owned(),
            "--assumeyes".to_owned(),
            scope_flag.to_owned(),
            arch_flag,
            app_id.to_owned(),
            branch.to_owned(),
        ],
    };
    if args.iter().any(|arg| arg.is_empty()) {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Flatpak operation arguments contain an empty required value.",
        ));
    }
    Ok(args.drain(..).map(OsString::from).collect())
}

fn preview_fingerprint(operation: &OperationPreview) -> Result<String, OperationError> {
    serde_json::to_string(&(
        &operation.operation_id.value,
        &operation.operation_type,
        &operation.target.installation.value,
        &operation.target.scope,
        &operation.target.application_identifier,
        &operation.target.architecture,
        &operation.target.branch,
        &operation.target.origin,
        &operation.target.installed_version,
        &operation.target.installed_commit,
        &operation.target.proposed_version,
        &operation.target.proposed_commit,
    ))
    .map_err(|error| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("Could not bind Flatpak operation preview: {error}"),
        )
    })
}

async fn run_transaction(
    operation_id: &str,
    arguments: Vec<OsString>,
) -> Result<ProcessResult, OperationError> {
    let mut child = Command::new(FLATPAK_EXECUTABLE)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| {
            operation_error(
                OperationErrorCode::BackendUnavailable,
                &format!("Could not start Flatpak: {error}"),
            )
        })?;
    let stdout = child.stdout.take().ok_or_else(|| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            "Flatpak stdout was not captured.",
        )
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        operation_error(
            OperationErrorCode::PreviewFailed,
            "Flatpak stderr was not captured.",
        )
    })?;
    let (sender, mut receiver) = mpsc::channel::<(bool, Vec<u8>)>(16);
    let stdout_reader = tokio::spawn(read_output(stdout, sender.clone(), true));
    let stderr_reader = tokio::spawn(read_output(stderr, sender, false));
    let mut stdout_text = Vec::new();
    let mut stderr_text = Vec::new();
    let mut pending = Vec::new();
    let mut readers_closed = false;

    let wait_result = timeout(FLATPAK_OPERATION_TIMEOUT, async {
        let mut status = None;
        loop {
            if let Some(status) = status {
                if readers_closed {
                    return Ok(status);
                }
            }
            tokio::select! {
                result = child.wait(), if status.is_none() => {
                    status = Some(result.map_err(|error| {
                        operation_error(
                            OperationErrorCode::PreviewFailed,
                            &format!("Could not wait for Flatpak: {error}"),
                        )
                    })?);
                }
                event = receiver.recv(), if !readers_closed => {
                    if let Some((is_stdout, bytes)) = event {
                        let destination = if is_stdout { &mut stdout_text } else { &mut stderr_text };
                        append_bounded(destination, &bytes);
                        if !is_stdout {
                            process_progress_bytes(&bytes, &mut pending, operation_id).await?;
                        }
                    } else {
                        readers_closed = true;
                    }
                }
            }
        }
    })
    .await;

    let status = match wait_result {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            stdout_reader.abort();
            stderr_reader.abort();
            return Err(error);
        }
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            stdout_reader.abort();
            stderr_reader.abort();
            return Err(operation_error(
                OperationErrorCode::PreviewFailed,
                "Flatpak operation timed out and was terminated. Its installation state must be checked.",
            ));
        }
    };
    stdout_reader.await.map_err(|error| {
        operation_error(OperationErrorCode::PreviewFailed, &error.to_string())
    })??;
    stderr_reader.await.map_err(|error| {
        operation_error(OperationErrorCode::PreviewFailed, &error.to_string())
    })??;
    let combined = if stderr_text.is_empty() {
        stdout_text
    } else {
        stderr_text
    };
    let error = (!status.success()).then(|| {
        let message = String::from_utf8_lossy(&combined);
        operation_error(
            OperationErrorCode::PreviewFailed,
            &sanitize_process_error(&message),
        )
    });
    Ok(ProcessResult {
        success: status.success(),
        error,
    })
}

async fn read_output<R>(
    mut reader: R,
    sender: mpsc::Sender<(bool, Vec<u8>)>,
    is_stdout: bool,
) -> Result<(), OperationError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buffer = [0; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Err(error) => {
                return Err(operation_error(
                    OperationErrorCode::PreviewFailed,
                    &format!("Could not capture Flatpak output: {error}"),
                ));
            }
            Ok(count) => {
                if sender
                    .send((is_stdout, buffer[..count].to_vec()))
                    .await
                    .is_err()
                {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

async fn process_progress_bytes(
    bytes: &[u8],
    pending: &mut Vec<u8>,
    operation_id: &str,
) -> Result<(), OperationError> {
    for byte in bytes.iter().copied() {
        if matches!(byte, b'\r' | b'\n') {
            if let Some(progress) = parse_progress_line(pending) {
                let mut store = OperationStore::open_default()?;
                store.update_progress(operation_id, progress)?;
            }
            pending.clear();
        } else if pending.len() < 1024 {
            pending.push(byte);
        }
    }
    Ok(())
}

fn parse_progress_line(line: &[u8]) -> Option<super::model::OperationProgress> {
    let line = String::from_utf8_lossy(line);
    let sanitized = line
        .chars()
        .filter(|character| !character.is_control())
        .collect::<String>();
    let message = sanitized.trim();
    if message.is_empty() {
        return None;
    }
    let percent = message.find('%').and_then(|index| {
        let digits = message[..index]
            .chars()
            .rev()
            .take_while(|character| character.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>();
        digits.parse::<u8>().ok().filter(|value| *value <= 100)
    });
    Some(super::model::OperationProgress {
        completed: percent.map(u64::from),
        total: percent.map(|_| 100),
        percent,
        message: if percent.is_some() {
            format!("Flatpak transaction: {}%", percent.unwrap_or_default())
        } else {
            "Flatpak transaction is running.".to_owned()
        },
    })
}

fn append_bounded(destination: &mut Vec<u8>, bytes: &[u8]) {
    let available = MAX_PROCESS_OUTPUT_BYTES.saturating_sub(destination.len());
    destination.extend_from_slice(&bytes[..bytes.len().min(available)]);
}

fn sanitize_process_error(message: &str) -> String {
    message
        .lines()
        .last()
        .unwrap_or("Flatpak operation failed.")
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_PROGRESS_MESSAGE_CHARS)
        .collect()
}

#[cfg(test)]
fn operation_arguments_for_test(preview: &OperationPreview) -> Vec<String> {
    operation_arguments(preview)
        .expect("valid operation target")
        .into_iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect()
}

fn failed_saved(
    store: &mut OperationStore,
    mut saved: OperationPreview,
    code: OperationErrorCode,
    message: &str,
) -> OperationPreview {
    match store.fail_pending(&saved.operation_id.value, code.clone(), message) {
        Ok(failed) => failed,
        Err(error) => {
            saved.error = Some(error.clone());
            saved.result = Some(OperationResult {
                outcome: OperationOutcome::Failed,
                completed_at_epoch_ms: saved.completed_at_epoch_ms,
                message: Some(error.message.clone()),
                error: Some(error),
            });
            saved
        }
    }
}

fn fail_running(
    store: &mut OperationStore,
    mut running: OperationPreview,
    error: OperationError,
) -> OperationPreview {
    running = match store.begin_verification(running.clone()) {
        Ok(preview) => preview,
        Err(store_error) => {
            return operation_error_preview(running.operation_id.value, store_error);
        }
    };
    running.state = OperationState::Failed;
    running.completed_at_epoch_ms = super::timestamp_epoch_ms();
    running.error = Some(error.clone());
    running.result = Some(OperationResult {
        outcome: OperationOutcome::Failed,
        completed_at_epoch_ms: running.completed_at_epoch_ms,
        message: Some(error.message.clone()),
        error: Some(error),
    });
    match store.finish(running.clone()) {
        Ok(failed) => failed,
        Err(store_error) => operation_error_preview(running.operation_id.value, store_error),
    }
}

pub(crate) fn operation_error_preview(
    operation_id: String,
    error: OperationError,
) -> OperationPreview {
    OperationPreview {
        operation_id: super::OperationId {
            value: operation_id,
        },
        operation_type: OperationType::Update,
        target: super::OperationTarget {
            installation: super::InstallationIdentity {
                value: String::new(),
            },
            display_name: None,
            source: None,
            scope: None,
            installation_location: None,
            application_identifier: None,
            architecture: None,
            branch: None,
            origin: None,
            backend_identity: None,
            installed_version: None,
            installed_revision: None,
            installed_commit: None,
            proposed_version: None,
            proposed_revision: None,
            proposed_commit: None,
            preview_fingerprint: None,
        },
        state: OperationState::Failed,
        preview_status: PreviewStatus::Unsupported,
        affected_packages: Vec::new(),
        dependencies_added: Vec::new(),
        dependencies_removed: Vec::new(),
        dependency_effects_complete: false,
        disk_space_impact: None,
        warnings: Vec::new(),
        authorization_requirement: AuthorizationRequirement::Unknown,
        confirmation_status: ConfirmationStatus::NotApplicable,
        progress: None,
        result: Some(OperationResult {
            outcome: OperationOutcome::Failed,
            completed_at_epoch_ms: super::timestamp_epoch_ms(),
            message: Some(error.message.clone()),
            error: Some(error.clone()),
        }),
        error: Some(error),
        snap_change_id: None,
        packagekit_transaction_id: None,
        preview_text: None,
        started_at_epoch_ms: super::timestamp_epoch_ms(),
        completed_at_epoch_ms: super::timestamp_epoch_ms(),
    }
}

#[derive(Debug)]
struct InstalledRef {
    reference: String,
    origin: String,
    commit: String,
}

struct ProcessResult {
    success: bool,
    error: Option<OperationError>,
}

fn scope_flag(scope: &InstallationScope) -> Result<&'static str, OperationError> {
    match scope {
        InstallationScope::User => Ok("--user"),
        InstallationScope::System => Ok("--system"),
        InstallationScope::Unknown => Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Flatpak installation scope is unknown.",
        )),
    }
}

fn scope_from_target(operation: &OperationPreview) -> Result<InstallationScope, OperationError> {
    match operation.target.scope.as_ref() {
        Some(InstallationScope::User) => Ok(InstallationScope::User),
        Some(InstallationScope::System) => Ok(InstallationScope::System),
        _ => Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "Operation target has no explicit Flatpak installation scope.",
        )),
    }
}

fn scope_name(scope: &InstallationScope) -> &'static str {
    match scope {
        InstallationScope::User => "user",
        InstallationScope::System => "system",
        InstallationScope::Unknown => "unknown",
    }
}

fn required_target<'a>(value: &'a Option<String>, name: &str) -> Result<&'a str, OperationError> {
    value
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                &format!("Flatpak operation target is missing {name}."),
            )
        })
}

fn valid_application_id(value: &str) -> bool {
    let parts = value.split('.').collect::<Vec<_>>();
    parts.len() >= 2 && parts.iter().all(|part| valid_component(part))
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn valid_flatpak_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn valid_commit(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn candidate_commit_matches(candidate: Option<&str>, full_commit: &str) -> bool {
    let Some(candidate) = candidate else {
        return true;
    };
    (12..=64).contains(&candidate.len())
        && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
        && full_commit
            .get(..candidate.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(candidate))
}

fn command_error(error: CommandError) -> OperationError {
    match error {
        CommandError::Unavailable(message) => {
            operation_error(OperationErrorCode::BackendUnavailable, &message)
        }
        CommandError::Failed(message) => {
            operation_error(OperationErrorCode::PreviewFailed, &message)
        }
    }
}

fn operation_error(code: OperationErrorCode, message: &str) -> OperationError {
    OperationError {
        code,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(scope: InstallationScope) -> OperationPreview {
        let scope_label = scope_name(&scope);
        OperationPreview {
            operation_id: super::super::OperationId {
                value: "test-operation".to_owned(),
            },
            operation_type: OperationType::Update,
            target: super::super::OperationTarget {
                installation: super::super::InstallationIdentity {
                    value: format!("flatpak:{scope_label}:org.example.App:x86_64:stable"),
                },
                display_name: Some("Example".to_owned()),
                source: Some(InstallationSource::Flatpak),
                scope: Some(scope),
                installation_location: None,
                application_identifier: Some("org.example.App".to_owned()),
                architecture: Some("x86_64".to_owned()),
                branch: Some("stable".to_owned()),
                origin: Some("flathub".to_owned()),
                backend_identity: None,
                installed_version: Some("1.0".to_owned()),
                installed_revision: None,
                installed_commit: Some("a".repeat(64)),
                proposed_version: Some("2.0".to_owned()),
                proposed_revision: None,
                proposed_commit: Some("b".repeat(64)),
                preview_fingerprint: Some("test-operation".to_owned()),
            },
            state: OperationState::Approved,
            preview_status: PreviewStatus::Incomplete,
            affected_packages: Vec::new(),
            dependencies_added: Vec::new(),
            dependencies_removed: Vec::new(),
            dependency_effects_complete: false,
            disk_space_impact: None,
            warnings: Vec::new(),
            authorization_requirement: AuthorizationRequirement::NotRequired,
            confirmation_status: ConfirmationStatus::Confirmed,
            progress: None,
            result: None,
            error: None,
            snap_change_id: None,
            packagekit_transaction_id: None,
            preview_text: None,
            started_at_epoch_ms: Some(1),
            completed_at_epoch_ms: None,
        }
    }

    #[test]
    fn creates_exactly_scoped_flatpak_update_and_uninstall_arguments() {
        let user = operation_arguments_for_test(&target(InstallationScope::User));
        assert!(user.contains(&"--user".to_owned()));
        assert!(user.contains(&"--no-related".to_owned()));
        assert!(user.contains(&("--commit=".to_owned() + &"b".repeat(64))));
        assert!(!user.contains(&"--delete-data".to_owned()));
        assert!(!user.contains(&"--unused".to_owned()));

        let mut system = target(InstallationScope::System);
        system.operation_type = OperationType::Uninstall;
        let system = operation_arguments_for_test(&system);
        assert!(system.contains(&"--system".to_owned()));
        assert!(system.contains(&"org.example.App".to_owned()));
        assert!(system.contains(&"stable".to_owned()));
        assert!(!system.contains(&"--user".to_owned()));
        assert!(!system.contains(&"--delete-data".to_owned()));
    }

    #[test]
    fn rejects_invalid_app_ids_and_partial_commit_hashes() {
        assert!(valid_application_id("org.example.App"));
        assert!(!valid_application_id("--assumeyes"));
        assert!(!valid_application_id("org.example;rm"));
        assert!(valid_flatpak_name("25.08"));
        assert!(!valid_flatpak_name("--system"));
        assert!(!valid_flatpak_name("remote;unexpected"));
        assert!(valid_commit(&"a".repeat(64)));
        assert!(!valid_commit("45aa71b03b66"));
        assert!(candidate_commit_matches(
            Some("45aa71b03b66"),
            "45aa71b03b665e647ff4dfc67793aa86df5f642f32830d92eb69c2123328bf96"
        ));
        assert!(!candidate_commit_matches(Some("invalid"), &"a".repeat(64)));
    }

    #[test]
    fn parses_cli_progress_without_persisting_raw_output() {
        let progress = parse_progress_line(b"Updating org.example.App 42%").expect("progress");
        assert_eq!(progress.percent, Some(42));
        assert_eq!(progress.message, "Flatpak transaction: 42%");
    }

    #[test]
    fn update_command_target_keeps_user_and_system_installations_separate() {
        let user = target(InstallationScope::User);
        let system = target(InstallationScope::System);
        assert_ne!(
            user.target.installation.value,
            system.target.installation.value
        );
        let user_args = operation_arguments_for_test(&user);
        let system_args = operation_arguments_for_test(&system);
        assert!(user_args.contains(&"--user".to_owned()));
        assert!(!user_args.contains(&"--system".to_owned()));
        assert!(system_args.contains(&"--system".to_owned()));
        assert!(!system_args.contains(&"--user".to_owned()));
    }

    #[test]
    fn allows_versioned_flatpak_branches_in_exact_ref_arguments() {
        let mut operation = target(InstallationScope::User);
        operation.target.branch = Some("25.08".to_owned());
        assert!(operation_arguments(&operation).is_ok());
    }

    #[test]
    fn preview_fingerprint_binds_operation_scope_and_candidate() {
        let original = target(InstallationScope::User);
        let fingerprint = preview_fingerprint(&original).expect("fingerprint");

        let mut changed_scope = original.clone();
        changed_scope.target.scope = Some(InstallationScope::System);
        assert_ne!(
            preview_fingerprint(&changed_scope).expect("scope fingerprint"),
            fingerprint
        );

        let mut changed_candidate = original;
        changed_candidate.target.proposed_commit = Some("c".repeat(64));
        assert_ne!(
            preview_fingerprint(&changed_candidate).expect("candidate fingerprint"),
            fingerprint
        );
    }
}

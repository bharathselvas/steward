use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use serde::Serialize;
use tokio::time::{interval, timeout};
use zbus::{Connection, Message, Proxy};

use crate::inventory::backends::command::{output, output_error, string_arguments, CommandError};
use crate::inventory::backends::rpm::without_zero_epoch;
use crate::inventory::model::{
    InstallationScope, InstallationSource, InstalledApplication, InventorySnapshot,
};
use crate::inventory::updates::{
    check_for_updates_with_inventory, UpdateAvailability, UpdateRecord,
};

use super::model::{
    AffectedPackage, AuthorizationRequirement, ConfirmationStatus, OperationCommandResult,
    OperationError, OperationErrorCode, OperationOutcome, OperationPreview, OperationProgress,
    OperationResult, OperationState, OperationType, OperationWarningCode, PackageChangeKind,
    PreviewStatus, WarningSeverity,
};
use super::preview;
use super::progress;
use super::store::OperationStore;

const PROTECTED_DIRECTORY: &str = "/etc/dnf/protected.d";
/// Never removed as a side effect, even if DNF's own list does not name them.
const ESSENTIAL_PACKAGES: [&str; 6] = ["PackageKit", "bash", "dnf5", "glibc", "rpm", "sudo"];
const ESSENTIAL_PREFIXES: [&str; 2] = ["kernel", "systemd"];
const PACKAGEKIT_DESTINATION: &str = "org.freedesktop.PackageKit";
const PACKAGEKIT_ROOT_PATH: &str = "/org/freedesktop/PackageKit";
const PACKAGEKIT_ROOT_INTERFACE: &str = "org.freedesktop.PackageKit";
const PACKAGEKIT_TRANSACTION_INTERFACE: &str = "org.freedesktop.PackageKit.Transaction";
const PACKAGEKIT_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const RPM_QUERY_TIMEOUT: Duration = Duration::from_secs(8);
const RPM_QUERY_FORMAT: &str = "%{NAME}\t%{EVR}\t%{ARCH}\n";
const TRANSACTION_FLAG_ONLY_TRUSTED: u64 = 1 << 1;
const TRANSACTION_FLAG_SIMULATE: u64 = 1 << 2;
const PACKAGE_INFO_INSTALLED: u32 = 1;
const PACKAGE_INFO_DOWNLOADING: u32 = 10;
const PACKAGE_INFO_UPDATING: u32 = 11;
const PACKAGE_INFO_INSTALLING: u32 = 12;
const PACKAGE_INFO_REMOVING: u32 = 13;
const PACKAGE_INFO_CLEANUP: u32 = 14;
const PACKAGE_INFO_OBSOLETING: u32 = 15;
const PACKAGE_INFO_REINSTALLING: u32 = 19;

#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageId {
    name: String,
    version: String,
    architecture: String,
    data: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageKitPackage {
    info: u32,
    package_id: String,
}

#[derive(Debug)]
struct PackageKitResult {
    packages: Vec<PackageKitPackage>,
}

type AffectedPackageLists = (
    Vec<AffectedPackage>,
    Vec<AffectedPackage>,
    Vec<AffectedPackage>,
);

#[derive(Debug)]
struct PackageKitFailure {
    error: OperationError,
    transaction_may_be_active: bool,
}

#[derive(Debug, Clone, Copy)]
enum PackageKitRequest<'a> {
    GetUpdates,
    Resolve(&'a str),
    SimulateUpdate(&'a str),
    SimulateRemove(&'a [String]),
    Update(&'a str),
    Remove(&'a [String]),
}

pub(crate) async fn build_preview(
    mut operation: OperationPreview,
    application: &InstalledApplication,
    update: Option<&UpdateRecord>,
    inventory: &InventorySnapshot,
) -> OperationPreview {
    operation.authorization_requirement = AuthorizationRequirement::PolkitRequired;
    let installed = match validate_application(application) {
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

    // Packages from the same build that require this one.
    let mut add_ons = BTreeSet::new();
    let package_id = match &operation.operation_type {
        OperationType::Update => {
            let Some(update) = update else {
                return preview::failed_preview_from(
                    operation,
                    OperationErrorCode::NoActionNeeded,
                    "DNF5 did not provide an update candidate for this RPM application.",
                    PreviewStatus::Incomplete,
                );
            };
            match update_package_id(application, update).await {
                Ok(package_id) => package_id,
                Err(error) => {
                    return preview::failed_preview_from(
                        operation,
                        error.code,
                        &error.message,
                        PreviewStatus::Incomplete,
                    );
                }
            }
        }
        OperationType::Uninstall => {
            let found = match own_add_ons(&installed).await {
                Ok(found) => {
                    add_ons = found;
                    installed_package_id(&installed).await
                }
                Err(error) => Err(error),
            };
            match found {
                Ok(package_id) => package_id,
                Err(error) => {
                    let status = if error.code == OperationErrorCode::DependencyResolutionFailed {
                        PreviewStatus::Unsupported
                    } else {
                        PreviewStatus::Incomplete
                    };
                    return preview::failed_preview_from(
                        operation,
                        error.code,
                        &error.message,
                        status,
                    );
                }
            }
        }
    };
    let parsed_id = match parse_package_id(&package_id) {
        Some(package_id) => package_id,
        None => {
            return preview::failed_preview_from(
                operation,
                OperationErrorCode::PreviewFailed,
                "PackageKit returned an invalid package identity.",
                PreviewStatus::Unsupported,
            );
        }
    };
    if parsed_id.name != installed.name || parsed_id.architecture != installed.architecture {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::InvalidTarget,
            "PackageKit resolved a package that does not match the selected RPM application.",
            PreviewStatus::Unsupported,
        );
    }

    operation.target.backend_identity = Some(package_id.clone());
    operation.target.origin = Some(parsed_id.data.clone());
    if operation.operation_type == OperationType::Update {
        operation.target.proposed_version = Some(parsed_id.version.clone());
    }
    let removal_ids;
    let request = match &operation.operation_type {
        OperationType::Update => PackageKitRequest::SimulateUpdate(&package_id),
        OperationType::Uninstall => {
            removal_ids = match removal_package_ids(&package_id, &add_ons).await {
                Ok(ids) => ids,
                Err(error) => {
                    return preview::failed_preview_from(
                        operation,
                        error.code,
                        &error.message,
                        PreviewStatus::Incomplete,
                    );
                }
            };
            PackageKitRequest::SimulateRemove(&removal_ids)
        }
    };
    let simulation = match transact(request, None).await {
        Ok(result) => result,
        Err(failure) => {
            return preview::failed_preview_from(
                operation,
                failure.error.code,
                &failure.error.message,
                PreviewStatus::Incomplete,
            );
        }
    };
    let (packages, dependencies_added, dependencies_removed) = match affected_packages(
        &simulation.packages,
        &installed,
        &parsed_id,
        &operation.operation_type,
    ) {
        Ok(changes) => changes,
        Err(error) => {
            return preview::failed_preview_from(
                operation,
                error.code,
                &error.message,
                PreviewStatus::Incomplete,
            );
        }
    };
    operation.affected_packages = packages;
    operation.dependencies_added = dependencies_added;
    operation.dependencies_removed = dependencies_removed;
    operation.dependency_effects_complete = true;

    let target_plan_is_present = operation.affected_packages.iter().any(|package| {
        package.is_target
            && match &operation.operation_type {
                OperationType::Update => package.change == PackageChangeKind::Update,
                OperationType::Uninstall => package.change == PackageChangeKind::Remove,
            }
    });
    if !target_plan_is_present {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::PreviewFailed,
            &format!(
                "PackageKit simulation did not include the exact selected package in its transaction plan. Reported package actions: {}.",
                simulation
                    .packages
                    .iter()
                    .map(|package| format!("{}:{}", package.info, package.package_id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            PreviewStatus::Incomplete,
        );
    }
    let refusal = match &operation.operation_type {
        OperationType::Update => operation
            .affected_packages
            .iter()
            .any(|package| {
                package.change == PackageChangeKind::Unknown
                    || (package.change == PackageChangeKind::Remove && !package.is_target)
            })
            .then(|| {
                operation_error(
                    OperationErrorCode::DependencyResolutionFailed,
                    "The update would remove other packages or do something Steward does not recognize, so Steward will not run it.",
                )
            }),
        OperationType::Uninstall => {
            check_removal_plan(&operation.affected_packages, &add_ons)
                .await
                .err()
        }
    };
    if let Some(error) = refusal {
        return preview::failed_preview_from(
            operation,
            error.code,
            &error.message,
            PreviewStatus::Unsupported,
        );
    }

    operation.state = OperationState::AwaitingConfirmation;
    operation.preview_status = PreviewStatus::Complete;
    operation.confirmation_status = ConfirmationStatus::Pending;
    operation.warnings.push(preview::warning(
        OperationWarningCode::MetadataMayBeStale,
        WarningSeverity::Caution,
        "The transaction uses current DNF5/PackageKit metadata; Steward does not refresh repository metadata during preview.",
    ));
    operation.warnings.push(preview::warning(
        OperationWarningCode::IncompletePreview,
        WarningSeverity::Information,
        "PackageKit reports the package transaction plan, but does not provide a complete disk-space estimate or the effects of RPM scriptlets.",
    ));
    if operation.operation_type == OperationType::Uninstall {
        operation.warnings.push(preview::warning(
            OperationWarningCode::UserDataRetention,
            WarningSeverity::Caution,
            "Steward does not delete your personal files. RPM may remove package-owned files or configuration and execute package scriptlets.",
        ));
    }
    if operation.operation_type == OperationType::Uninstall {
        let applications = other_applications(&operation.affected_packages, inventory);
        if !applications.is_empty() {
            operation.warnings.push(preview::warning(
                OperationWarningCode::AlsoRemovesApplications,
                WarningSeverity::Critical,
                &applications.join(", "),
            ));
        }
    }
    if !add_ons.is_empty() {
        let names = add_ons
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        operation.warnings.push(preview::warning(
            OperationWarningCode::SharedFileRisk,
            WarningSeverity::Caution,
            &format!("This also removes the application's own add-ons: {names}."),
        ));
    }
    let sibling_applications = related_applications(inventory, application);
    if !sibling_applications.is_empty() {
        let action = match &operation.operation_type {
            OperationType::Update => "Updating",
            OperationType::Uninstall => "Uninstalling",
        };
        operation.warnings.push(preview::warning(
            OperationWarningCode::SharedFileRisk,
            WarningSeverity::Caution,
            &format!(
                "{action} this RPM package also affects other visible applications supplied by the same package: {}.",
                sibling_applications.join(", ")
            ),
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
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let saved = match store.get(&operation_id) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    if saved.target.source != Some(InstallationSource::Rpm)
        || saved.preview_status != PreviewStatus::Complete
        || saved.confirmation_status != ConfirmationStatus::Confirmed
    {
        return fail_saved(
            &mut store,
            saved,
            OperationErrorCode::InvalidStateTransition,
            "Execution requires explicit confirmation of a complete RPM transaction preview.",
        );
    }
    let expected_fingerprint = match preview_fingerprint(&saved) {
        Ok(fingerprint) => fingerprint,
        Err(error) => return fail_saved(&mut store, saved, error.code, &error.message),
    };
    if saved.target.preview_fingerprint.as_deref() != Some(expected_fingerprint.as_str()) {
        return fail_saved(
            &mut store,
            saved,
            OperationErrorCode::InvalidTarget,
            "The stored RPM preview identity is invalid. Create a new preview.",
        );
    }

    let inventory = crate::inventory::discover().await;
    let application = match preview::resolve_installation(
        &inventory,
        &saved.target.installation.value,
    ) {
        Ok(application) if installation_matches(&saved, application) => application.clone(),
        _ => {
            return fail_saved(
                &mut store,
                saved,
                OperationErrorCode::InvalidTarget,
                "The installed RPM package, architecture, or version changed since preview. Create a new preview.",
            );
        }
    };
    let (revalidated_plan, removal_ids) =
        match revalidate_preview(&saved, &application, inventory).await {
            Ok(revalidated) => revalidated,
            Err(error) => return fail_saved(&mut store, saved, error.code, &error.message),
        };
    if revalidated_plan != saved.affected_packages {
        return fail_saved(
            &mut store,
            saved,
            OperationErrorCode::InvalidTarget,
            "The DNF5 transaction plan changed since preview; create a new preview.",
        );
    }

    let mut running = match store.begin_execution(&operation_id) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    running.progress = Some(progress(
        "Waiting for the DNF5 transaction and any required Polkit authorization.",
    ));
    if let Err(error) = store.update_progress(&operation_id, running.progress.clone().unwrap()) {
        return fail_running(&mut store, running, error);
    }
    let package_id = match running.target.backend_identity.clone() {
        Some(package_id) => package_id,
        None => {
            return fail_running(
                &mut store,
                running,
                operation_error(
                    OperationErrorCode::InvalidTarget,
                    "The confirmed PackageKit package ID is missing.",
                ),
            );
        }
    };
    let request = match &running.operation_type {
        OperationType::Update => PackageKitRequest::Update(&package_id),
        OperationType::Uninstall => PackageKitRequest::Remove(&removal_ids),
    };
    let execution = transact(request, Some((&operation_id, &mut store))).await;
    running = match store.begin_verification(running) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let verification = verify_final_state(&running).await;
    let active = if execution.is_err() {
        transaction_is_active(running.packagekit_transaction_id.as_deref()).await
    } else {
        Ok(false)
    };
    let (state, outcome, message, error) = match (execution, verification, active) {
        (Ok(_), Ok(true), Ok(false)) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "The DNF5 transaction completed and the selected RPM package state was verified.",
            None,
        ),
        (Ok(_), Ok(false), Ok(false)) => (
            OperationState::Failed,
            OperationOutcome::Failed,
            "PackageKit finished, but the selected RPM package did not reach the requested version or removal state.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                "The requested RPM package state was not observed after the transaction.",
            )),
        ),
        (Err(failure), Ok(false), Ok(false))
            if failure.error.code == OperationErrorCode::TransactionCancelled =>
        (
            OperationState::Cancelled,
            OperationOutcome::Cancelled,
            "PackageKit cancelled the transaction. This is not a rollback; Steward verified the resulting RPM state.",
            Some(failure.error),
        ),
        (Err(failure), Ok(false), Ok(false)) if !failure.transaction_may_be_active => (
            OperationState::Failed,
            OperationOutcome::Failed,
            "The DNF5 transaction failed and the requested RPM package state was not reached.",
            Some(failure.error),
        ),
        (Err(failure), _, _) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "PackageKit did not provide a verified terminal result. The transaction may still be active; inspect RPM state before retrying.",
            Some(failure.error),
        ),
        (Ok(_), Err(error), _) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The DNF5 transaction finished, but Steward could not verify the installed RPM state.",
            Some(error),
        ),
        (Ok(_), Ok(false), Err(error)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The transaction ended without the requested RPM state, and Steward could not confirm whether PackageKit is still active.",
            Some(error),
        ),
        (Ok(_), Ok(true), Err(error)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The requested RPM state is present, but PackageKit transaction activity could not be verified.",
            Some(error),
        ),
        (Ok(_), Ok(true), Ok(true)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The requested RPM state is present, but PackageKit still reports an active transaction.",
            Some(operation_error(
                OperationErrorCode::BackendUnavailable,
                "The PackageKit transaction is still active.",
            )),
        ),
        (Ok(_), Ok(false), Ok(true)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "PackageKit still reports an active transaction without the requested RPM state.",
            Some(operation_error(
                OperationErrorCode::BackendUnavailable,
                "The PackageKit transaction is still active.",
            )),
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
        Ok(operation) => operation,
        Err(error) => super::flatpak::operation_error_preview(operation_id, error),
    }
}

pub(crate) async fn cancel(operation_id: String) -> super::model::OperationCommandResult {
    let operation = match OperationStore::open_default().and_then(|store| store.get(&operation_id))
    {
        Ok(operation) => operation,
        Err(error) => {
            return super::model::OperationCommandResult {
                operation_id: super::model::OperationId {
                    value: operation_id,
                },
                state: None,
                error: Some(error),
            };
        }
    };
    let transaction_id = operation.packagekit_transaction_id.clone();
    let result = async {
        let transaction_id = transaction_id.as_deref().ok_or_else(|| {
            operation_error(
                OperationErrorCode::CancellationUnsupported,
                "PackageKit has not provided a transaction ID; cancellation cannot be requested safely.",
            )
        })?;
        let connection = Connection::system()
            .await
            .map_err(|error| map_dbus_error(error.to_string()))?;
        let proxy = transaction_proxy(&connection, transaction_id)
            .await
            .map_err(|error| map_dbus_error(error.to_string()))?;
        let allow_cancel = proxy
            .get_property::<bool>("AllowCancel")
            .await
            .map_err(|error| map_dbus_error(error.to_string()))?;
        if !allow_cancel {
            return Err(operation_error(
                OperationErrorCode::CancellationUnsupported,
                "PackageKit reports that this transaction can no longer be cancelled.",
            ));
        }
        proxy
            .call::<_, _, ()>("Cancel", &())
            .await
            .map_err(|error| map_dbus_error(error.to_string()))
    }
    .await;
    match result {
        Ok(()) => OperationCommandResult {
            operation_id: operation.operation_id,
            state: Some(operation.state),
            error: None,
        },
        Err(error) => OperationCommandResult {
            operation_id: operation.operation_id,
            state: Some(operation.state),
            error: Some(error),
        },
    }
}

pub(crate) async fn recover_interrupted(
    operation: OperationPreview,
) -> Result<OperationPreview, OperationError> {
    if !matches!(
        operation.state,
        OperationState::Running | OperationState::PartiallyCompleted
    ) {
        return Ok(operation);
    }
    let mut store = OperationStore::open_default()?;
    let mut running = store.resume_for_reconciliation(&operation.operation_id.value)?;
    let active = transaction_is_active(running.packagekit_transaction_id.as_deref()).await;
    let (state, outcome, message, error) = match active {
        Ok(true) => {
            let result = monitor_existing_transaction(
                &running.operation_id.value,
                running
                    .packagekit_transaction_id
                    .as_deref()
                    .unwrap_or_default(),
                &mut store,
            )
            .await;
            match result {
                Ok(_) => match verify_final_state(&running).await {
                    Ok(true) => (
                        OperationState::Completed,
                        OperationOutcome::Succeeded,
                        "Recovered after restart; the DNF5 transaction finished and the requested RPM state is present.",
                        None,
                    ),
                    Ok(false) => (
                        OperationState::Failed,
                        OperationOutcome::Failed,
                        "The PackageKit transaction finished after restart, but the requested RPM state is not present.",
                        None,
                    ),
                    Err(error) => (
                        OperationState::PartiallyCompleted,
                        OperationOutcome::Partial,
                        "The PackageKit transaction finished after restart, but Steward could not verify RPM state.",
                        Some(error),
                    ),
                },
                Err(error) => (
                    OperationState::PartiallyCompleted,
                    OperationOutcome::Partial,
                    "Steward reattached to the PackageKit transaction but could not observe a terminal result.",
                    Some(error),
                ),
            }
        }
        Ok(false) => match verify_final_state(&running).await {
            Ok(true) => (
                OperationState::Completed,
                OperationOutcome::Succeeded,
                "Recovered after restart; the requested RPM package state is present.",
                None,
            ),
            Ok(false) => (
                OperationState::Failed,
                OperationOutcome::Failed,
                "Steward restarted during the transaction; the requested RPM state is not present.",
                None,
            ),
            Err(error) => (
                OperationState::PartiallyCompleted,
                OperationOutcome::Partial,
                "Steward restarted during the transaction and could not verify RPM state.",
                Some(error),
            ),
        },
        Err(error) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "PackageKit's transaction state is unavailable; the operation remains unresolved.",
            Some(error),
        ),
    };
    running = store.begin_verification(running)?;
    running.state = state;
    running.completed_at_epoch_ms = super::timestamp_epoch_ms();
    running.error = error.clone();
    running.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: running.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    store.finish(running)
}

fn validate_application(
    application: &InstalledApplication,
) -> Result<InstalledPackage, OperationError> {
    if application.source != InstallationSource::Rpm
        || application.scope != InstallationScope::System
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "RPM operations require a system-scoped RPM application.",
        ));
    }
    let (Some(name), Some(version), Some(architecture)) = (
        application.package_name.as_deref(),
        application.version.as_deref(),
        application.architecture.as_deref(),
    ) else {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The RPM application is missing its package name, installed version, or architecture.",
        ));
    };
    if !preview::valid_rpm_component(name)
        || !preview::valid_rpm_component(architecture)
        || version.is_empty()
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "RPM inventory metadata contains an invalid package identity.",
        ));
    }
    Ok(InstalledPackage {
        name: name.to_owned(),
        version: version.to_owned(),
        architecture: architecture.to_owned(),
    })
}

fn installation_matches(operation: &OperationPreview, application: &InstalledApplication) -> bool {
    application.source == InstallationSource::Rpm
        && application.scope == InstallationScope::System
        && operation.target.installation.value == application.installation_id
        && operation.target.application_identifier == application.application_identifier
        && operation.target.architecture == application.architecture
        && operation.target.installed_version == application.version
        && operation
            .target
            .backend_identity
            .as_deref()
            .is_some_and(|identity| {
                parse_package_id(identity).is_some_and(|package_id| {
                    package_id.name == application.package_name.as_deref().unwrap_or_default()
                        && package_id.architecture
                            == application.architecture.as_deref().unwrap_or_default()
                })
            })
}

fn related_applications(
    inventory: &InventorySnapshot,
    target: &InstalledApplication,
) -> Vec<String> {
    let Some(package_name) = target.package_name.as_deref() else {
        return Vec::new();
    };
    let mut names = inventory
        .applications
        .iter()
        .filter(|application| {
            application.source == InstallationSource::Rpm
                && application.scope == InstallationScope::System
                && application.installation_id != target.installation_id
                && application.package_name.as_deref() == Some(package_name)
                && application.architecture == target.architecture
        })
        .map(|application| application.display_name.clone())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

async fn update_package_id(
    application: &InstalledApplication,
    update: &UpdateRecord,
) -> Result<String, OperationError> {
    let installed = validate_application(application)?;
    if update.status != UpdateAvailability::Available
        || update.installation_id != application.installation_id
        || update.source != InstallationSource::Rpm
        || update.scope != InstallationScope::System
        || update.package_name.as_deref() != Some(installed.name.as_str())
        || update.architecture.as_deref() != Some(installed.architecture.as_str())
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The DNF5 update candidate does not match the selected RPM package and architecture.",
        ));
    }
    let (Some(expected_version), Some(expected_origin)) = (
        update.available_version.as_deref(),
        update.available_origin.as_deref(),
    ) else {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            "DNF5 did not provide the candidate version and repository required to bind this update.",
        ));
    };
    let result = transact(PackageKitRequest::GetUpdates, None)
        .await
        .map_err(|failure| failure.error)?;
    matching_update_id(
        &result.packages,
        &installed.name,
        &installed.architecture,
        expected_version,
        expected_origin,
    )
}

fn matching_update_id(
    packages: &[PackageKitPackage],
    name: &str,
    architecture: &str,
    version: &str,
    repository: &str,
) -> Result<String, OperationError> {
    let mut candidates = packages
        .iter()
        .filter_map(|package| parse_package_id(&package.package_id))
        .filter(|package| {
            package.name == name
                && package.architecture == architecture
                && without_zero_epoch(&package.version) == without_zero_epoch(version)
                && package.data == repository
        })
        .map(|package| package_id_string(&package))
        .collect::<Vec<_>>();
    candidates.sort();
    candidates.dedup();
    if candidates.len() != 1 {
        let packagekit_candidates = packages
            .iter()
            .filter_map(|package| parse_package_id(&package.package_id))
            .filter(|package| package.name == name && package.architecture == architecture)
            .map(|package| package_id_string(&package))
            .collect::<Vec<_>>();
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            &format!(
                "PackageKit returned {} candidate(s) for {name}.{architecture}, which did not uniquely match DNF5 version {version} from repository {repository}: {}. No RPM operation was started.",
                packagekit_candidates.len(),
                packagekit_candidates.join(", ")
            ),
        ));
    }
    Ok(candidates.remove(0))
}

async fn installed_package_id(installed: &InstalledPackage) -> Result<String, OperationError> {
    let result = transact(PackageKitRequest::Resolve(&installed.name), None)
        .await
        .map_err(|failure| failure.error)?;
    let mut matches = result
        .packages
        .iter()
        .filter(|package| package.info == PACKAGE_INFO_INSTALLED)
        .filter_map(|package| parse_package_id(&package.package_id))
        .filter(|package| {
            package.name == installed.name
                && without_zero_epoch(&package.version) == installed.version
                && package.architecture == installed.architecture
        })
        .map(|package| package_id_string(&package))
        .collect::<Vec<_>>();
    matches.sort();
    matches.dedup();
    if matches.len() != 1 {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            &format!(
                "PackageKit did not resolve exactly one installed package matching {}-{}.{} from the RPM inventory.",
                installed.name, installed.version, installed.architecture
            ),
        ));
    }
    Ok(matches.remove(0))
}

async fn revalidate_preview(
    operation: &OperationPreview,
    application: &InstalledApplication,
    inventory: InventorySnapshot,
) -> Result<(Vec<AffectedPackage>, Vec<String>), OperationError> {
    let installed = validate_application(application)?;
    let live_installed = query_installed_package(&installed.name, &installed.architecture).await?;
    if live_installed.as_ref() != Some(&installed)
        || operation.target.installed_version.as_deref() != Some(installed.version.as_str())
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The installed RPM version changed since preview; create a new preview.",
        ));
    }

    let package_id = match &operation.operation_type {
        OperationType::Update => {
            let snapshot = check_for_updates_with_inventory(inventory.clone()).await;
            let update = snapshot
                .results
                .iter()
                .find(|update| update.installation_id == application.installation_id)
                .ok_or_else(|| {
                    operation_error(
                        OperationErrorCode::InvalidTarget,
                        "DNF5 no longer reports an update for this RPM installation.",
                    )
                })?;
            if update.available_version != operation.target.proposed_version
                || update.available_origin != operation.target.origin
            {
                return Err(operation_error(
                    OperationErrorCode::InvalidTarget,
                    "The DNF5 candidate version or repository changed since preview.",
                ));
            }
            update_package_id(application, update).await?
        }
        OperationType::Uninstall => {
            let current = installed_package_id(&installed).await?;
            if Some(current.as_str()) != operation.target.backend_identity.as_deref() {
                return Err(operation_error(
                    OperationErrorCode::InvalidTarget,
                    "The PackageKit identity of the installed RPM changed since preview.",
                ));
            }
            current
        }
    };
    if Some(package_id.as_str()) != operation.target.backend_identity.as_deref() {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The exact PackageKit package ID changed since preview.",
        ));
    }
    let add_ons = match &operation.operation_type {
        OperationType::Update => BTreeSet::new(),
        OperationType::Uninstall => own_add_ons(&installed).await?,
    };
    let removal_ids = match &operation.operation_type {
        OperationType::Update => Vec::new(),
        OperationType::Uninstall => removal_package_ids(&package_id, &add_ons).await?,
    };
    let request = match &operation.operation_type {
        OperationType::Update => PackageKitRequest::SimulateUpdate(&package_id),
        OperationType::Uninstall => PackageKitRequest::SimulateRemove(&removal_ids),
    };
    let result = transact(request, None)
        .await
        .map_err(|failure| failure.error)?;
    let parsed = parse_package_id(&package_id).ok_or_else(|| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            "The stored PackageKit package ID is invalid.",
        )
    })?;
    let (plan, _, _) = affected_packages(
        &result.packages,
        &installed,
        &parsed,
        &operation.operation_type,
    )?;
    if operation.operation_type == OperationType::Uninstall {
        check_removal_plan(&plan, &add_ons).await?;
    }
    Ok((plan, removal_ids))
}

/// Decides whether an RPM removal plan is safe to offer.
///
/// A plan may take along the application's own add-ons and dependencies that
/// become unused (PackageKit's DNF backend removes those even when autoremove
/// is not requested). RPM must agree that nothing outside the plan needs any of
/// it, and no extra may be protected. Other visible applications in the plan are
/// allowed, but are named separately so the user can agree to them.
async fn check_removal_plan(
    plan: &[AffectedPackage],
    add_ons: &BTreeSet<(String, String)>,
) -> Result<(), OperationError> {
    let has_extras = plan.iter().any(|package| !package.is_target);
    let is_application = |package: &&AffectedPackage| {
        package.is_target
            || add_ons.contains(&(
                package.package_name.clone(),
                package.architecture.clone().unwrap_or_default(),
            ))
    };
    let (application_erasable, whole_set_erasable) = if has_extras {
        (
            rpm_erase_test(plan.iter().filter(is_application)).await?,
            rpm_erase_test(plan.iter()).await?,
        )
    } else {
        (true, true)
    };
    match removal_plan_refusal(
        plan,
        &protected_packages(Path::new(PROTECTED_DIRECTORY)),
        application_erasable,
        whole_set_erasable,
    ) {
        Some(reason) => Err(operation_error(
            OperationErrorCode::DependencyResolutionFailed,
            &reason,
        )),
        None => Ok(()),
    }
}

/// Visible applications, other than the selected package's own, that the plan
/// would remove.
fn other_applications(plan: &[AffectedPackage], inventory: &InventorySnapshot) -> Vec<String> {
    let mut names = plan
        .iter()
        .filter(|package| !package.is_target && package.change == PackageChangeKind::Remove)
        .flat_map(|package| {
            inventory.applications.iter().filter(|application| {
                application.source == InstallationSource::Rpm
                    && application.package_name.as_deref() == Some(&package.package_name)
            })
        })
        .map(|application| application.display_name.clone())
        .collect::<Vec<_>>();
    names.sort();
    names.dedup();
    names
}

/// Why a removal plan must be refused, or `None` if it may be confirmed.
fn removal_plan_refusal(
    plan: &[AffectedPackage],
    protected: &BTreeSet<String>,
    application_erasable: bool,
    whole_set_erasable: bool,
) -> Option<String> {
    if let Some(package) = plan
        .iter()
        .find(|package| package.change != PackageChangeKind::Remove)
    {
        return Some(format!(
            "The plan would do more than remove packages ({}), so Steward will not run it.",
            package.package_name
        ));
    }
    for extra in plan.iter().filter(|package| !package.is_target) {
        let name = extra.package_name.as_str();
        if protected.contains(name)
            || ESSENTIAL_PACKAGES.contains(&name)
            || ESSENTIAL_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            return Some(format!(
                "It would also remove {name}, a protected system package."
            ));
        }
    }
    if !application_erasable {
        return Some(
            "Other installed packages require this one, so removing it would remove them too."
                .to_owned(),
        );
    }
    if !whole_set_erasable {
        return Some(
            "Some packages in the removal plan are still needed by other installed packages."
                .to_owned(),
        );
    }
    None
}

/// Arguments for a dry run. `--test` means RPM checks dependencies only.
fn rpm_erase_test_arguments<'a>(
    packages: impl Iterator<Item = &'a AffectedPackage>,
) -> Result<Vec<OsString>, OperationError> {
    let mut arguments = string_arguments(&["-e", "--test", "--"]);
    for package in packages {
        let architecture = package.architecture.as_deref().unwrap_or_default();
        if !preview::valid_rpm_component(&package.package_name)
            || !preview::valid_rpm_component(architecture)
        {
            return Err(operation_error(
                OperationErrorCode::InvalidTarget,
                "RPM package name or architecture contains invalid characters.",
            ));
        }
        arguments.push(format!("{}.{architecture}", package.package_name).into());
    }
    Ok(arguments)
}

/// Whether RPM could erase exactly these packages without breaking others.
async fn rpm_erase_test<'a>(
    packages: impl Iterator<Item = &'a AffectedPackage>,
) -> Result<bool, OperationError> {
    let arguments = rpm_erase_test_arguments(packages)?;
    match output("rpm", &arguments, RPM_QUERY_TIMEOUT).await {
        Ok(result) => Ok(result.status.success()),
        Err(CommandError::Unavailable(message)) => Err(operation_error(
            OperationErrorCode::BackendUnavailable,
            &message,
        )),
        Err(CommandError::Failed(message)) => {
            Err(operation_error(OperationErrorCode::PreviewFailed, &message))
        }
    }
}

/// PackageKit IDs for the application and each of its add-ons. Naming them all
/// means PackageKit is never allowed to pick dependent packages itself.
async fn removal_package_ids(
    target_id: &str,
    add_ons: &BTreeSet<(String, String)>,
) -> Result<Vec<String>, OperationError> {
    let mut ids = vec![target_id.to_owned()];
    for (name, architecture) in add_ons {
        let installed = query_installed_package(name, architecture)
            .await?
            .ok_or_else(|| {
                operation_error(
                    OperationErrorCode::InvalidTarget,
                    &format!("The add-on {name} is no longer installed; create a new preview."),
                )
            })?;
        ids.push(installed_package_id(&installed).await?);
    }
    Ok(ids)
}

/// How many times dependents of dependents are followed.
const ADD_ON_ROUNDS: usize = 8;

/// The packages that require `installed`, directly or through each other, when
/// every one of them was built from the same source package. Those are the
/// application's own add-ons. Anything else that requires it is other software,
/// and the removal is refused.
async fn own_add_ons(
    installed: &InstalledPackage,
) -> Result<BTreeSet<(String, String)>, OperationError> {
    let target = (installed.name.clone(), installed.architecture.clone());
    let mut set = BTreeSet::from([target.clone()]);
    let target_source = source_packages(&set).await?;
    for _ in 0..ADD_ON_ROUNDS {
        let found = missing_from_erase(&set).await?;
        if found.is_empty() {
            set.remove(&target);
            return Ok(set);
        }
        let sources = source_packages(&found).await?;
        let others = foreign_packages(&sources, &target_source);
        if !others.is_empty() {
            return Err(operation_error(
                OperationErrorCode::DependencyResolutionFailed,
                &required_by_message(&others),
            ));
        }
        set.extend(found);
    }
    Err(operation_error(
        OperationErrorCode::DependencyResolutionFailed,
        "Too many packages depend on this one for Steward to remove it safely.",
    ))
}

/// Names whose source package differs from the application's.
fn foreign_packages(found: &[(String, String)], target: &[(String, String)]) -> Vec<String> {
    found
        .iter()
        .filter(|(_, source)| !target.iter().any(|(_, own)| own == source))
        .map(|(name, _)| name.clone())
        .collect()
}

fn erase_specs(set: &BTreeSet<(String, String)>) -> Result<Vec<String>, OperationError> {
    set.iter()
        .map(|(name, architecture)| {
            if preview::valid_rpm_component(name) && preview::valid_rpm_component(architecture) {
                Ok(format!("{name}.{architecture}"))
            } else {
                Err(operation_error(
                    OperationErrorCode::InvalidTarget,
                    "RPM package name or architecture contains invalid characters.",
                ))
            }
        })
        .collect()
}

async fn run_rpm(arguments: &[OsString]) -> Result<std::process::Output, OperationError> {
    output("rpm", arguments, RPM_QUERY_TIMEOUT)
        .await
        .map_err(|error| match error {
            CommandError::Unavailable(message) => {
                operation_error(OperationErrorCode::BackendUnavailable, &message)
            }
            CommandError::Failed(message) => {
                operation_error(OperationErrorCode::PreviewFailed, &message)
            }
        })
}

/// `(name, source package)` for each installed package in `set`.
async fn source_packages(
    set: &BTreeSet<(String, String)>,
) -> Result<Vec<(String, String)>, OperationError> {
    let mut arguments = string_arguments(&["-q", "--qf", "%{NAME}\\t%{SOURCERPM}\\n", "--"]);
    arguments.extend(erase_specs(set)?.into_iter().map(OsString::from));
    let result = run_rpm(&arguments).await?;
    if !result.status.success() {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            &format!(
                "RPM could not read package origins: {}",
                output_error(&result)
            ),
        ));
    }
    Ok(String::from_utf8_lossy(&result.stdout)
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, source)| (name.to_owned(), source.to_owned()))
        .collect())
}

/// Installed packages outside `set` that would break if `set` were erased.
async fn missing_from_erase(
    set: &BTreeSet<(String, String)>,
) -> Result<BTreeSet<(String, String)>, OperationError> {
    let mut arguments = string_arguments(&["-e", "--test", "--"]);
    arguments.extend(erase_specs(set)?.into_iter().map(OsString::from));
    let result = run_rpm(&arguments).await?;
    if result.status.success() {
        return Ok(BTreeSet::new());
    }
    let dependents = parse_dependents(&String::from_utf8_lossy(&result.stderr));
    if dependents.is_subset(set) {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            &format!(
                "RPM could not check whether this package can be removed: {}",
                output_error(&result)
            ),
        ));
    }
    Ok(dependents)
}

/// Name and architecture from RPM's "<capability> is needed by (installed)
/// name-version-release.arch" lines.
fn parse_dependents(stderr: &str) -> BTreeSet<(String, String)> {
    stderr
        .lines()
        .filter_map(|line| line.split_once(" is needed by (installed) "))
        .filter_map(|(_, package)| {
            // The name may itself contain dashes, so split from the right.
            let mut parts = package.trim().rsplitn(3, '-');
            let release_and_architecture = parts.next()?;
            let _version = parts.next()?;
            let name = parts.next()?;
            let (_release, architecture) = release_and_architecture.rsplit_once('.')?;
            Some((name.to_owned(), architecture.to_owned()))
        })
        .collect()
}

fn required_by_message(dependents: &[String]) -> String {
    const SHOWN: usize = 4;
    let mut list = dependents
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if dependents.len() > SHOWN {
        list.push_str(&format!(" and {} more", dependents.len() - SHOWN));
    }
    format!(
        "Required by: {list}. Removing this would remove that software too, so Steward will not do it."
    )
}

/// Package names listed in DNF's `protected.d` files.
fn protected_packages(directory: &Path) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "conf"))
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .flat_map(|contents| {
            contents
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

async fn verify_final_state(operation: &OperationPreview) -> Result<bool, OperationError> {
    let package_id = operation
        .target
        .backend_identity
        .as_deref()
        .and_then(parse_package_id)
        .ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                "The saved RPM package identity cannot be verified.",
            )
        })?;
    match &operation.operation_type {
        OperationType::Uninstall => Ok(query_installed_package(
            &package_id.name,
            &package_id.architecture,
        )
        .await?
        .is_none()),
        OperationType::Update => {
            let expected_version =
                operation
                    .target
                    .proposed_version
                    .as_deref()
                    .ok_or_else(|| {
                        operation_error(
                            OperationErrorCode::InvalidTarget,
                            "The saved RPM update candidate version is missing.",
                        )
                    })?;
            let installed =
                query_installed_package(&package_id.name, &package_id.architecture).await?;
            Ok(installed.is_some_and(|installed| {
                installed.version == expected_version
                    && installed.name == package_id.name
                    && installed.architecture == package_id.architecture
            }))
        }
    }
}

async fn query_installed_package(
    name: &str,
    architecture: &str,
) -> Result<Option<InstalledPackage>, OperationError> {
    if !preview::valid_rpm_component(name) || !preview::valid_rpm_component(architecture) {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "RPM package name or architecture contains invalid characters.",
        ));
    }
    let spec = format!("{name}.{architecture}");
    let arguments = string_arguments(&["-q", "--qf", RPM_QUERY_FORMAT, "--", &spec]);
    let result =
        output("rpm", &arguments, RPM_QUERY_TIMEOUT)
            .await
            .map_err(|error| match error {
                CommandError::Unavailable(message) => {
                    operation_error(OperationErrorCode::BackendUnavailable, &message)
                }
                CommandError::Failed(message) => {
                    operation_error(OperationErrorCode::PreviewFailed, &message)
                }
            })?;
    if !result.status.success() {
        let message = output_error(&result);
        if message.to_ascii_lowercase().contains("is not installed")
            || message.to_ascii_lowercase().contains("not installed")
        {
            return Ok(None);
        }
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("RPM could not verify package state: {message}"),
        ));
    }
    let output = String::from_utf8_lossy(&result.stdout);
    let fields = output.trim_end().split('\t').collect::<Vec<_>>();
    if fields.len() != 3 || fields.iter().any(|field| field.is_empty()) {
        return Err(operation_error(
            OperationErrorCode::PreviewFailed,
            "RPM returned malformed installed package metadata.",
        ));
    }
    Ok(Some(InstalledPackage {
        name: fields[0].to_owned(),
        version: without_zero_epoch(fields[1]).to_owned(),
        architecture: fields[2].to_owned(),
    }))
}

fn affected_packages(
    packages: &[PackageKitPackage],
    installed: &InstalledPackage,
    target: &PackageId,
    operation_type: &OperationType,
) -> Result<AffectedPackageLists, OperationError> {
    let mut affected = Vec::new();
    let mut dependencies_added = Vec::new();
    let mut dependencies_removed = Vec::new();
    for package in packages {
        let Some(package_id) = parse_package_id(&package.package_id) else {
            return Err(operation_error(
                OperationErrorCode::PreviewFailed,
                "PackageKit simulation returned a malformed package ID.",
            ));
        };
        let is_target =
            package_id.name == target.name && package_id.architecture == target.architecture;
        let change = match package.info {
            PACKAGE_INFO_DOWNLOADING
                if is_target
                    && *operation_type == OperationType::Update
                    && package_id.version != installed.version =>
            {
                PackageChangeKind::Update
            }
            PACKAGE_INFO_DOWNLOADING => PackageChangeKind::Unknown,
            PACKAGE_INFO_UPDATING => PackageChangeKind::Update,
            PACKAGE_INFO_INSTALLING => PackageChangeKind::Install,
            PACKAGE_INFO_REMOVING | PACKAGE_INFO_OBSOLETING | PACKAGE_INFO_CLEANUP => {
                PackageChangeKind::Remove
            }
            PACKAGE_INFO_REINSTALLING => PackageChangeKind::Reinstall,
            PACKAGE_INFO_INSTALLED | 2..=9 => continue,
            _ => PackageChangeKind::Unknown,
        };
        let change = if is_target && change == PackageChangeKind::Unknown {
            return Err(operation_error(
                OperationErrorCode::PreviewFailed,
                &format!(
                    "PackageKit reported unsupported action code {} for the selected RPM target.",
                    package.info
                ),
            ));
        } else {
            change
        };
        let row = AffectedPackage {
            package_name: package_id.name,
            architecture: Some(package_id.architecture),
            installed_version: if is_target {
                Some(installed.version.clone())
            } else if change == PackageChangeKind::Remove {
                Some(package_id.version.clone())
            } else {
                None
            },
            proposed_version: if change == PackageChangeKind::Remove {
                None
            } else {
                Some(package_id.version)
            },
            change: change.clone(),
            is_target,
        };
        if !is_target {
            match change {
                PackageChangeKind::Install => dependencies_added.push(row.clone()),
                PackageChangeKind::Remove => dependencies_removed.push(row.clone()),
                _ => {}
            }
        }
        affected.push(row);
    }
    affected.sort_by(affected_package_order);
    affected.dedup();
    dependencies_added.sort_by(affected_package_order);
    dependencies_added.dedup();
    dependencies_removed.sort_by(affected_package_order);
    dependencies_removed.dedup();
    Ok((affected, dependencies_added, dependencies_removed))
}

fn affected_package_order(left: &AffectedPackage, right: &AffectedPackage) -> std::cmp::Ordering {
    (
        &left.package_name,
        &left.architecture,
        change_order(&left.change),
        &left.installed_version,
        &left.proposed_version,
    )
        .cmp(&(
            &right.package_name,
            &right.architecture,
            change_order(&right.change),
            &right.installed_version,
            &right.proposed_version,
        ))
}

fn change_order(change: &PackageChangeKind) -> u8 {
    match change {
        PackageChangeKind::Install => 0,
        PackageChangeKind::Update => 1,
        PackageChangeKind::Downgrade => 2,
        PackageChangeKind::Remove => 3,
        PackageChangeKind::Reinstall => 4,
        PackageChangeKind::Unknown => 5,
    }
}

fn package_id_string(package_id: &PackageId) -> String {
    format!(
        "{};{};{};{}",
        package_id.name, package_id.version, package_id.architecture, package_id.data
    )
}

fn parse_package_id(value: &str) -> Option<PackageId> {
    let mut fields = value.split(';');
    let name = fields.next()?;
    let version = fields.next()?;
    let architecture = fields.next()?;
    let data = fields.next()?;
    if fields.next().is_some()
        || !preview::valid_rpm_component(name)
        || !preview::valid_rpm_component(architecture)
        || version.is_empty()
    {
        return None;
    }
    Some(PackageId {
        name: name.to_owned(),
        version: version.to_owned(),
        architecture: architecture.to_owned(),
        data: data.to_owned(),
    })
}

pub(crate) fn same_rpm_package_identity(left: Option<&str>, right: Option<&str>) -> bool {
    let (Some(left), Some(right)) = (
        left.and_then(parse_package_id),
        right.and_then(parse_package_id),
    ) else {
        return false;
    };
    left.name == right.name && left.architecture == right.architecture
}

fn preview_fingerprint(operation: &OperationPreview) -> Result<String, OperationError> {
    #[derive(Serialize)]
    struct Fingerprint<'a> {
        operation_type: &'a OperationType,
        target: &'a super::model::OperationTarget,
        affected_packages: &'a [AffectedPackage],
    }
    let mut target = operation.target.clone();
    target.preview_fingerprint = None;
    serde_json::to_string(&Fingerprint {
        operation_type: &operation.operation_type,
        target: &target,
        affected_packages: &operation.affected_packages,
    })
    .map_err(|error| {
        operation_error(
            OperationErrorCode::PersistenceFailed,
            &format!("Could not bind the RPM transaction preview: {error}"),
        )
    })
}

async fn transact(
    request: PackageKitRequest<'_>,
    operation: Option<(&str, &mut OperationStore)>,
) -> Result<PackageKitResult, PackageKitFailure> {
    let connection = Connection::system()
        .await
        .map_err(|error| PackageKitFailure {
            error: map_dbus_error(error.to_string()),
            transaction_may_be_active: false,
        })?;
    let root = Proxy::new(
        &connection,
        PACKAGEKIT_DESTINATION,
        PACKAGEKIT_ROOT_PATH,
        PACKAGEKIT_ROOT_INTERFACE,
    )
    .await
    .map_err(|error| PackageKitFailure {
        error: map_dbus_error(error.to_string()),
        transaction_may_be_active: false,
    })?;
    let backend: String =
        root.get_property("BackendName")
            .await
            .map_err(|error| PackageKitFailure {
                error: map_dbus_error(error.to_string()),
                transaction_may_be_active: false,
            })?;
    let distro: String =
        root.get_property("DistroId")
            .await
            .map_err(|error| PackageKitFailure {
                error: map_dbus_error(error.to_string()),
                transaction_may_be_active: false,
            })?;
    if backend != "dnf5" || !distro.starts_with("fedora;") {
        return Err(PackageKitFailure {
            error: operation_error(
                OperationErrorCode::BackendUnavailable,
                "RPM operations require PackageKit's DNF5 backend on Fedora.",
            ),
            transaction_may_be_active: false,
        });
    }
    let path: zbus::zvariant::OwnedObjectPath =
        root.call("CreateTransaction", &())
            .await
            .map_err(|error| PackageKitFailure {
                error: map_dbus_error(error.to_string()),
                transaction_may_be_active: false,
            })?;
    let transaction_id = path.as_str().to_owned();
    let proxy = transaction_proxy(&connection, &transaction_id)
        .await
        .map_err(|error| PackageKitFailure {
            error: map_dbus_error(error.to_string()),
            transaction_may_be_active: false,
        })?;
    let hints = vec![
        "cache-age=2147483647".to_owned(),
        format!("interactive={}", operation.is_some()),
    ];
    proxy
        .call::<_, _, ()>("SetHints", &(hints,))
        .await
        .map_err(|error| PackageKitFailure {
            error: map_dbus_error(error.to_string()),
            transaction_may_be_active: false,
        })?;
    let mut operation = operation;
    if let Some((operation_id, store)) = operation.as_mut() {
        store
            .set_packagekit_transaction_id(operation_id, transaction_id.clone())
            .map_err(|error| PackageKitFailure {
                error,
                transaction_may_be_active: false,
            })?;
    }
    let mut signals = proxy
        .receive_all_signals()
        .await
        .map_err(|error| PackageKitFailure {
            error: map_dbus_error(error.to_string()),
            transaction_may_be_active: false,
        })?;
    call_transaction(&proxy, request)
        .await
        .map_err(|error| PackageKitFailure {
            error,
            transaction_may_be_active: false,
        })?;

    let result = wait_for_transaction(&proxy, &mut signals, operation)
        .await
        .map_err(|error| PackageKitFailure {
            error,
            transaction_may_be_active: true,
        })?;
    if result.exit_code != 1 {
        let error = result.error_message.unwrap_or_else(|| {
            format!(
                "PackageKit transaction ended with exit status {}.",
                result.exit_code
            )
        });
        return Err(PackageKitFailure {
            error: map_packagekit_failure(&error),
            transaction_may_be_active: false,
        });
    }
    Ok(PackageKitResult {
        packages: result.packages,
    })
}

async fn call_transaction(
    proxy: &Proxy<'_>,
    request: PackageKitRequest<'_>,
) -> Result<(), OperationError> {
    match request {
        PackageKitRequest::GetUpdates => proxy
            .call::<_, _, ()>("GetUpdates", &(0u64,))
            .await
            .map_err(|error| map_dbus_error(error.to_string())),
        PackageKitRequest::Resolve(name) => proxy
            .call::<_, _, ()>("Resolve", &(0u64, vec![name.to_owned()]))
            .await
            .map_err(|error| map_dbus_error(error.to_string())),
        PackageKitRequest::SimulateUpdate(package_id) => proxy
            .call::<_, _, ()>(
                "UpdatePackages",
                &(TRANSACTION_FLAG_SIMULATE, vec![package_id.to_owned()]),
            )
            .await
            .map_err(|error| map_dbus_error(error.to_string())),
        PackageKitRequest::SimulateRemove(package_ids) => {
            let (flags, allow_deps, autoremove) = remove_options(true);
            proxy
                .call::<_, _, ()>(
                    "RemovePackages",
                    &(flags, package_ids.to_vec(), allow_deps, autoremove),
                )
                .await
                .map_err(|error| map_dbus_error(error.to_string()))
        }
        PackageKitRequest::Update(package_id) => proxy
            .call::<_, _, ()>(
                "UpdatePackages",
                &(TRANSACTION_FLAG_ONLY_TRUSTED, vec![package_id.to_owned()]),
            )
            .await
            .map_err(|error| map_dbus_error(error.to_string())),
        PackageKitRequest::Remove(package_ids) => {
            let (flags, allow_deps, autoremove) = remove_options(false);
            proxy
                .call::<_, _, ()>(
                    "RemovePackages",
                    &(flags, package_ids.to_vec(), allow_deps, autoremove),
                )
                .await
                .map_err(|error| map_dbus_error(error.to_string()))
        }
    }
}

fn remove_options(simulate: bool) -> (u64, bool, bool) {
    (
        if simulate {
            TRANSACTION_FLAG_SIMULATE
        } else {
            TRANSACTION_FLAG_ONLY_TRUSTED
        },
        false,
        false,
    )
}

struct FinishedTransaction {
    exit_code: u32,
    error_message: Option<String>,
    packages: Vec<PackageKitPackage>,
}

async fn wait_for_transaction(
    proxy: &Proxy<'_>,
    signals: &mut (impl futures::Stream<Item = Arc<Message>> + Unpin),
    mut operation: Option<(&str, &mut OperationStore)>,
) -> Result<FinishedTransaction, OperationError> {
    let mut transaction_packages = Vec::new();
    let mut transaction_error = None;
    let mut tick = interval(Duration::from_secs(1));
    timeout(PACKAGEKIT_TIMEOUT, async {
        loop {
            tokio::select! {
                signal = signals.next() => {
                    let Some(signal) = signal else {
                        return Err(operation_error(
                            OperationErrorCode::BackendUnavailable,
                            "PackageKit closed the transaction signal stream before reporting completion.",
                        ));
                    };
                    let member = signal.header().ok().and_then(|header| {
                        header
                            .member()
                            .ok()
                            .flatten()
                            .map(|member| member.as_str().to_owned())
                    });
                    match member.as_deref() {
                        Some("Package") => {
                            let (info, package_id, _summary): (u32, String, String) =
                                signal.body().map_err(|error| operation_error(
                                    OperationErrorCode::PreviewFailed,
                                    &format!("PackageKit returned a malformed package signal: {error}"),
                                ))?;
                            transaction_packages.push(PackageKitPackage { info, package_id });
                            if let Some((operation_id, store)) = operation.as_mut() {
                                store.update_progress(
                                    operation_id,
                                    OperationProgress {
                                        completed: None,
                                        total: None,
                                        percent: None,
                                        message: "DNF5 is applying the PackageKit transaction plan.".to_owned(),
                                    },
                                )?;
                            }
                        }
                        Some("ErrorCode") => {
                            let (_, message): (u32, String) = signal.body().map_err(|error| {
                                operation_error(
                                    OperationErrorCode::PreviewFailed,
                                    &format!("PackageKit returned a malformed error signal: {error}"),
                                )
                            })?;
                            transaction_error = Some(message);
                        }
                        Some("Finished") => {
                            let (exit_code, _runtime_ms): (u32, u32) = signal.body().map_err(|error| {
                                operation_error(
                                    OperationErrorCode::PreviewFailed,
                                    &format!("PackageKit returned a malformed completion signal: {error}"),
                                )
                            })?;
                            return Ok(FinishedTransaction {
                                exit_code,
                                error_message: transaction_error,
                                packages: transaction_packages,
                            });
                        }
                        Some("ItemProgress") => {
                            let (package_id, _status, percent): (String, u32, u32) =
                                signal.body().map_err(|error| operation_error(
                                    OperationErrorCode::PreviewFailed,
                                    &format!("PackageKit returned malformed progress: {error}"),
                                ))?;
                            if let Some((operation_id, store)) = operation.as_mut() {
                                store.update_progress(
                                    operation_id,
                                    OperationProgress {
                                        completed: None,
                                        total: None,
                                        percent: (percent <= 100).then_some(percent as u8),
                                        message: format!("Processing RPM package {package_id}."),
                                    },
                                )?;
                            }
                        }
                        _ => {}
                    }
                }
                _ = tick.tick(), if operation.is_some() => {
                    let (operation_id, store) = operation.as_mut().expect("guarded by select");
                    let percent = proxy
                        .get_property::<u32>("Percentage")
                        .await
                        .ok()
                        .filter(|percent| *percent <= 100)
                        .map(|percent| percent as u8);
                    let allow_cancel = proxy
                        .get_property::<bool>("AllowCancel")
                        .await
                        .unwrap_or(false);
                    let message = if allow_cancel {
                        "PackageKit is waiting for authorization or processing the DNF5 transaction."
                    } else {
                        "PackageKit is processing the DNF5 transaction."
                    };
                    store.update_progress(
                        operation_id,
                        OperationProgress {
                            completed: None,
                            total: None,
                            percent,
                            message: message.to_owned(),
                        },
                    )?;
                }
            }
        }
    })
    .await
    .map_err(|_| {
        operation_error(
            OperationErrorCode::BackendUnavailable,
            "Timed out while monitoring the PackageKit transaction. Its final state must be reconciled before retrying.",
        )
    })?
}

async fn monitor_existing_transaction(
    operation_id: &str,
    transaction_id: &str,
    store: &mut OperationStore,
) -> Result<(), OperationError> {
    let connection = Connection::system()
        .await
        .map_err(|error| map_dbus_error(error.to_string()))?;
    let proxy = transaction_proxy(&connection, transaction_id)
        .await
        .map_err(|error| map_dbus_error(error.to_string()))?;
    let mut signals = proxy
        .receive_all_signals()
        .await
        .map_err(|error| map_dbus_error(error.to_string()))?;
    let result = wait_for_transaction(&proxy, &mut signals, Some((operation_id, store))).await?;
    if result.exit_code != 1 {
        return Err(map_packagekit_failure(
            result
                .error_message
                .as_deref()
                .unwrap_or("PackageKit transaction failed while Steward was offline."),
        ));
    }
    Ok(())
}

async fn transaction_proxy<'a>(
    connection: &'a Connection,
    path: &'a str,
) -> zbus::Result<Proxy<'a>> {
    Proxy::new(
        connection,
        PACKAGEKIT_DESTINATION,
        path,
        PACKAGEKIT_TRANSACTION_INTERFACE,
    )
    .await
}

async fn transaction_is_active(transaction_id: Option<&str>) -> Result<bool, OperationError> {
    let Some(transaction_id) = transaction_id else {
        return Ok(false);
    };
    let connection = Connection::system()
        .await
        .map_err(|error| map_dbus_error(error.to_string()))?;
    let root = Proxy::new(
        &connection,
        PACKAGEKIT_DESTINATION,
        PACKAGEKIT_ROOT_PATH,
        PACKAGEKIT_ROOT_INTERFACE,
    )
    .await
    .map_err(|error| map_dbus_error(error.to_string()))?;
    let active: Vec<zbus::zvariant::OwnedObjectPath> =
        root.call("GetTransactionList", &())
            .await
            .map_err(|error| map_dbus_error(error.to_string()))?;
    Ok(active.iter().any(|path| path.as_str() == transaction_id))
}

fn map_dbus_error(message: String) -> OperationError {
    map_packagekit_failure(&message)
}

fn map_packagekit_failure(message: &str) -> OperationError {
    let lowered = message.to_ascii_lowercase();
    let code = if [
        "not authorized",
        "not-authorized",
        "access denied",
        "accessdenied",
        "notauthorized",
        "permission denied",
        "not permitted",
        "authentication failed",
        "authorization denied",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
    {
        OperationErrorCode::AuthorizationDenied
    } else if lowered.contains("cancelled") || lowered.contains("canceled") {
        OperationErrorCode::TransactionCancelled
    } else if [
        "locked",
        "another transaction",
        "transaction is already running",
        "transaction is running",
        "conflict",
        "in use by another",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
    {
        OperationErrorCode::TransactionConflict
    } else if [
        "dependency",
        "dependent package",
        "cannot remove",
        "requires ",
    ]
    .iter()
    .any(|marker| lowered.contains(marker))
    {
        OperationErrorCode::DependencyResolutionFailed
    } else if lowered.contains("unknownobject")
        || lowered.contains("serviceunknown")
        || lowered.contains("name has no owner")
        || lowered.contains("failed to connect")
        || lowered.contains("connection refused")
    {
        OperationErrorCode::BackendUnavailable
    } else {
        OperationErrorCode::PreviewFailed
    };
    operation_error(code, message)
}

fn operation_error(code: OperationErrorCode, message: &str) -> OperationError {
    OperationError {
        code,
        message: message.chars().take(512).collect(),
    }
}

fn fail_saved(
    store: &mut OperationStore,
    operation: OperationPreview,
    code: OperationErrorCode,
    message: &str,
) -> OperationPreview {
    match store.fail_pending(&operation.operation_id.value, code.clone(), message) {
        Ok(operation) => operation,
        Err(_) => super::flatpak::operation_error_preview(
            operation.operation_id.value,
            operation_error(code, message),
        ),
    }
}

fn fail_running(
    store: &mut OperationStore,
    operation: OperationPreview,
    error: OperationError,
) -> OperationPreview {
    let id = operation_id(&operation);
    let mut operation = match store.begin_verification(operation) {
        Ok(operation) => operation,
        Err(store_error) => {
            return super::flatpak::operation_error_preview(id, store_error);
        }
    };
    operation.state = OperationState::VerifyingResult;
    operation.error = Some(error.clone());
    operation.result = Some(OperationResult {
        outcome: OperationOutcome::Failed,
        completed_at_epoch_ms: super::timestamp_epoch_ms(),
        message: Some(error.message.clone()),
        error: Some(error),
    });
    operation.completed_at_epoch_ms = super::timestamp_epoch_ms();
    match store.finish(operation.clone()) {
        Ok(operation) => operation,
        Err(error) => super::flatpak::operation_error_preview(id, error),
    }
}

fn operation_id(operation: &OperationPreview) -> String {
    operation.operation_id.value.clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct InstalledPackage {
    name: String,
    version: String,
    architecture: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{ApplicationMetadata, InstallationScope};
    use crate::operations::model::{InstallationIdentity, OperationId, OperationTarget};

    fn package(info: u32, value: &str) -> PackageKitPackage {
        PackageKitPackage {
            info,
            package_id: value.to_owned(),
        }
    }

    fn installed() -> InstalledPackage {
        InstalledPackage {
            name: "example".to_owned(),
            version: "1.0-1.fc44".to_owned(),
            architecture: "x86_64".to_owned(),
        }
    }

    fn rpm_preview(operation_type: OperationType) -> OperationPreview {
        OperationPreview {
            operation_id: OperationId {
                value: "rpm-test".to_owned(),
            },
            operation_type,
            target: OperationTarget {
                installation: InstallationIdentity {
                    value: "rpm:example:/usr/share/applications/example.desktop".to_owned(),
                },
                display_name: Some("Example".to_owned()),
                source: Some(InstallationSource::Rpm),
                scope: Some(InstallationScope::System),
                installation_location: None,
                application_identifier: Some("example.desktop".to_owned()),
                architecture: Some("x86_64".to_owned()),
                branch: None,
                origin: Some("updates".to_owned()),
                backend_identity: Some("example;2.0-1.fc44;x86_64;updates".to_owned()),
                installed_version: Some("1.0-1.fc44".to_owned()),
                installed_revision: None,
                installed_commit: None,
                proposed_version: Some("2.0-1.fc44".to_owned()),
                proposed_revision: None,
                proposed_commit: None,
                preview_fingerprint: None,
            },
            state: OperationState::AwaitingConfirmation,
            preview_status: PreviewStatus::Complete,
            affected_packages: Vec::new(),
            dependencies_added: Vec::new(),
            dependencies_removed: Vec::new(),
            dependency_effects_complete: true,
            disk_space_impact: None,
            warnings: Vec::new(),
            authorization_requirement: AuthorizationRequirement::PolkitRequired,
            confirmation_status: ConfirmationStatus::Pending,
            progress: None,
            result: None,
            error: None,
            snap_change_id: None,
            packagekit_transaction_id: None,
            preview_text: None,
            started_at_epoch_ms: None,
            completed_at_epoch_ms: None,
        }
    }

    #[test]
    fn parses_exact_packagekit_ids_and_rejects_malformed_or_option_like_ids() {
        let parsed = parse_package_id("example;2.0-1.fc44;x86_64;updates")
            .expect("valid PackageKit package ID");
        assert_eq!(parsed.name, "example");
        assert_eq!(parsed.version, "2.0-1.fc44");
        assert_eq!(parsed.architecture, "x86_64");
        assert_eq!(parsed.data, "updates");
        assert!(parse_package_id("--assumeyes;2;x86_64;updates").is_none());
        assert!(parse_package_id("example;2;x86_64").is_none());
        assert!(parse_package_id("example;2;x86_64;updates;extra").is_none());
    }

    #[test]
    fn duplicate_guard_uses_package_name_and_architecture_not_candidate_version() {
        assert!(same_rpm_package_identity(
            Some("example;1.0;x86_64;@System"),
            Some("example;2.0;x86_64;updates")
        ));
        assert!(!same_rpm_package_identity(
            Some("example;1.0;x86_64;@System"),
            Some("example;2.0;aarch64;updates")
        ));
        assert!(!same_rpm_package_identity(
            None,
            Some("example;2;x86_64;updates")
        ));
    }

    #[test]
    fn resolves_only_exactly_matching_dnf_update_candidate() {
        let application = InstalledApplication::read_only(
            "rpm:example:/usr/share/applications/example.desktop".to_owned(),
            "Example".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                package_name: Some("example".to_owned()),
                version: Some("1.0-1.fc44".to_owned()),
                architecture: Some("x86_64".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let update = UpdateRecord {
            installation_id: application.installation_id.clone(),
            application_identifier: application.application_identifier.clone(),
            package_name: application.package_name.clone(),
            display_name: application.display_name.clone(),
            source: InstallationSource::Rpm,
            scope: InstallationScope::System,
            installed_version: application.version.clone(),
            available_version: Some("2.0-1.fc44".to_owned()),
            available_revision: None,
            available_commit: None,
            architecture: application.architecture.clone(),
            available_origin: Some("updates".to_owned()),
            target_kind: crate::inventory::updates::UpdateTargetKind::Application,
            status: UpdateAvailability::Available,
            error: None,
        };
        let installed = validate_application(&application).expect("valid RPM application");
        assert!(installed.name == "example");
        assert_eq!(update.status, UpdateAvailability::Available);
        assert_eq!(
            matching_update_id(
                &[
                    package(5, "example;2.0-1.fc44;x86_64;updates",),
                    package(5, "example;2.1-1.fc44;x86_64;updates",),
                ],
                "example",
                "x86_64",
                "2.0-1.fc44",
                "updates"
            )
            .expect("exact candidate"),
            "example;2.0-1.fc44;x86_64;updates"
        );
        assert_eq!(
            matching_update_id(
                &[package(5, "example;2.1-1.fc44;x86_64;updates",)],
                "example",
                "x86_64",
                "2.0-1.fc44",
                "updates"
            )
            .expect_err("stale candidate rejected")
            .code,
            OperationErrorCode::InvalidTarget
        );
    }

    #[test]
    fn transaction_plan_shows_additional_packages_and_preserves_versions() {
        let installed = installed();
        let target = parse_package_id("example;2.0-1.fc44;x86_64;updates").unwrap();
        let (plan, added, removed) = affected_packages(
            &[
                package(PACKAGE_INFO_UPDATING, "example;2.0-1.fc44;x86_64;updates"),
                package(
                    PACKAGE_INFO_INSTALLING,
                    "example-dependency;3.0-1.fc44;x86_64;updates",
                ),
            ],
            &installed,
            &target,
            &OperationType::Update,
        )
        .expect("known transaction plan");
        assert_eq!(plan.len(), 2);
        assert_eq!(added.len(), 1);
        assert_eq!(removed.len(), 0);
        assert!(plan.iter().any(|package| {
            package.is_target
                && package.installed_version.as_deref() == Some("1.0-1.fc44")
                && package.proposed_version.as_deref() == Some("2.0-1.fc44")
        }));
    }

    #[test]
    fn downloading_action_is_only_classified_as_target_update_when_simulated() {
        let installed = installed();
        let target = parse_package_id("example;2.0-1.fc44;x86_64;updates").unwrap();
        let (plan, _, _) = affected_packages(
            &[
                package(
                    PACKAGE_INFO_DOWNLOADING,
                    "example;2.0-1.fc44;x86_64;updates",
                ),
                package(
                    PACKAGE_INFO_DOWNLOADING,
                    "example-dependency;3.0-1.fc44;x86_64;updates",
                ),
            ],
            &installed,
            &target,
            &OperationType::Update,
        )
        .expect("simulation preserves ambiguous package actions");
        assert_eq!(plan[0].change, PackageChangeKind::Update);
        assert_eq!(plan[1].change, PackageChangeKind::Unknown);

        let error = affected_packages(
            &[package(
                PACKAGE_INFO_DOWNLOADING,
                "example;2.0-1.fc44;x86_64;updates",
            )],
            &installed,
            &target,
            &OperationType::Uninstall,
        )
        .expect_err("download action is not a valid uninstall plan");
        assert_eq!(error.code, OperationErrorCode::PreviewFailed);
    }

    #[test]
    fn packagekit_removal_simulation_includes_the_selected_installed_version() {
        let installed = installed();
        let target = parse_package_id("example;1.0-1.fc44;x86_64;installed:fedora").unwrap();
        let (plan, added, removed) = affected_packages(
            &[package(
                PACKAGE_INFO_REMOVING,
                "example;1.0-1.fc44;x86_64;installed:fedora",
            )],
            &installed,
            &target,
            &OperationType::Uninstall,
        )
        .expect("exact package removal plan");
        assert_eq!(plan.len(), 1);
        assert!(plan[0].is_target);
        assert_eq!(plan[0].change, PackageChangeKind::Remove);
        assert!(added.is_empty());
        assert!(removed.is_empty());
    }

    #[test]
    fn non_target_removal_and_unknown_actions_are_never_hidden() {
        let installed = installed();
        let target = parse_package_id("example;2.0-1.fc44;x86_64;updates").unwrap();
        let (plan, _, removed) = affected_packages(
            &[
                package(PACKAGE_INFO_UPDATING, "example;2.0-1.fc44;x86_64;updates"),
                package(PACKAGE_INFO_REMOVING, "unrelated;1.0;x86_64;@System"),
            ],
            &installed,
            &target,
            &OperationType::Update,
        )
        .expect("known transaction plan");
        assert_eq!(removed.len(), 1);
        assert!(plan
            .iter()
            .any(|package| { !package.is_target && package.change == PackageChangeKind::Remove }));
        let (plan, _, _) = affected_packages(
            &[package(99, "example-addon;1.0;x86_64;updates")],
            &installed,
            &target,
            &OperationType::Update,
        )
        .expect("unknown action preserved");
        assert_eq!(plan[0].change, PackageChangeKind::Unknown);
    }

    #[test]
    fn authorization_and_transaction_conflicts_are_structured() {
        assert_eq!(
            map_packagekit_failure("Not authorized to remove package").code,
            OperationErrorCode::AuthorizationDenied
        );
        assert_eq!(
            map_packagekit_failure("DNF is locked by another transaction").code,
            OperationErrorCode::TransactionConflict
        );
        assert_eq!(
            map_packagekit_failure("No such name has no owner").code,
            OperationErrorCode::BackendUnavailable
        );
    }

    fn removal(name: &str, is_target: bool) -> AffectedPackage {
        AffectedPackage {
            package_name: name.to_owned(),
            architecture: Some("x86_64".to_owned()),
            installed_version: Some("1.0-1".to_owned()),
            proposed_version: None,
            change: PackageChangeKind::Remove,
            is_target,
        }
    }

    fn visible(package_name: &str, display_name: &str) -> InventorySnapshot {
        InventorySnapshot {
            applications: vec![InstalledApplication::read_only(
                format!("rpm:{package_name}:entry.desktop"),
                display_name.to_owned(),
                InstallationSource::Rpm,
                InstallationScope::System,
                ApplicationMetadata {
                    package_name: Some(package_name.to_owned()),
                    ..ApplicationMetadata::default()
                },
            )],
            sources: Vec::new(),
        }
    }

    #[test]
    fn unused_dependencies_may_be_removed_with_the_application() {
        let plan = [removal("kstars", true), removal("libindi", false)];
        assert_eq!(
            removal_plan_refusal(&plan, &BTreeSet::new(), true, true),
            None
        );
    }

    #[test]
    fn removal_is_refused_when_other_packages_need_it() {
        let plan = [removal("library", true), removal("consumer", false)];
        let reason = removal_plan_refusal(&plan, &BTreeSet::new(), false, true).expect("refused");
        assert!(reason.contains("require this one"), "{reason}");
        let reason = removal_plan_refusal(&plan, &BTreeSet::new(), true, false).expect("refused");
        assert!(reason.contains("still needed"), "{reason}");
    }

    #[test]
    fn removal_is_refused_when_it_takes_a_protected_package() {
        let listed = BTreeSet::from(["plasma-desktop".to_owned()]);
        for name in ["plasma-desktop", "glibc", "kernel-core", "systemd-libs"] {
            let plan = [removal("example", true), removal(name, false)];
            let reason = removal_plan_refusal(&plan, &listed, true, true).expect("refused");
            assert!(reason.contains(name), "{reason}");
        }
    }

    #[test]
    fn another_visible_application_is_allowed_but_named() {
        let plan = [removal("example", true), removal("viewer", false)];
        assert_eq!(
            removal_plan_refusal(&plan, &BTreeSet::new(), true, true),
            None
        );
        assert_eq!(
            other_applications(&plan, &visible("viewer", "Photo Viewer")),
            ["Photo Viewer"]
        );
        // The selected package's own entries are not "other" applications.
        assert!(other_applications(&plan, &visible("example", "Example")).is_empty());
    }

    #[test]
    fn removal_is_refused_when_the_plan_installs_something() {
        let mut replacement = removal("replacement", false);
        replacement.change = PackageChangeKind::Install;
        let plan = [removal("example", true), replacement];
        assert!(removal_plan_refusal(&plan, &BTreeSet::new(), true, true).is_some());
    }

    #[test]
    fn reads_name_and_architecture_of_the_packages_that_require_the_target() {
        let stderr = "error: Failed dependencies:\n\tlibqgis.so()(64bit) is needed by (installed) python3-qgis-3.44.16-1.fc44.x86_64\n\tqgis = 1 is needed by (installed) qgis-grass-3.44.16-1.fc44.x86_64\n\tother is needed by (installed) qgis-grass-3.44.16-1.fc44.x86_64\n";
        let found = parse_dependents(stderr);
        assert_eq!(
            found,
            BTreeSet::from([
                ("python3-qgis".to_owned(), "x86_64".to_owned()),
                ("qgis-grass".to_owned(), "x86_64".to_owned()),
            ])
        );
        assert!(parse_dependents("error: package x is not installed").is_empty());
        let many = (1..=6).map(|n| format!("p{n}")).collect::<Vec<_>>();
        assert!(required_by_message(&many).starts_with("Required by: p1, p2, p3, p4 and 2 more."));
    }

    #[test]
    fn only_packages_from_the_same_source_count_as_add_ons() {
        let own = |name: &str| (name.to_owned(), "qgis-3.44-1.src.rpm".to_owned());
        let target = [own("qgis")];
        assert!(foreign_packages(&[own("qgis-grass")], &target).is_empty());
        let other = (
            "plasma-desktop".to_owned(),
            "plasma-6.5-1.src.rpm".to_owned(),
        );
        assert_eq!(
            foreign_packages(&[own("qgis-grass"), other], &target),
            ["plasma-desktop"]
        );
    }

    #[test]
    fn the_erase_check_is_always_a_dry_run() {
        let plan = [removal("kstars", true)];
        let arguments = rpm_erase_test_arguments(plan.iter()).expect("arguments");
        assert_eq!(
            arguments,
            string_arguments(&["-e", "--test", "--", "kstars.x86_64"])
        );
    }

    #[test]
    fn rpm_removal_never_allows_dependency_or_autoremove_effects() {
        assert_eq!(
            remove_options(true),
            (TRANSACTION_FLAG_SIMULATE, false, false)
        );
        assert_eq!(
            remove_options(false),
            (TRANSACTION_FLAG_ONLY_TRUSTED, false, false)
        );
    }

    #[test]
    fn packagekit_transaction_flags_match_the_protocol_values() {
        assert_eq!(TRANSACTION_FLAG_ONLY_TRUSTED, 1 << 1);
        assert_eq!(TRANSACTION_FLAG_SIMULATE, 1 << 2);
    }

    #[test]
    fn identifies_other_applications_owned_by_the_same_rpm_package() {
        let target = InstalledApplication::read_only(
            "rpm:example:/usr/share/applications/example.desktop".to_owned(),
            "Example".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                package_name: Some("example".to_owned()),
                architecture: Some("x86_64".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let sibling = InstalledApplication::read_only(
            "rpm:example:/usr/share/applications/example-tools.desktop".to_owned(),
            "Example Tools".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                package_name: Some("example".to_owned()),
                architecture: Some("x86_64".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let unrelated = InstalledApplication::read_only(
            "rpm:other:/usr/share/applications/other.desktop".to_owned(),
            "Other".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                package_name: Some("other".to_owned()),
                architecture: Some("x86_64".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let inventory = InventorySnapshot {
            applications: vec![target.clone(), sibling, unrelated],
            sources: Vec::new(),
        };
        assert_eq!(
            related_applications(&inventory, &target),
            vec!["Example Tools".to_owned()]
        );
    }

    #[test]
    fn rpm_preview_fingerprint_binds_the_package_and_plan() {
        let mut operation = rpm_preview(OperationType::Update);
        let original = preview_fingerprint(&operation).expect("fingerprint");
        operation.target.backend_identity = Some("example;2.1-1.fc44;x86_64;updates".to_owned());
        assert_ne!(
            original,
            preview_fingerprint(&operation).expect("changed fingerprint")
        );
        operation = rpm_preview(OperationType::Uninstall);
        operation.affected_packages.push(AffectedPackage {
            package_name: "example".to_owned(),
            architecture: Some("x86_64".to_owned()),
            installed_version: Some("1.0-1.fc44".to_owned()),
            proposed_version: None,
            change: PackageChangeKind::Remove,
            is_target: true,
        });
        assert!(preview_fingerprint(&operation)
            .expect("uninstall fingerprint")
            .contains("\"remove\""));
    }

    #[tokio::test]
    #[ignore = "read-only live PackageKit/DNF5 D-Bus capability check"]
    async fn live_packagekit_returns_a_structured_updates_transaction() {
        let result = transact(PackageKitRequest::GetUpdates, None)
            .await
            .expect("live PackageKit DNF5 query");
        assert!(result
            .packages
            .iter()
            .all(|package| { parse_package_id(&package.package_id).is_some() }));
    }
}

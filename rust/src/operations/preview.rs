#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
use crate::inventory::backends::command::{output, string_arguments, CommandError};
use crate::inventory::model::{InstallationScope, InstallationSource, InstalledApplication};
use crate::inventory::updates::{
    check_for_updates_with_inventory, UpdateAvailability, UpdateRecord, UpdateSnapshot,
};
use crate::inventory::{self};

#[cfg(test)]
use super::model::{AffectedPackage, PackageChangeKind};
use super::model::{
    AuthorizationRequirement, ConfirmationStatus, OperationError, OperationErrorCode,
    OperationOutcome, OperationPreview, OperationResult, OperationState, OperationTarget,
    OperationType, OperationWarning, OperationWarningCode, PreviewStatus, WarningSeverity,
};
use super::store::OperationStore;

#[cfg(test)]
#[allow(dead_code)]
const DNF_PREVIEW_TIMEOUT: Duration = Duration::from_secs(60);
#[cfg(test)]
#[allow(dead_code)]
const MAX_PREVIEW_TEXT_CHARS: usize = 16_384;

pub async fn preview_operation(
    installation_id: String,
    operation_type: OperationType,
) -> OperationPreview {
    let inventory = inventory::discover().await;
    let update_snapshot = if operation_type == OperationType::Update {
        Some(check_for_updates_with_inventory(inventory.clone()).await)
    } else {
        None
    };
    preview_operation_with_inventory(installation_id, operation_type, inventory, update_snapshot)
        .await
}

pub(crate) async fn preview_operation_with_inventory(
    installation_id: String,
    operation_type: OperationType,
    inventory: crate::inventory::InventorySnapshot,
    update_snapshot: Option<UpdateSnapshot>,
) -> OperationPreview {
    let operation_id = super::new_operation_id();
    let application = match resolve_installation(&inventory, &installation_id) {
        Ok(application) => application.clone(),
        Err(error) => {
            return failed_preview(
                operation_id,
                operation_type,
                OperationTarget {
                    installation: super::installation_identity(installation_id),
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
                AuthorizationRequirement::Unknown,
                error.code,
                &error.message,
                PreviewStatus::Unsupported,
            );
        }
    };

    let mut preview = empty_preview(
        operation_id,
        operation_type.clone(),
        target_from_application(&application),
        authorization_for(&application),
    );
    preview = match operation_type {
        OperationType::Update => match update_snapshot
            .as_ref()
            .and_then(|snapshot| record_for_installation(snapshot, &application.installation_id))
        {
            Some(update)
                if update.source == application.source && update.scope == application.scope =>
            {
                preview_update(preview, &application, update, &inventory).await
            }
            Some(_) => failed_preview_from(
                preview,
                OperationErrorCode::InvalidTarget,
                "The update result does not match the selected installation source and scope.",
                PreviewStatus::Unsupported,
            ),
            None => failed_preview_from(
                preview,
                OperationErrorCode::BackendUnavailable,
                "The update backend did not return a result for this installation.",
                PreviewStatus::Incomplete,
            ),
        },
        OperationType::Uninstall => match &application.source {
            InstallationSource::Rpm => {
                super::rpm::build_preview(preview, &application, None, &inventory).await
            }
            InstallationSource::Flatpak => {
                super::flatpak::build_preview(preview, &application, None).await
            }
            InstallationSource::Snap => {
                super::snap::build_preview(preview, &application, None).await
            }
            InstallationSource::AppImage => {
                super::appimage::build_preview(preview, &application, &inventory)
            }
        },
    };
    persist_preview(preview)
}

async fn preview_update(
    preview: OperationPreview,
    application: &InstalledApplication,
    update: &UpdateRecord,
    inventory: &crate::inventory::InventorySnapshot,
) -> OperationPreview {
    match &update.status {
        UpdateAvailability::Available => match &application.source {
            InstallationSource::Rpm => {
                super::rpm::build_preview(preview, application, Some(update), inventory).await
            }
            InstallationSource::Flatpak => {
                super::flatpak::build_preview(preview, application, Some(update)).await
            }
            InstallationSource::Snap => {
                super::snap::build_preview(preview, application, Some(update)).await
            }
            InstallationSource::AppImage => unsupported_preview(
                preview,
                "No verified AppImage update mechanism is registered.",
                OperationWarningCode::IncompletePreview,
                "AppImage update metadata and a trusted updater are unavailable.",
            ),
        },
        UpdateAvailability::UpToDate => failed_preview_from(
            preview,
            OperationErrorCode::NoActionNeeded,
            "No update is currently available for this installation.",
            PreviewStatus::Incomplete,
        ),
        UpdateAvailability::BackendUnavailable => failed_preview_from(
            preview,
            OperationErrorCode::BackendUnavailable,
            update
                .error
                .as_ref()
                .map(|error| error.message.as_str())
                .unwrap_or("The update backend is unavailable."),
            PreviewStatus::Incomplete,
        ),
        UpdateAvailability::CheckFailed | UpdateAvailability::Unknown => failed_preview_from(
            preview,
            OperationErrorCode::PreviewFailed,
            update
                .error
                .as_ref()
                .map(|error| error.message.as_str())
                .unwrap_or("The update status is unknown; no preview can be produced."),
            PreviewStatus::Incomplete,
        ),
        UpdateAvailability::Unsupported => unsupported_preview(
            preview,
            "The selected source does not support update checking.",
            OperationWarningCode::IncompletePreview,
            "No update transaction is available to preview.",
        ),
    }
}

#[cfg(test)]
fn incomplete_candidate_preview(
    mut preview: OperationPreview,
    update: &UpdateRecord,
) -> OperationPreview {
    let package_name = update
        .package_name
        .clone()
        .or_else(|| update.application_identifier.clone());
    if let Some(package_name) = package_name {
        preview.affected_packages.push(AffectedPackage {
            package_name,
            architecture: update.architecture.clone(),
            installed_version: update.installed_version.clone(),
            proposed_version: update.available_version.clone(),
            change: PackageChangeKind::Update,
            is_target: true,
        });
    } else {
        preview.warnings.push(warning(
            OperationWarningCode::IncompletePreview,
            WarningSeverity::Caution,
            "The backend did not provide a package identity for the update candidate.",
        ));
    }
    preview.state = OperationState::AwaitingConfirmation;
    preview.preview_status = PreviewStatus::Incomplete;
    preview.confirmation_status = ConfirmationStatus::Pending;
    preview.dependency_effects_complete = false;
    preview.warnings.push(warning(
        OperationWarningCode::DependenciesNotResolved,
        WarningSeverity::Caution,
        "The backend identified the direct application candidate but does not provide a read-only dependency transaction plan.",
    ));
    if update.source == InstallationSource::Flatpak {
        preview.warnings.push(warning(
            OperationWarningCode::MetadataMayBeStale,
            WarningSeverity::Caution,
            "Flatpak update candidates use cached remote metadata; freshness was not verified.",
        ));
    }
    preview
}

#[cfg(test)]
#[allow(dead_code)]
async fn preview_dnf5(
    mut preview: OperationPreview,
    application: &InstalledApplication,
    update: Option<&UpdateRecord>,
) -> OperationPreview {
    if update.is_some_and(|update| update.status != UpdateAvailability::Available) {
        return failed_preview_from(
            preview,
            OperationErrorCode::NoActionNeeded,
            "No update is currently available for this installation.",
            PreviewStatus::Incomplete,
        );
    }
    let (Some(package_name), Some(architecture)) = (
        application.package_name.as_deref(),
        application.architecture.as_deref(),
    ) else {
        return failed_preview_from(
            preview,
            OperationErrorCode::PreviewFailed,
            "RPM package name or architecture is missing; a safe package-scoped preview cannot be formed.",
            PreviewStatus::Unsupported,
        );
    };
    if !valid_rpm_component(package_name) || !valid_rpm_component(architecture) {
        return failed_preview_from(
            preview,
            OperationErrorCode::PreviewFailed,
            "RPM metadata contains an invalid package or architecture token.",
            PreviewStatus::Unsupported,
        );
    }
    let package_spec = format!("{package_name}.{architecture}");
    let command = match &preview.operation_type {
        OperationType::Update => "upgrade",
        OperationType::Uninstall => "remove",
    };
    let arguments = string_arguments(&["--assumeno", "--cacheonly", command, "--", &package_spec]);
    let result = match output("dnf5", &arguments, DNF_PREVIEW_TIMEOUT).await {
        Ok(result) => result,
        Err(CommandError::Unavailable(message)) => {
            return failed_preview_from(
                preview,
                OperationErrorCode::BackendUnavailable,
                &message,
                PreviewStatus::Unsupported,
            );
        }
        Err(CommandError::Failed(message)) => {
            return failed_preview_from(
                preview,
                OperationErrorCode::PreviewFailed,
                &message,
                PreviewStatus::Incomplete,
            );
        }
    };
    let output_text = command_output(&result.stdout, &result.stderr);
    if output_text.contains("Nothing to do.")
        || output_text.contains("Skipping packages with broken dependencies:")
    {
        return failed_preview_from(
            preview,
            if output_text.contains("Skipping packages with broken dependencies:") {
                OperationErrorCode::DependencyResolutionFailed
            } else {
                OperationErrorCode::NoActionNeeded
            },
            if output_text.contains("Skipping packages with broken dependencies:") {
                "DNF5 could not resolve the candidate transaction from cached metadata."
            } else {
                "DNF5 produced no package transaction for this target."
            },
            PreviewStatus::Incomplete,
        )
        .with_preview_text(output_text);
    }
    if !output_text.contains("Transaction Summary:")
        || !output_text.contains("Operation aborted by the user.")
    {
        return failed_preview_from(
            preview,
            OperationErrorCode::PreviewFailed,
            "DNF5 did not return the expected --assumeno transaction summary; no preview is presented as complete.",
            PreviewStatus::Incomplete,
        )
        .with_preview_text(output_text);
    }

    let parsed =
        parse_dnf_package_changes(&output_text, package_name, application.version.as_deref());
    preview.disk_space_impact = parse_disk_space_impact(&output_text);
    preview.affected_packages = parsed.packages;
    preview.dependencies_added = parsed.dependencies_added;
    preview.dependencies_removed = parsed.dependencies_removed;
    preview.preview_text = Some(output_text);
    preview.state = OperationState::AwaitingConfirmation;
    preview.preview_status = PreviewStatus::Incomplete;
    preview.confirmation_status = ConfirmationStatus::Pending;
    preview.dependency_effects_complete = false;
    preview.warnings.push(warning(
        OperationWarningCode::HumanReadablePreview,
        WarningSeverity::Caution,
        "DNF5 has no transaction JSON output in this version. Package rows are parsed from LC_ALL=C output and the full preview text is retained for review; dependency completeness is not guaranteed.",
    ));
    preview.warnings.push(warning(
        OperationWarningCode::MetadataMayBeStale,
        WarningSeverity::Caution,
        "The preview uses cached DNF metadata and does not refresh repository data.",
    ));
    if preview.authorization_requirement == AuthorizationRequirement::PolkitUnavailable {
        preview.warnings.push(warning(
            OperationWarningCode::AuthorizationUnavailable,
            WarningSeverity::Caution,
            "The DNF5 Polkit daemon is not installed on this system. This preview does not authorize or execute a transaction.",
        ));
    }
    preview
}

#[cfg(test)]
struct ParsedDnfChanges {
    packages: Vec<AffectedPackage>,
    dependencies_added: Vec<AffectedPackage>,
    dependencies_removed: Vec<AffectedPackage>,
}

#[cfg(test)]
fn parse_dnf_package_changes(
    output: &str,
    target_package: &str,
    target_installed_version: Option<&str>,
) -> ParsedDnfChanges {
    let mut packages = Vec::new();
    let mut dependencies_added = Vec::new();
    let mut dependencies_removed = Vec::new();
    let mut current_section: Option<(PackageChangeKind, bool)> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed == "Transaction Summary:" {
            break;
        }
        if let Some(section) = dnf_section(trimmed) {
            current_section = Some(section);
            continue;
        }
        if trimmed.ends_with(':') {
            current_section = None;
            continue;
        }
        let Some((change, dependency_section)) = current_section.as_ref() else {
            continue;
        };
        let fields = trimmed.split_whitespace().collect::<Vec<_>>();
        if fields.first().map_or(true, |first| *first == "Package") || fields.len() < 4 {
            continue;
        }
        let package_name = fields[0];
        let is_target = package_name == target_package;
        let affected = AffectedPackage {
            package_name: package_name.to_owned(),
            architecture: Some(fields[1].to_owned()),
            installed_version: if is_target && *change == PackageChangeKind::Update {
                target_installed_version.map(str::to_owned)
            } else if matches!(
                change,
                PackageChangeKind::Remove | PackageChangeKind::Reinstall
            ) {
                Some(fields[2].to_owned())
            } else {
                None
            },
            proposed_version: if *change == PackageChangeKind::Remove {
                None
            } else {
                Some(fields[2].to_owned())
            },
            change: change.clone(),
            is_target,
        };
        if !is_target
            && (*dependency_section
                || matches!(
                    change,
                    PackageChangeKind::Install | PackageChangeKind::Remove
                ))
        {
            match &affected.change {
                PackageChangeKind::Install => dependencies_added.push(affected.clone()),
                PackageChangeKind::Remove => dependencies_removed.push(affected.clone()),
                _ => {}
            }
        }
        packages.push(affected);
    }
    ParsedDnfChanges {
        packages,
        dependencies_added,
        dependencies_removed,
    }
}

#[cfg(test)]
fn dnf_section(line: &str) -> Option<(PackageChangeKind, bool)> {
    let header = line.strip_suffix(':')?;
    Some(match header {
        "Installing" => (PackageChangeKind::Install, false),
        "Installing dependencies" | "Installing weak dependencies" => {
            (PackageChangeKind::Install, true)
        }
        "Upgrading" => (PackageChangeKind::Update, false),
        "Upgrading dependencies" => (PackageChangeKind::Update, true),
        "Downgrading" | "Downgrading dependencies" => (PackageChangeKind::Downgrade, true),
        "Reinstalling" | "Reinstalling dependencies" => (PackageChangeKind::Reinstall, true),
        "Removing" => (PackageChangeKind::Remove, false),
        "Removing unused dependencies" | "Removing dependent packages" => {
            (PackageChangeKind::Remove, true)
        }
        _ => return None,
    })
}

pub(crate) fn valid_rpm_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 255
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._+-".contains(&byte))
}

#[cfg(test)]
fn parse_disk_space_impact(output: &str) -> Option<super::model::DiskSpaceImpact> {
    let line = output
        .lines()
        .find(|line| line.trim_start().starts_with("After this operation,"))?;
    let fields = line.split_whitespace().collect::<Vec<_>>();
    if fields.len() < 8 {
        return None;
    }
    let size = parse_size_bytes(fields[3], fields[4])?;
    let installed_delta_bytes = match fields[7] {
        "freed" => size.checked_neg()?,
        "used" => size,
        _ => return None,
    };
    Some(super::model::DiskSpaceImpact {
        download_bytes: None,
        installed_delta_bytes: Some(installed_delta_bytes),
    })
}

#[cfg(test)]
fn parse_size_bytes(value: &str, unit: &str) -> Option<i64> {
    let value = value.parse::<f64>().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let multiplier = match unit {
        "B" => 1.0,
        "kB" | "KB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        "KiB" => 1_024.0,
        "MiB" => 1_048_576.0,
        "GiB" => 1_073_741_824.0,
        _ => return None,
    };
    let bytes = (value * multiplier).round();
    (bytes <= i64::MAX as f64).then_some(bytes as i64)
}

pub(crate) fn resolve_installation<'a>(
    inventory: &'a crate::inventory::InventorySnapshot,
    installation_id: &str,
) -> Result<&'a InstalledApplication, OperationError> {
    let mut matches = inventory
        .applications
        .iter()
        .filter(|application| application.installation_id == installation_id);
    let application = matches.next().ok_or_else(|| OperationError {
        code: OperationErrorCode::InvalidTarget,
        message: "The installation identity was not found in the current inventory.".to_owned(),
    })?;
    if matches.next().is_some() {
        return Err(OperationError {
            code: OperationErrorCode::InvalidTarget,
            message: "The installation identity is ambiguous in the current inventory.".to_owned(),
        });
    }
    Ok(application)
}

#[cfg(test)]
#[allow(dead_code)]
fn command_output(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let combined = if stderr.trim().is_empty() {
        stdout.into_owned()
    } else if stdout.trim().is_empty() {
        stderr.into_owned()
    } else {
        format!("{stdout}\n{stderr}")
    };
    combined.chars().take(MAX_PREVIEW_TEXT_CHARS).collect()
}

pub(crate) fn target_from_application(application: &InstalledApplication) -> OperationTarget {
    OperationTarget {
        installation: super::installation_identity(application.installation_id.clone()),
        display_name: Some(application.display_name.clone()),
        source: Some(application.source.clone()),
        scope: Some(application.scope.clone()),
        installation_location: application.installation_location.clone(),
        application_identifier: application.application_identifier.clone(),
        architecture: application.architecture.clone(),
        branch: application.branch.clone(),
        origin: application.origin.clone(),
        backend_identity: application.backend_identity.clone(),
        installed_version: application.version.clone(),
        installed_revision: application.revision.clone(),
        installed_commit: None,
        proposed_version: None,
        proposed_revision: None,
        proposed_commit: None,
        preview_fingerprint: None,
    }
}

pub(crate) fn authorization_for(application: &InstalledApplication) -> AuthorizationRequirement {
    match (&application.source, &application.scope) {
        (InstallationSource::Rpm, InstallationScope::System) => {
            AuthorizationRequirement::PolkitRequired
        }
        (InstallationSource::Flatpak, InstallationScope::System)
        | (InstallationSource::Snap, InstallationScope::System) => {
            AuthorizationRequirement::PolkitRequired
        }
        (_, InstallationScope::User) => AuthorizationRequirement::NotRequired,
        (InstallationSource::AppImage, InstallationScope::System) => {
            AuthorizationRequirement::PolkitRequired
        }
        _ => AuthorizationRequirement::Unknown,
    }
}

pub(crate) fn empty_preview(
    operation_id: super::model::OperationId,
    operation_type: OperationType,
    target: OperationTarget,
    authorization_requirement: AuthorizationRequirement,
) -> OperationPreview {
    OperationPreview {
        operation_id,
        operation_type,
        target,
        state: OperationState::Preparing,
        preview_status: PreviewStatus::Incomplete,
        affected_packages: Vec::new(),
        dependencies_added: Vec::new(),
        dependencies_removed: Vec::new(),
        dependency_effects_complete: false,
        disk_space_impact: None,
        warnings: Vec::new(),
        authorization_requirement,
        confirmation_status: ConfirmationStatus::NotApplicable,
        progress: None,
        result: None,
        error: None,
        snap_change_id: None,
        packagekit_transaction_id: None,
        preview_text: None,
        started_at_epoch_ms: super::timestamp_epoch_ms(),
        completed_at_epoch_ms: None,
    }
}

fn failed_preview(
    operation_id: super::model::OperationId,
    operation_type: OperationType,
    target: OperationTarget,
    authorization_requirement: AuthorizationRequirement,
    code: OperationErrorCode,
    message: &str,
    preview_status: PreviewStatus,
) -> OperationPreview {
    failed_preview_from(
        empty_preview(
            operation_id,
            operation_type,
            target,
            authorization_requirement,
        ),
        code,
        message,
        preview_status,
    )
}

pub(crate) fn failed_preview_from(
    mut preview: OperationPreview,
    code: OperationErrorCode,
    message: &str,
    preview_status: PreviewStatus,
) -> OperationPreview {
    let error = OperationError {
        code,
        message: message.to_owned(),
    };
    preview.state = OperationState::Failed;
    preview.preview_status = preview_status;
    preview.confirmation_status = ConfirmationStatus::NotApplicable;
    preview.error = Some(error.clone());
    preview.completed_at_epoch_ms = super::timestamp_epoch_ms();
    preview.result = Some(OperationResult {
        outcome: OperationOutcome::Failed,
        completed_at_epoch_ms: preview.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error: Some(error),
    });
    preview
}

fn unsupported_preview(
    preview: OperationPreview,
    message: &str,
    warning_code: OperationWarningCode,
    warning_message: &str,
) -> OperationPreview {
    let mut preview = failed_preview_from(
        preview,
        OperationErrorCode::PreviewUnsupported,
        message,
        PreviewStatus::Unsupported,
    );
    preview.warnings.push(warning(
        warning_code,
        WarningSeverity::Caution,
        warning_message,
    ));
    preview
}

pub(crate) fn warning(
    code: OperationWarningCode,
    severity: WarningSeverity,
    message: &str,
) -> OperationWarning {
    OperationWarning {
        code,
        severity,
        message: message.to_owned(),
    }
}

fn record_for_installation<'a>(
    snapshot: &'a UpdateSnapshot,
    installation_id: &str,
) -> Option<&'a UpdateRecord> {
    snapshot
        .results
        .iter()
        .find(|record| record.installation_id == installation_id)
}

fn persist_preview(preview: OperationPreview) -> OperationPreview {
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => {
            return failed_preview_from(
                preview,
                error.code,
                &error.message,
                PreviewStatus::Incomplete,
            );
        }
    };
    match store.persist_preview(&preview) {
        Ok(preview) => preview,
        Err(error) => failed_preview_from(
            preview,
            error.code,
            &error.message,
            PreviewStatus::Incomplete,
        ),
    }
}

#[allow(dead_code)]
trait PreviewText {
    fn with_preview_text(self, text: String) -> Self;
}

impl PreviewText for OperationPreview {
    fn with_preview_text(mut self, text: String) -> Self {
        self.preview_text = Some(text);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::ApplicationMetadata;
    use crate::inventory::updates::UpdateTargetKind;

    #[test]
    fn parses_dnf_removals_and_unused_dependencies() {
        let output = "\
Package          Arch   Version              Repository      Size
Removing:
 bleachbit       noarch 0:4.6.0-8.fc44       fedora       3.2 MiB
Removing unused dependencies:
 python3-chardet noarch 0:6.0.0.post1-1.fc44 fedora      23.6 MiB

Transaction Summary:
 Removing: 2 packages
Operation aborted by the user.
";
        let parsed = parse_dnf_package_changes(output, "bleachbit", Some("0:4.5-1.fc44"));
        assert_eq!(parsed.packages.len(), 2);
        assert!(parsed.packages[0].is_target);
        assert_eq!(parsed.dependencies_removed.len(), 1);
        assert_eq!(
            parsed.dependencies_removed[0].package_name,
            "python3-chardet"
        );
        assert_eq!(
            parsed.dependencies_removed[0].installed_version.as_deref(),
            Some("0:6.0.0.post1-1.fc44")
        );
    }

    #[test]
    fn parses_target_upgrade_versions_without_inventing_dependency_state() {
        let output = "\
Package        Arch   Version             Repository
Upgrading:
 example-app   x86_64 0:2.0-1.fc44        updates
Upgrading dependencies:
 example-lib   x86_64 0:3.0-1.fc44        updates

Transaction Summary:
 Upgrading: 2 packages
Operation aborted by the user.
";
        let parsed = parse_dnf_package_changes(output, "example-app", Some("0:1.0-1.fc44"));
        let target = parsed
            .packages
            .iter()
            .find(|package| package.is_target)
            .expect("target package row");
        assert_eq!(target.installed_version.as_deref(), Some("0:1.0-1.fc44"));
        assert_eq!(target.proposed_version.as_deref(), Some("0:2.0-1.fc44"));
        assert!(parsed.dependencies_added.is_empty());
        assert!(parsed.dependencies_removed.is_empty());
    }

    #[test]
    fn rpm_argument_components_cannot_inject_options_or_commands() {
        assert!(valid_rpm_component("bleachbit"));
        assert!(valid_rpm_component("x86_64"));
        assert!(!valid_rpm_component("--assumeyes"));
        assert!(!valid_rpm_component("package;remove"));
        assert!(!valid_rpm_component(""));
    }

    #[test]
    fn resolves_only_a_single_current_installation_identity() {
        let application = InstalledApplication::read_only(
            "flatpak:user:org.example.App".to_owned(),
            "Example".to_owned(),
            InstallationSource::Flatpak,
            InstallationScope::User,
            ApplicationMetadata::default(),
        );
        let inventory = crate::inventory::InventorySnapshot {
            applications: vec![application.clone()],
            sources: Vec::new(),
        };
        assert_eq!(
            resolve_installation(&inventory, &application.installation_id)
                .expect("current target")
                .display_name,
            "Example"
        );
        assert_eq!(
            resolve_installation(&inventory, "stale-id")
                .expect_err("stale targets are rejected")
                .code,
            OperationErrorCode::InvalidTarget
        );

        let ambiguous = crate::inventory::InventorySnapshot {
            applications: vec![application.clone(), application.clone()],
            sources: Vec::new(),
        };
        assert!(resolve_installation(&ambiguous, &application.installation_id).is_err());
    }

    #[test]
    fn reads_only_explicit_dnf_disk_delta_units() {
        let impact = parse_disk_space_impact(
            "After this operation, 27 MiB will be freed (install 0 B, remove 27 MiB).",
        )
        .expect("reported DNF disk delta");
        assert_eq!(impact.download_bytes, None);
        assert_eq!(impact.installed_delta_bytes, Some(-27 * 1024 * 1024));

        assert!(parse_disk_space_impact("No size information was emitted.").is_none());
        assert!(parse_disk_space_impact("After this operation, 9 XB will be used.").is_none());
    }

    #[test]
    fn update_candidate_preview_keeps_scope_versions_and_incomplete_status() {
        let application = InstalledApplication::read_only(
            "flatpak:user:org.example.App".to_owned(),
            "Example".to_owned(),
            InstallationSource::Flatpak,
            InstallationScope::User,
            ApplicationMetadata {
                application_identifier: Some("org.example.App".to_owned()),
                version: Some("1.0".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let update = UpdateRecord {
            installation_id: application.installation_id.clone(),
            application_identifier: application.application_identifier.clone(),
            package_name: application.package_name.clone(),
            display_name: application.display_name.clone(),
            source: application.source.clone(),
            scope: application.scope.clone(),
            installed_version: Some("1.0".to_owned()),
            available_version: Some("2.0".to_owned()),
            available_revision: None,
            available_commit: Some("a".repeat(64)),
            architecture: Some("x86_64".to_owned()),
            available_origin: Some("flathub".to_owned()),
            target_kind: UpdateTargetKind::Application,
            status: UpdateAvailability::Available,
            error: None,
        };
        let preview = incomplete_candidate_preview(
            empty_preview(
                super::super::new_operation_id(),
                OperationType::Update,
                target_from_application(&application),
                AuthorizationRequirement::NotRequired,
            ),
            &update,
        );

        assert_eq!(
            preview.target.installation.value,
            "flatpak:user:org.example.App"
        );
        assert_eq!(preview.target.scope, Some(InstallationScope::User));
        assert_eq!(
            preview.affected_packages[0].installed_version.as_deref(),
            Some("1.0")
        );
        assert_eq!(
            preview.affected_packages[0].proposed_version.as_deref(),
            Some("2.0")
        );
        assert_eq!(preview.preview_status, PreviewStatus::Incomplete);
        assert!(!preview.dependency_effects_complete);
    }

    #[test]
    fn unsupported_preview_is_explicit_and_cannot_be_confirmed() {
        let application = InstalledApplication::read_only(
            "appimage:/opt/example.AppImage:example.desktop".to_owned(),
            "Example".to_owned(),
            InstallationSource::AppImage,
            InstallationScope::User,
            ApplicationMetadata::default(),
        );
        let preview = unsupported_preview(
            empty_preview(
                super::super::new_operation_id(),
                OperationType::Uninstall,
                target_from_application(&application),
                authorization_for(&application),
            ),
            "AppImage uninstall is unsupported.",
            OperationWarningCode::SharedFileRisk,
            "The binary may be shared.",
        );

        assert_eq!(preview.preview_status, PreviewStatus::Unsupported);
        assert_eq!(preview.state, OperationState::Failed);
        assert_eq!(
            preview.confirmation_status,
            ConfirmationStatus::NotApplicable
        );
        assert_eq!(preview.warnings.len(), 1);
        assert_eq!(
            preview.error.as_ref().map(|error| &error.code),
            Some(&OperationErrorCode::PreviewUnsupported)
        );
    }
}

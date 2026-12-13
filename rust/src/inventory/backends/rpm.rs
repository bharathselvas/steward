use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::inventory::backends::command::{output, output_error, string_arguments, CommandError};
use crate::inventory::backends::desktop_entry;
use crate::inventory::backends::BackendResult;
use crate::inventory::model::{
    ApplicationMetadata, BackendState, InstallationScope, InstallationSource, InstalledApplication,
    InventorySourceStatus, StorageBreakdown, StorageMeasurementStatus, StorageValue,
};
use crate::inventory::updates::{
    inventory_failure, inventory_partial, record, records_with_status, update_error,
    BackendUpdateResult, UpdateAvailability, UpdateErrorCode, UpdateRecord,
};

const RPM_TIMEOUT: Duration = Duration::from_secs(8);
/// Allows for downloading repository information the first time.
const DNF_TIMEOUT: Duration = Duration::from_secs(150);
const DNF_CACHED_TIMEOUT: Duration = Duration::from_secs(60);
const DNF_KEY_NOTE: &str = "A repository's signing key has not been accepted, so its updates are not checked. Run `dnf check-upgrade` in a terminal to review the key.";
const DNF_OUTDATED_NOTE: &str = "Could not download new repository information, so RPM updates may be missing. Check again later.";
const RPM_QUERY_FORMAT: &str = "%{NAME}\t%{EVR}\t%{ARCH}\t%{VENDOR}\t%{SIZE}\n";
fn asked_to_import_a_key(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("PGP key")
}

/// `check-upgrade` exits with 100 when updates are available.
fn dnf_succeeded(output: &std::process::Output) -> bool {
    output.status.success() || output.status.code() == Some(100)
}

/// A timeout almost always means dnf5 is waiting for the system package lock.
fn explain_dnf_failure(message: String) -> String {
    if message.contains("timed out") {
        format!(
            "{message}. Another package manager (dnf, Discover or GNOME Software) may be running; check again when it finishes."
        )
    } else {
        message
    }
}

const DNF_METADATA_NOTE: &str =
    "Repository information is refreshed when it expires, so it can be some hours old.";

#[derive(Debug, Deserialize)]
struct DnfUpdateList {
    #[serde(default)]
    upgrades: Vec<DnfPackageUpdate>,
}

#[derive(Debug, Deserialize)]
struct DnfPackageUpdate {
    name: String,
    arch: String,
    evr: String,
    #[serde(default)]
    repository: Option<String>,
}

pub(crate) async fn discover() -> BackendResult {
    let source = InstallationSource::Rpm;
    let scope = InstallationScope::System;

    match output(
        "rpm",
        &string_arguments(&["-qa", "--qf", "%{NAME}\\n"]),
        RPM_TIMEOUT,
    )
    .await
    {
        Err(CommandError::Unavailable(message)) => {
            return BackendResult::unavailable(source, scope, message);
        }
        Err(CommandError::Failed(message)) => {
            return BackendResult::failed(source, scope, message);
        }
        Ok(result) if !result.status.success() => {
            return BackendResult::failed(source, scope, output_error(&result));
        }
        Ok(_) => {}
    }

    let (entries, mut errors) = visible_desktop_entries();
    let mut applications = Vec::new();

    for (path, entry) in entries {
        match package_for_file(&path).await {
            Ok(Some((package_name, version, architecture, publisher, package_size))) => {
                let path_id = path.to_string_lossy();
                let installation_id = format!("rpm:{package_name}:{path_id}");
                let mut storage = StorageBreakdown::default();
                if let Some(bytes) = package_size {
                    storage.package_owned = StorageValue {
                        bytes: Some(bytes),
                        status: StorageMeasurementStatus::Estimated,
                        explanation: Some(
                            "RPM recorded payload size for the owning package; not a per-application total."
                                .to_owned(),
                        ),
                    };
                }
                applications.push(InstalledApplication::read_only(
                    installation_id,
                    entry.name,
                    InstallationSource::Rpm,
                    InstallationScope::System,
                    ApplicationMetadata {
                        application_identifier: Some(entry.desktop_id),
                        package_name: Some(package_name),
                        icon_name: entry.icon,
                        version,
                        architecture,
                        publisher,
                        storage: Some(storage),
                        ..ApplicationMetadata::default()
                    },
                ));
            }
            Ok(None) => {}
            Err(error) => {
                errors.push(error);
                break;
            }
        }
    }

    if errors.is_empty() {
        BackendResult::available(source, scope, applications)
    } else {
        BackendResult::partial(source, scope, applications, summarize_errors(errors))
    }
}

pub(crate) async fn check_updates(
    applications: &[&InstalledApplication],
    inventory_status: Option<&InventorySourceStatus>,
    checked_at_epoch_ms: Option<u64>,
) -> BackendUpdateResult {
    let source = InstallationSource::Rpm;
    let scope = InstallationScope::System;
    if let Some(result) = inventory_failure(
        source.clone(),
        scope.clone(),
        applications,
        inventory_status,
        checked_at_epoch_ms,
    ) {
        return result;
    }

    if applications.is_empty() {
        if let Some(result) = inventory_partial(
            source.clone(),
            scope.clone(),
            inventory_status,
            checked_at_epoch_ms,
            DNF_METADATA_NOTE,
        ) {
            return result;
        }
        return BackendUpdateResult::checked(
            source,
            scope,
            Vec::new(),
            checked_at_epoch_ms,
            Some(DNF_METADATA_NOTE.to_owned()),
        );
    }

    // Not `--cacheonly`: as an ordinary user that reads a private cache which
    // nothing else refreshes, so updates could be missed for days. DNF only
    // downloads once that cache has expired.
    let mut result = output(
        "dnf5",
        // `--assumeno`: never accept a repository signing key for the user.
        &string_arguments(&["check-upgrade", "--json", "--assumeno"]),
        DNF_TIMEOUT,
    )
    .await;
    // A slow or offline download must not hide updates that are already known.
    let mut outdated = false;
    if !matches!(&result, Ok(output) if dnf_succeeded(output))
        && !matches!(result, Err(CommandError::Unavailable(_)))
    {
        let cached = output(
            "dnf5",
            &string_arguments(&["check-upgrade", "--json", "--cacheonly"]),
            DNF_CACHED_TIMEOUT,
        )
        .await;
        if matches!(&cached, Ok(output) if dnf_succeeded(output)) {
            outdated = true;
            result = cached;
        }
    }
    let unaccepted_key = matches!(&result, Ok(output) if asked_to_import_a_key(&output.stderr));
    let result = match result {
        Ok(result) => result,
        Err(CommandError::Unavailable(message)) => {
            let error = update_error(UpdateErrorCode::ToolUnavailable, message);
            return BackendUpdateResult::unavailable(
                source.clone(),
                scope.clone(),
                records_with_status(
                    applications,
                    UpdateAvailability::BackendUnavailable,
                    Some(error.clone()),
                ),
                checked_at_epoch_ms,
                error,
            );
        }
        Err(CommandError::Failed(message)) => {
            let error = update_error(UpdateErrorCode::QueryFailed, explain_dnf_failure(message));
            return BackendUpdateResult::failed(
                source.clone(),
                scope.clone(),
                records_with_status(
                    applications,
                    UpdateAvailability::CheckFailed,
                    Some(error.clone()),
                ),
                checked_at_epoch_ms,
                error,
            );
        }
    };
    if !dnf_succeeded(&result) {
        let error = update_error(UpdateErrorCode::QueryFailed, output_error(&result));
        return BackendUpdateResult::failed(
            source.clone(),
            scope.clone(),
            records_with_status(
                applications,
                UpdateAvailability::CheckFailed,
                Some(error.clone()),
            ),
            checked_at_epoch_ms,
            error,
        );
    }

    let updates: DnfUpdateList = match serde_json::from_slice(&result.stdout) {
        Ok(updates) => updates,
        Err(error) => {
            let error = update_error(
                UpdateErrorCode::InvalidResponse,
                format!("DNF5 returned invalid JSON: {error}"),
            );
            return BackendUpdateResult::failed(
                source.clone(),
                scope.clone(),
                records_with_status(
                    applications,
                    UpdateAvailability::CheckFailed,
                    Some(error.clone()),
                ),
                checked_at_epoch_ms,
                error,
            );
        }
    };

    let inventory_partial =
        inventory_status.is_some_and(|status| status.state == BackendState::Partial);
    let mut missing_metadata = false;
    let mut results = Vec::with_capacity(applications.len());
    for application in applications {
        let (update, missing) = update_record_for_application(application, &updates.upgrades);
        missing_metadata |= missing;
        results.push(update);
    }

    let warning = if outdated {
        Some(DNF_OUTDATED_NOTE)
    } else if unaccepted_key {
        Some(DNF_KEY_NOTE)
    } else {
        None
    };
    if let Some(warning) = warning {
        let error = update_error(UpdateErrorCode::MetadataUnavailable, warning);
        return BackendUpdateResult::partial(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            warning.to_owned(),
            Some(error),
        );
    }

    if missing_metadata || inventory_partial {
        let message = inventory_status
            .and_then(|status| status.message.clone())
            .map(|message| format!("{DNF_METADATA_NOTE} {message}"))
            .unwrap_or_else(|| DNF_METADATA_NOTE.to_owned());
        let error = if missing_metadata {
            Some(update_error(
                UpdateErrorCode::MissingMetadata,
                "One or more RPM applications could not be matched by package name and architecture.",
            ))
        } else {
            inventory_status.and_then(|status| {
                status
                    .message
                    .as_ref()
                    .map(|message| update_error(UpdateErrorCode::InventoryFailed, message.clone()))
            })
        };
        BackendUpdateResult::partial(source, scope, results, checked_at_epoch_ms, message, error)
    } else {
        BackendUpdateResult::checked(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            Some(DNF_METADATA_NOTE.to_owned()),
        )
    }
}

fn update_record_for_application(
    application: &InstalledApplication,
    upgrades: &[DnfPackageUpdate],
) -> (UpdateRecord, bool) {
    let (Some(package_name), Some(architecture)) = (
        application.package_name.as_deref(),
        application.architecture.as_deref(),
    ) else {
        return (
            record(
                application,
                UpdateAvailability::Unknown,
                None,
                None,
                Some(update_error(
                    UpdateErrorCode::MissingMetadata,
                    "RPM package name or architecture is missing; the update cannot be matched safely.",
                )),
            ),
            true,
        );
    };
    match upgrades
        .iter()
        .find(|update| update.name == package_name && update.arch == architecture)
    {
        Some(update) => (
            record(
                application,
                UpdateAvailability::Available,
                Some(without_zero_epoch(&update.evr).to_owned()),
                update.repository.clone(),
                None,
            ),
            false,
        ),
        None => (
            record(application, UpdateAvailability::UpToDate, None, None, None),
            false,
        ),
    }
}

fn visible_desktop_entries() -> (Vec<(PathBuf, desktop_entry::DesktopEntry)>, Vec<String>) {
    let locale = std::env::var("LC_MESSAGES")
        .or_else(|_| std::env::var("LANG"))
        .ok()
        .map(|value| {
            value
                .split(['.', '@'])
                .next()
                .unwrap_or_default()
                .to_owned()
        });
    let mut entries = Vec::new();
    let mut errors = Vec::new();

    for directory in ["/usr/share/applications", "/usr/local/share/applications"] {
        let paths = match std::fs::read_dir(directory) {
            Ok(paths) => paths,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                errors.push(format!("could not read {directory}: {error}"));
                continue;
            }
        };

        for item in paths {
            let item = match item {
                Ok(item) => item,
                Err(error) => {
                    errors.push(format!("could not enumerate {directory}: {error}"));
                    continue;
                }
            };
            let path = item.path();
            if path
                .extension()
                .map_or(true, |extension| extension != "desktop")
            {
                continue;
            }
            match std::fs::read_to_string(&path) {
                Ok(contents) => {
                    if let Some(entry) = desktop_entry::parse(&path, &contents, locale.as_deref()) {
                        entries.push((path, entry));
                    }
                }
                Err(error) => errors.push(format!(
                    "could not read desktop entry {}: {error}",
                    path.display()
                )),
            }
        }
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    (entries, errors)
}

async fn package_for_file(
    path: &Path,
) -> Result<
    Option<(
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<u64>,
    )>,
    String,
> {
    let mut arguments = string_arguments(&["-qf", "--qf", RPM_QUERY_FORMAT]);
    arguments.push(OsString::from(path.as_os_str()));
    let result = output("rpm", &arguments, RPM_TIMEOUT)
        .await
        .map_err(command_error)?;
    if !result.status.success() {
        let error = output_error(&result);
        if error.contains("is not owned by any package") {
            return Ok(None);
        }
        return Err(format!(
            "RPM ownership query failed for {}: {error}",
            path.display()
        ));
    }

    let metadata = String::from_utf8_lossy(&result.stdout);
    let Some((name, version, architecture, publisher, size)) = metadata
        .trim_end()
        .split_once('\t')
        .and_then(|(name, rest)| {
            let mut fields = rest.splitn(4, '\t');
            Some((
                name,
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            ))
        })
    else {
        return Err(format!(
            "RPM returned malformed ownership metadata for {}",
            path.display()
        ));
    };

    if name.is_empty() {
        return Err(format!(
            "RPM returned an empty package name for {}",
            path.display()
        ));
    }

    Ok(Some((
        name.to_owned(),
        optional_metadata(without_zero_epoch(version)),
        optional_metadata(architecture),
        optional_metadata(publisher),
        size.trim().parse::<u64>().ok(),
    )))
}

/// Some packages set epoch 0 explicitly, which RPM prints as `0:1.0-1` while
/// PackageKit and DNF print `1.0-1`. Both mean the same version.
pub(crate) fn without_zero_epoch(evr: &str) -> &str {
    evr.strip_prefix("0:").unwrap_or(evr)
}

fn optional_metadata(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value == "(none)" {
        None
    } else {
        Some(value.to_owned())
    }
}

fn command_error(error: CommandError) -> String {
    match error {
        CommandError::Unavailable(message) | CommandError::Failed(message) => message,
    }
}

fn summarize_errors(errors: Vec<String>) -> String {
    errors.into_iter().take(5).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn application(package_name: Option<&str>, architecture: Option<&str>) -> InstalledApplication {
        InstalledApplication::read_only(
            "rpm:example:/usr/share/applications/example.desktop".to_owned(),
            "Example".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                application_identifier: Some("example.desktop".to_owned()),
                package_name: package_name.map(str::to_owned),
                architecture: architecture.map(str::to_owned),
                version: Some("1.0".to_owned()),
                ..ApplicationMetadata::default()
            },
        )
    }

    #[test]
    fn notices_a_repository_waiting_for_its_signing_key() {
        assert!(asked_to_import_a_key(
            b"Importing OpenPGP key 0x62E492D6:\nIs this ok [y/N]: "
        ));
        assert!(!asked_to_import_a_key(
            b"Updating and loading repositories:"
        ));
    }

    #[test]
    fn drops_only_a_zero_epoch() {
        assert_eq!(without_zero_epoch("0:1.1.2-1"), "1.1.2-1");
        assert_eq!(without_zero_epoch("1:3.8.4.1-1.fc44"), "1:3.8.4.1-1.fc44");
        assert_eq!(without_zero_epoch("10:2.0-1"), "10:2.0-1");
        assert_eq!(without_zero_epoch("2.0-1"), "2.0-1");
    }

    #[test]
    fn matches_only_the_same_package_and_architecture() {
        let application = application(Some("example"), Some("x86_64"));
        let upgrades = vec![
            DnfPackageUpdate {
                name: "example".to_owned(),
                arch: "aarch64".to_owned(),
                evr: "2.0".to_owned(),
                repository: None,
            },
            DnfPackageUpdate {
                name: "example".to_owned(),
                arch: "x86_64".to_owned(),
                evr: "2.1-1.fc44".to_owned(),
                repository: Some("updates".to_owned()),
            },
        ];

        let (result, missing_metadata) = update_record_for_application(&application, &upgrades);
        assert!(!missing_metadata);
        assert_eq!(result.status, UpdateAvailability::Available);
        assert_eq!(result.installed_version.as_deref(), Some("1.0"));
        assert_eq!(result.available_version.as_deref(), Some("2.1-1.fc44"));
        assert_eq!(result.available_origin.as_deref(), Some("updates"));
    }

    #[test]
    fn reports_current_and_missing_metadata_distinctly() {
        let current = application(Some("example"), Some("x86_64"));
        let (result, missing_metadata) = update_record_for_application(&current, &[]);
        assert!(!missing_metadata);
        assert_eq!(result.status, UpdateAvailability::UpToDate);

        let missing = application(None, Some("x86_64"));
        let (result, missing_metadata) = update_record_for_application(&missing, &[]);
        assert!(missing_metadata);
        assert_eq!(result.status, UpdateAvailability::Unknown);
        assert_eq!(
            result.error.as_ref().map(|error| &error.code),
            Some(&UpdateErrorCode::MissingMetadata)
        );
    }
}

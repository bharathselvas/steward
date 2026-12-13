use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use futures::future::join_all;
use serde::Deserialize;

use crate::inventory::backends::command::{output, output_error, string_arguments, CommandError};
use crate::inventory::backends::BackendResult;
use crate::inventory::model::{
    ApplicationMetadata, BackendState, InstallationScope, InstallationSource, InstalledApplication,
    InventorySourceStatus, StorageBreakdown, StorageMeasurementStatus, StorageValue,
};
use crate::inventory::updates::{
    inventory_failure, inventory_partial, record, records_with_status, update_error,
    BackendUpdateResult, UpdateAvailability, UpdateError, UpdateErrorCode, UpdateRecord,
};

const FLATPAK_TIMEOUT: Duration = Duration::from_secs(12);
const LOCATION_CONCURRENCY: usize = 8;
const FLATPAK_METADATA_NOTE: &str =
    "Used cached Flatpak remote metadata; freshness was not verified. Runtime updates are excluded.";

#[derive(Debug, Clone, Deserialize)]
struct FlatpakRecord {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    application_id: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    arch: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    origin: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FlatpakUpdateCandidate {
    #[serde(alias = "application", alias = "application_id")]
    application: String,
    arch: String,
    branch: String,
    origin: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    commit: Option<String>,
}

pub(crate) async fn discover_system() -> BackendResult {
    discover_scope(InstallationScope::System).await
}

pub(crate) async fn discover_user() -> BackendResult {
    discover_scope(InstallationScope::User).await
}

pub(crate) async fn check_updates(
    applications: &[&InstalledApplication],
    inventory_status: Option<&InventorySourceStatus>,
    scope: InstallationScope,
    checked_at_epoch_ms: Option<u64>,
) -> BackendUpdateResult {
    let source = InstallationSource::Flatpak;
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
            FLATPAK_METADATA_NOTE,
        ) {
            return result;
        }
        return BackendUpdateResult::checked(
            source,
            scope,
            Vec::new(),
            checked_at_epoch_ms,
            Some(FLATPAK_METADATA_NOTE.to_owned()),
        );
    }

    let scope_flag = match &scope {
        InstallationScope::System => "--system",
        InstallationScope::User => "--user",
        InstallationScope::Unknown => {
            let error = update_error(
                UpdateErrorCode::MissingMetadata,
                "Flatpak installation scope is unknown.",
            );
            return BackendUpdateResult::failed(
                source.clone(),
                scope.clone(),
                records_with_status(
                    applications,
                    UpdateAvailability::Unknown,
                    Some(error.clone()),
                ),
                checked_at_epoch_ms,
                error,
            );
        }
    };

    let mut groups: BTreeMap<String, Vec<&InstalledApplication>> = BTreeMap::new();
    let mut results = Vec::new();
    let mut errors = Vec::new();
    for application in applications {
        match application
            .origin
            .as_deref()
            .filter(|origin| !origin.trim().is_empty())
        {
            Some(origin) => groups
                .entry(origin.to_owned())
                .or_default()
                .push(application),
            None => {
                let error = update_error(
                    UpdateErrorCode::MissingMetadata,
                    "Flatpak origin is missing; the update cannot be matched to a remote.",
                );
                results.push(record(
                    application,
                    UpdateAvailability::CheckFailed,
                    None,
                    None,
                    Some(error.clone()),
                ));
                errors.push(error);
            }
        }
    }

    // A disabled remote is what installing from a local file leaves behind.
    // There is nothing to query, which is not a failed check.
    if !groups.is_empty() {
        let disabled = disabled_remotes(scope_flag).await;
        results.extend(take_local_installations(&mut groups, &disabled));
    }

    let groups = groups.into_iter().collect::<Vec<_>>();
    let mut successful_groups = 0usize;
    for batch in groups.chunks(LOCATION_CONCURRENCY) {
        let queried = join_all(batch.iter().map(|(origin, _)| async move {
            (
                origin.clone(),
                query_updates_for_remote(scope_flag, origin).await,
            )
        }))
        .await;

        for (origin, candidates) in queried {
            let applications_for_origin = groups
                .iter()
                .find(|(candidate_origin, _)| candidate_origin == &origin)
                .map(|(_, applications)| applications.as_slice())
                .unwrap_or_default();
            match candidates {
                Ok(candidates) => {
                    successful_groups += 1;
                    for application in applications_for_origin {
                        let (result, missing_metadata) =
                            update_record_for_application(application, &candidates, &origin);
                        if let Some(error) = &result.error {
                            if missing_metadata {
                                errors.push(error.clone());
                            }
                        }
                        results.push(result);
                    }
                }
                Err(error) => {
                    errors.push(error.clone());
                    let record_status = if error.code == UpdateErrorCode::ToolUnavailable {
                        UpdateAvailability::BackendUnavailable
                    } else {
                        UpdateAvailability::CheckFailed
                    };
                    results.extend(applications_for_origin.iter().map(|application| {
                        record(
                            application,
                            record_status.clone(),
                            None,
                            None,
                            Some(error.clone()),
                        )
                    }));
                }
            }
        }
    }

    let inventory_partial =
        inventory_status.is_some_and(|status| status.state == BackendState::Partial);
    if errors.is_empty() && !inventory_partial {
        BackendUpdateResult::checked(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            Some(FLATPAK_METADATA_NOTE.to_owned()),
        )
    } else {
        let source_error = errors.first().cloned().or_else(|| {
            inventory_status.and_then(|status| {
                status
                    .message
                    .as_ref()
                    .map(|message| update_error(UpdateErrorCode::InventoryFailed, message.clone()))
            })
        });
        let source_status_message = if successful_groups == 0 && !groups.is_empty() {
            "No Flatpak remotes could be checked.".to_owned()
        } else {
            format!("{FLATPAK_METADATA_NOTE} Some applications could not be checked.")
        };
        if successful_groups == 0 && !errors.is_empty() {
            let source_error = source_error.unwrap_or_else(|| {
                update_error(
                    UpdateErrorCode::QueryFailed,
                    "No Flatpak remotes could be checked.",
                )
            });
            if source_error.code == UpdateErrorCode::ToolUnavailable {
                BackendUpdateResult::unavailable(
                    source,
                    scope,
                    results,
                    checked_at_epoch_ms,
                    source_error,
                )
            } else {
                BackendUpdateResult::failed(
                    source,
                    scope,
                    results,
                    checked_at_epoch_ms,
                    source_error,
                )
            }
        } else {
            BackendUpdateResult::partial(
                source,
                scope,
                results,
                checked_at_epoch_ms,
                source_status_message,
                source_error,
            )
        }
    }
}

fn update_record_for_application(
    application: &InstalledApplication,
    candidates: &[FlatpakUpdateCandidate],
    origin: &str,
) -> (UpdateRecord, bool) {
    let (Some(application_id), Some(architecture), Some(branch)) = (
        application.application_identifier.as_deref(),
        application.architecture.as_deref(),
        application.branch.as_deref(),
    ) else {
        return (
            record(
                application,
                UpdateAvailability::Unknown,
                None,
                None,
                Some(update_error(
                    UpdateErrorCode::MissingMetadata,
                    "Flatpak application ID, architecture, or branch is missing.",
                )),
            ),
            true,
        );
    };
    match candidates.iter().find(|candidate| {
        candidate.application == application_id
            && candidate.arch == architecture
            && candidate.branch == branch
            && candidate.origin == origin
    }) {
        Some(candidate) => {
            let mut record = record(
                application,
                UpdateAvailability::Available,
                nonempty(candidate.version.clone()),
                Some(candidate.origin.clone()),
                None,
            );
            record.available_commit = nonempty(candidate.commit.clone());
            (record, false)
        }
        None => (
            record(application, UpdateAvailability::UpToDate, None, None, None),
            false,
        ),
    }
}

/// Remotes that exist but are disabled in this installation. If Flatpak cannot
/// say, the set is empty and every origin is queried as before.
async fn disabled_remotes(scope_flag: &str) -> BTreeSet<String> {
    let args = string_arguments(&[
        "remotes",
        scope_flag,
        "--show-disabled",
        "--columns=name,options",
    ]);
    match output("flatpak", &args, FLATPAK_TIMEOUT).await {
        Ok(result) if result.status.success() => {
            parse_disabled_remotes(&String::from_utf8_lossy(&result.stdout))
        }
        _ => BTreeSet::new(),
    }
}

fn parse_disabled_remotes(listing: &str) -> BTreeSet<String> {
    listing
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(_, options)| options.split(',').any(|option| option.trim() == "disabled"))
        .map(|(name, _)| name.trim().to_owned())
        .collect()
}

/// Removes apps that came from a disabled remote and reports them as having no
/// update source.
fn take_local_installations(
    groups: &mut BTreeMap<String, Vec<&InstalledApplication>>,
    disabled: &BTreeSet<String>,
) -> Vec<UpdateRecord> {
    let error = update_error(
        UpdateErrorCode::UnsupportedMechanism,
        "Installed from a file, so there is no update source.",
    );
    let mut records = Vec::new();
    groups.retain(|origin, applications| {
        if !disabled.contains(origin) {
            return true;
        }
        records.extend(applications.iter().map(|application| {
            record(
                application,
                UpdateAvailability::Unsupported,
                None,
                None,
                Some(error.clone()),
            )
        }));
        false
    });
    records
}

async fn query_updates_for_remote(
    scope_flag: &str,
    origin: &str,
) -> Result<Vec<FlatpakUpdateCandidate>, UpdateError> {
    let columns = "application,version,arch,branch,origin,commit";
    let args = string_arguments(&[
        "remote-ls",
        "--updates",
        "--app",
        "--json",
        &format!("--columns={columns}"),
        scope_flag,
        origin,
    ]);
    let result = output("flatpak", &args, FLATPAK_TIMEOUT)
        .await
        .map_err(|error| match error {
            CommandError::Unavailable(message) => {
                update_error(UpdateErrorCode::ToolUnavailable, message)
            }
            CommandError::Failed(message) => update_error(UpdateErrorCode::QueryFailed, message),
        })?;
    if !result.status.success() {
        return Err(update_error(
            UpdateErrorCode::MetadataUnavailable,
            output_error(&result),
        ));
    }
    if result.stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let candidates: Vec<FlatpakUpdateCandidate> =
        serde_json::from_slice(&result.stdout).map_err(|error| {
            update_error(
                UpdateErrorCode::InvalidResponse,
                format!("Flatpak returned invalid update JSON for {origin}: {error}"),
            )
        })?;
    Ok(candidates)
}

async fn discover_scope(scope: InstallationScope) -> BackendResult {
    let scope_flag = match scope {
        InstallationScope::System => "--system",
        InstallationScope::User => "--user",
        InstallationScope::Unknown => unreachable!("Flatpak scopes are explicit"),
    };
    let arguments = string_arguments(&["list", "--json", "--app", scope_flag]);
    let result = match output("flatpak", &arguments, FLATPAK_TIMEOUT).await {
        Err(CommandError::Unavailable(message)) => {
            return BackendResult::unavailable(InstallationSource::Flatpak, scope, message);
        }
        Err(CommandError::Failed(message)) => {
            return BackendResult::failed(InstallationSource::Flatpak, scope, message);
        }
        Ok(result) if !result.status.success() => {
            return BackendResult::failed(
                InstallationSource::Flatpak,
                scope,
                output_error(&result),
            );
        }
        Ok(result) => result,
    };

    let records: Vec<FlatpakRecord> = match serde_json::from_slice(&result.stdout) {
        Ok(records) => records,
        Err(error) => {
            return BackendResult::failed(
                InstallationSource::Flatpak,
                scope,
                format!("Flatpak returned invalid JSON: {error}"),
            );
        }
    };

    let record_count = records.len();
    let valid_records = records
        .into_iter()
        .filter(|record| {
            record
                .application_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty())
        })
        .collect::<Vec<_>>();
    let skipped = valid_records.len() != record_count;
    let mut applications = Vec::with_capacity(valid_records.len());
    let mut errors = Vec::new();

    for batch in valid_records.chunks(LOCATION_CONCURRENCY) {
        let located = join_all(batch.iter().cloned().map(|record| async move {
            let app_id = record.application_id.as_deref().unwrap_or_default();
            let info_arguments = string_arguments(&["info", "--show-location", scope_flag, app_id]);
            let location = match output("flatpak", &info_arguments, FLATPAK_TIMEOUT).await {
                Ok(result) if result.status.success() => {
                    let location = String::from_utf8_lossy(&result.stdout).trim().to_owned();
                    if location.is_empty() {
                        Err(format!("Flatpak returned no location for {app_id}"))
                    } else {
                        Ok(Some(location))
                    }
                }
                Ok(result) => Err(format!(
                    "could not read location for {app_id}: {}",
                    output_error(&result)
                )),
                Err(error) => Err(format!(
                    "could not read location for {app_id}: {}",
                    command_error(error)
                )),
            };
            let size_arguments = string_arguments(&["info", "--show-size", scope_flag, app_id]);
            let installed_size = match output("flatpak", &size_arguments, FLATPAK_TIMEOUT).await {
                Ok(result) if result.status.success() => String::from_utf8_lossy(&result.stdout)
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| {
                        format!("Flatpak returned an unrecognized installed size for {app_id}.")
                    })
                    .map(Some),
                Ok(result) => Err(format!(
                    "could not read installed size for {app_id}: {}",
                    output_error(&result)
                )),
                Err(error) => Err(format!(
                    "could not read installed size for {app_id}: {}",
                    command_error(error)
                )),
            };
            (record, location, installed_size)
        }))
        .await;

        for (record, location, installed_size) in located {
            let app_id = record.application_id.as_deref().unwrap_or_default();
            let location = match location {
                Ok(location) => location,
                Err(error) => {
                    errors.push(error);
                    None
                }
            };
            let scope_name = match scope {
                InstallationScope::System => "system",
                InstallationScope::User => "user",
                InstallationScope::Unknown => "unknown",
            };
            let branch = nonempty(record.branch);
            let architecture = nonempty(record.arch);
            let mut storage = StorageBreakdown::default();
            match installed_size {
                Ok(Some(bytes)) => {
                    storage.application_owned = StorageValue {
                        bytes: Some(bytes),
                        status: StorageMeasurementStatus::Estimated,
                        explanation: Some(
                            "Flatpak-reported app-ref size; shared runtimes and user data are excluded."
                                .to_owned(),
                        ),
                    };
                }
                Ok(None) => {}
                Err(error) => {
                    storage.application_owned = StorageValue::unknown(error);
                }
            }
            let installation_id = format!(
                "flatpak:{scope_name}:{app_id}:{}:{}",
                architecture.as_deref().unwrap_or(""),
                branch.as_deref().unwrap_or("")
            );
            applications.push(InstalledApplication::read_only(
                installation_id,
                nonempty(record.name).unwrap_or_else(|| app_id.to_owned()),
                InstallationSource::Flatpak,
                scope.clone(),
                ApplicationMetadata {
                    application_identifier: Some(app_id.to_owned()),
                    version: nonempty(record.version),
                    architecture,
                    installation_location: location,
                    origin: nonempty(record.origin),
                    branch,
                    storage: Some(storage),
                    ..ApplicationMetadata::default()
                },
            ));
        }
    }

    if skipped {
        errors.push("Flatpak omitted applications without an application ID".to_owned());
    }
    match (applications.is_empty(), errors.is_empty()) {
        (false, true) | (true, true) => {
            BackendResult::available(InstallationSource::Flatpak, scope, applications)
        }
        (_, false) => BackendResult::partial(
            InstallationSource::Flatpak,
            scope,
            applications,
            errors.into_iter().take(5).collect::<Vec<_>>().join("; "),
        ),
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

fn command_error(error: CommandError) -> String {
    match error {
        CommandError::Unavailable(message) | CommandError::Failed(message) => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_from_a_disabled_remote_have_no_update_source_and_are_not_queried() {
        let disabled =
            parse_disabled_remotes("flathub\tsystem\nbundle-origin\tuser,disabled,no-gpg-verify\n");
        assert_eq!(disabled, BTreeSet::from(["bundle-origin".to_owned()]));

        let application = application(InstallationScope::User);
        let mut groups = BTreeMap::from([
            ("bundle-origin".to_owned(), vec![&application]),
            ("flathub".to_owned(), vec![&application]),
        ]);
        let records = take_local_installations(&mut groups, &disabled);

        assert_eq!(groups.keys().collect::<Vec<_>>(), ["flathub"]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, UpdateAvailability::Unsupported);
    }

    fn application(scope: InstallationScope) -> InstalledApplication {
        let scope_name = match scope {
            InstallationScope::User => "user",
            InstallationScope::System => "system",
            InstallationScope::Unknown => "unknown",
        };
        InstalledApplication::read_only(
            format!("flatpak:{scope_name}:org.example.App:x86_64:stable"),
            "Example".to_owned(),
            InstallationSource::Flatpak,
            scope,
            ApplicationMetadata {
                application_identifier: Some("org.example.App".to_owned()),
                version: Some("1.0".to_owned()),
                architecture: Some("x86_64".to_owned()),
                origin: Some("flathub".to_owned()),
                branch: Some("stable".to_owned()),
                ..ApplicationMetadata::default()
            },
        )
    }

    #[test]
    fn flatpak_records_allow_missing_optional_metadata() {
        let records: Vec<FlatpakRecord> =
            serde_json::from_str(r#"[{"name":"Sample App","application_id":"org.example.App"}]"#)
                .expect("valid Flatpak JSON");

        assert_eq!(records.len(), 1);
        assert_eq!(
            records[0].application_id.as_deref(),
            Some("org.example.App")
        );
        assert_eq!(records[0].version, None);
        assert_eq!(records[0].origin, None);
    }

    #[test]
    fn matches_candidate_by_app_arch_branch_and_origin() {
        let application = application(InstallationScope::User);
        let candidates = vec![
            FlatpakUpdateCandidate {
                application: "org.example.App".to_owned(),
                arch: "aarch64".to_owned(),
                branch: "stable".to_owned(),
                origin: "flathub".to_owned(),
                version: Some("2.0".to_owned()),
                commit: Some("a".repeat(64)),
            },
            FlatpakUpdateCandidate {
                application: "org.example.App".to_owned(),
                arch: "x86_64".to_owned(),
                branch: "stable".to_owned(),
                origin: "flathub".to_owned(),
                version: Some("2.1".to_owned()),
                commit: Some("b".repeat(64)),
            },
        ];

        let (result, missing_metadata) =
            update_record_for_application(&application, &candidates, "flathub");
        assert!(!missing_metadata);
        assert_eq!(result.status, UpdateAvailability::Available);
        assert_eq!(result.scope, InstallationScope::User);
        assert_eq!(result.available_version.as_deref(), Some("2.1"));
    }

    #[test]
    fn does_not_match_candidates_from_another_origin() {
        let application = application(InstallationScope::System);
        let candidates = vec![FlatpakUpdateCandidate {
            application: "org.example.App".to_owned(),
            arch: "x86_64".to_owned(),
            branch: "stable".to_owned(),
            origin: "another-remote".to_owned(),
            version: Some("2.0".to_owned()),
            commit: Some("c".repeat(64)),
        }];

        let (result, missing_metadata) =
            update_record_for_application(&application, &candidates, "flathub");
        assert!(!missing_metadata);
        assert_eq!(result.status, UpdateAvailability::UpToDate);
        assert_eq!(result.scope, InstallationScope::System);
    }
}

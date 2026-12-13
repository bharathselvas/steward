use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::inventory::backends;
use crate::inventory::model::{
    BackendState, InstallationScope, InstallationSource, InstalledApplication, InventorySnapshot,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateAvailability {
    Available,
    UpToDate,
    Unknown,
    Unsupported,
    BackendUnavailable,
    CheckFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateCheckStatus {
    Checked,
    Partial,
    Unavailable,
    Failed,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateTargetKind {
    Application,
    Runtime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateErrorCode {
    ToolUnavailable,
    QueryFailed,
    InvalidResponse,
    MetadataUnavailable,
    MissingMetadata,
    UnsupportedMechanism,
    InventoryFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateError {
    pub code: UpdateErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub installation_id: String,
    pub application_identifier: Option<String>,
    pub package_name: Option<String>,
    pub display_name: String,
    pub source: InstallationSource,
    pub scope: InstallationScope,
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
    pub available_revision: Option<String>,
    pub available_commit: Option<String>,
    pub architecture: Option<String>,
    pub available_origin: Option<String>,
    pub target_kind: UpdateTargetKind,
    pub status: UpdateAvailability,
    pub error: Option<UpdateError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSourceStatus {
    pub source: InstallationSource,
    pub scope: InstallationScope,
    pub status: UpdateCheckStatus,
    pub checked_at_epoch_ms: Option<u64>,
    pub message: Option<String>,
    pub error: Option<UpdateError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSnapshot {
    pub checked_at_epoch_ms: Option<u64>,
    pub results: Vec<UpdateRecord>,
    pub sources: Vec<UpdateSourceStatus>,
}

pub(crate) struct BackendUpdateResult {
    pub results: Vec<UpdateRecord>,
    pub source: UpdateSourceStatus,
}

impl BackendUpdateResult {
    pub(crate) fn checked(
        source: InstallationSource,
        scope: InstallationScope,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        message: Option<String>,
    ) -> Self {
        Self::new(
            source,
            scope,
            UpdateCheckStatus::Checked,
            results,
            checked_at_epoch_ms,
            message,
            None,
        )
    }

    pub(crate) fn partial(
        source: InstallationSource,
        scope: InstallationScope,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        message: String,
        error: Option<UpdateError>,
    ) -> Self {
        Self::new(
            source,
            scope,
            UpdateCheckStatus::Partial,
            results,
            checked_at_epoch_ms,
            Some(message),
            error,
        )
    }

    pub(crate) fn unavailable(
        source: InstallationSource,
        scope: InstallationScope,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        error: UpdateError,
    ) -> Self {
        Self::new(
            source,
            scope,
            UpdateCheckStatus::Unavailable,
            results,
            checked_at_epoch_ms,
            None,
            Some(error),
        )
    }

    pub(crate) fn failed(
        source: InstallationSource,
        scope: InstallationScope,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        error: UpdateError,
    ) -> Self {
        Self::new(
            source,
            scope,
            UpdateCheckStatus::Failed,
            results,
            checked_at_epoch_ms,
            None,
            Some(error),
        )
    }

    pub(crate) fn unsupported(
        source: InstallationSource,
        scope: InstallationScope,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        message: String,
    ) -> Self {
        Self::new(
            source,
            scope,
            UpdateCheckStatus::Unsupported,
            results,
            checked_at_epoch_ms,
            Some(message),
            Some(UpdateError {
                code: UpdateErrorCode::UnsupportedMechanism,
                message: "No verified update-check mechanism is registered.".to_owned(),
            }),
        )
    }

    fn new(
        source: InstallationSource,
        scope: InstallationScope,
        status: UpdateCheckStatus,
        results: Vec<UpdateRecord>,
        checked_at_epoch_ms: Option<u64>,
        message: Option<String>,
        error: Option<UpdateError>,
    ) -> Self {
        Self {
            results,
            source: UpdateSourceStatus {
                source,
                scope,
                status,
                checked_at_epoch_ms,
                message,
                error,
            },
        }
    }
}

pub async fn check_for_updates() -> UpdateSnapshot {
    let inventory = crate::inventory::discover().await;
    check_for_updates_with_inventory(inventory).await
}

pub(crate) async fn check_for_updates_with_inventory(
    inventory: InventorySnapshot,
) -> UpdateSnapshot {
    let checked_at_epoch_ms = timestamp_epoch_ms();
    let backends = check_backends(&inventory, checked_at_epoch_ms).await;
    assemble(inventory, backends, checked_at_epoch_ms)
}

async fn check_backends(
    inventory: &InventorySnapshot,
    checked_at_epoch_ms: Option<u64>,
) -> Vec<BackendUpdateResult> {
    let rpm_apps = applications_for(inventory, &InstallationSource::Rpm, None);
    let flatpak_system_apps = applications_for(
        inventory,
        &InstallationSource::Flatpak,
        Some(&InstallationScope::System),
    );
    let flatpak_user_apps = applications_for(
        inventory,
        &InstallationSource::Flatpak,
        Some(&InstallationScope::User),
    );
    let snap_apps = applications_for(inventory, &InstallationSource::Snap, None);
    let appimage_apps = applications_for(inventory, &InstallationSource::AppImage, None);

    let rpm_status = inventory_status(
        inventory,
        &InstallationSource::Rpm,
        &InstallationScope::System,
    );
    let flatpak_system_status = inventory_status(
        inventory,
        &InstallationSource::Flatpak,
        &InstallationScope::System,
    );
    let flatpak_user_status = inventory_status(
        inventory,
        &InstallationSource::Flatpak,
        &InstallationScope::User,
    );
    let snap_status = inventory_status(
        inventory,
        &InstallationSource::Snap,
        &InstallationScope::System,
    );
    let appimage_status = inventory_status(
        inventory,
        &InstallationSource::AppImage,
        &InstallationScope::Unknown,
    );

    let (rpm, flatpak_system, flatpak_user, snap) = futures::join!(
        backends::rpm::check_updates(&rpm_apps, rpm_status, checked_at_epoch_ms),
        backends::flatpak::check_updates(
            &flatpak_system_apps,
            flatpak_system_status,
            InstallationScope::System,
            checked_at_epoch_ms,
        ),
        backends::flatpak::check_updates(
            &flatpak_user_apps,
            flatpak_user_status,
            InstallationScope::User,
            checked_at_epoch_ms,
        ),
        backends::snap::check_updates(&snap_apps, snap_status, checked_at_epoch_ms),
    );
    let appimage =
        backends::appimage::check_updates(&appimage_apps, appimage_status, checked_at_epoch_ms);

    vec![rpm, flatpak_system, flatpak_user, snap, appimage]
}

fn applications_for<'a>(
    inventory: &'a InventorySnapshot,
    source: &InstallationSource,
    scope: Option<&InstallationScope>,
) -> Vec<&'a InstalledApplication> {
    inventory
        .applications
        .iter()
        .filter(|application| {
            &application.source == source && scope.map_or(true, |scope| &application.scope == scope)
        })
        .collect()
}

fn inventory_status<'a>(
    inventory: &'a InventorySnapshot,
    source: &InstallationSource,
    scope: &InstallationScope,
) -> Option<&'a crate::inventory::model::InventorySourceStatus> {
    inventory
        .sources
        .iter()
        .find(|status| &status.source == source && &status.scope == scope)
}

fn assemble(
    inventory: InventorySnapshot,
    mut backends: Vec<BackendUpdateResult>,
    checked_at_epoch_ms: Option<u64>,
) -> UpdateSnapshot {
    let mut results = Vec::new();
    let mut sources = Vec::with_capacity(backends.len());

    for mut backend in backends.drain(..) {
        results.append(&mut backend.results);
        sources.push(backend.source);
    }
    results.sort_by(|left, right| {
        source_sort_key(&left.source)
            .cmp(&source_sort_key(&right.source))
            .then_with(|| scope_sort_key(&left.scope).cmp(&scope_sort_key(&right.scope)))
            .then_with(|| left.display_name.cmp(&right.display_name))
            .then_with(|| left.installation_id.cmp(&right.installation_id))
    });

    debug_assert!(
        results.iter().all(|result| inventory
            .applications
            .iter()
            .any(|application| application.installation_id == result.installation_id)),
        "update results must refer to discovered installations"
    );

    UpdateSnapshot {
        checked_at_epoch_ms,
        results,
        sources,
    }
}

fn source_sort_key(source: &InstallationSource) -> u8 {
    match source {
        InstallationSource::Rpm => 0,
        InstallationSource::Flatpak => 1,
        InstallationSource::Snap => 2,
        InstallationSource::AppImage => 3,
    }
}

fn scope_sort_key(scope: &InstallationScope) -> u8 {
    match scope {
        InstallationScope::System => 0,
        InstallationScope::User => 1,
        InstallationScope::Unknown => 2,
    }
}

pub(crate) fn timestamp_epoch_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
}

pub(crate) fn record(
    application: &InstalledApplication,
    status: UpdateAvailability,
    available_version: Option<String>,
    available_origin: Option<String>,
    error: Option<UpdateError>,
) -> UpdateRecord {
    UpdateRecord {
        installation_id: application.installation_id.clone(),
        application_identifier: application.application_identifier.clone(),
        package_name: application.package_name.clone(),
        display_name: application.display_name.clone(),
        source: application.source.clone(),
        scope: application.scope.clone(),
        installed_version: application.version.clone(),
        available_version,
        available_revision: None,
        available_commit: None,
        architecture: application.architecture.clone(),
        available_origin,
        target_kind: UpdateTargetKind::Application,
        status,
        error,
    }
}

pub(crate) fn records_with_status(
    applications: &[&InstalledApplication],
    status: UpdateAvailability,
    error: Option<UpdateError>,
) -> Vec<UpdateRecord> {
    applications
        .iter()
        .map(|application| record(application, status.clone(), None, None, error.clone()))
        .collect()
}

pub(crate) fn update_error(code: UpdateErrorCode, message: impl Into<String>) -> UpdateError {
    UpdateError {
        code,
        message: message.into(),
    }
}

pub(crate) fn inventory_failure(
    source: InstallationSource,
    scope: InstallationScope,
    applications: &[&InstalledApplication],
    inventory_status: Option<&crate::inventory::model::InventorySourceStatus>,
    checked_at_epoch_ms: Option<u64>,
) -> Option<BackendUpdateResult> {
    let inventory_status = inventory_status?;
    let (update_status, record_status, code) = match &inventory_status.state {
        BackendState::Available | BackendState::Partial => return None,
        BackendState::Unavailable => (
            UpdateCheckStatus::Unavailable,
            UpdateAvailability::BackendUnavailable,
            UpdateErrorCode::ToolUnavailable,
        ),
        BackendState::Failed => (
            UpdateCheckStatus::Failed,
            UpdateAvailability::CheckFailed,
            UpdateErrorCode::InventoryFailed,
        ),
    };
    let error = update_error(
        code,
        inventory_status
            .message
            .clone()
            .unwrap_or_else(|| "Inventory backend did not return results.".to_owned()),
    );
    let results = records_with_status(applications, record_status, Some(error.clone()));
    Some(match update_status {
        UpdateCheckStatus::Unavailable => {
            BackendUpdateResult::unavailable(source, scope, results, checked_at_epoch_ms, error)
        }
        _ => BackendUpdateResult::failed(source, scope, results, checked_at_epoch_ms, error),
    })
}

pub(crate) fn inventory_partial(
    source: InstallationSource,
    scope: InstallationScope,
    inventory_status: Option<&crate::inventory::model::InventorySourceStatus>,
    checked_at_epoch_ms: Option<u64>,
    message: &str,
) -> Option<BackendUpdateResult> {
    let inventory_status = inventory_status?;
    if inventory_status.state != BackendState::Partial {
        return None;
    }
    let detail = inventory_status
        .message
        .clone()
        .unwrap_or_else(|| "Inventory discovery returned partial results.".to_owned());
    let error = update_error(UpdateErrorCode::InventoryFailed, detail.clone());
    Some(BackendUpdateResult::partial(
        source,
        scope,
        Vec::new(),
        checked_at_epoch_ms,
        format!("{message} {detail}"),
        Some(error),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{ApplicationMetadata, InventorySourceStatus};

    fn application(
        installation_id: &str,
        source: InstallationSource,
        scope: InstallationScope,
    ) -> InstalledApplication {
        InstalledApplication::read_only(
            installation_id.to_owned(),
            "Same application".to_owned(),
            source,
            scope,
            ApplicationMetadata {
                application_identifier: Some("org.example.App".to_owned()),
                version: Some("1.0".to_owned()),
                ..ApplicationMetadata::default()
            },
        )
    }

    #[test]
    fn aggregation_keeps_partial_failures_and_distinct_installations() {
        let rpm = application(
            "rpm:example:/usr/share/applications/example.desktop",
            InstallationSource::Rpm,
            InstallationScope::System,
        );
        let flatpak = application(
            "flatpak:user:org.example.App:x86_64:stable",
            InstallationSource::Flatpak,
            InstallationScope::User,
        );
        let rpm_result = record(
            &rpm,
            UpdateAvailability::Available,
            Some("2.0".to_owned()),
            None,
            None,
        );
        let flatpak_error = update_error(UpdateErrorCode::MetadataUnavailable, "remote disabled");
        let flatpak_result = record(
            &flatpak,
            UpdateAvailability::CheckFailed,
            None,
            None,
            Some(flatpak_error.clone()),
        );
        let snapshot = InventorySnapshot {
            applications: vec![rpm.clone(), flatpak.clone()],
            sources: Vec::new(),
        };

        let updates = assemble(
            snapshot,
            vec![
                BackendUpdateResult::checked(
                    InstallationSource::Rpm,
                    InstallationScope::System,
                    vec![rpm_result],
                    Some(123),
                    None,
                ),
                BackendUpdateResult::partial(
                    InstallationSource::Flatpak,
                    InstallationScope::User,
                    vec![flatpak_result],
                    Some(123),
                    "One remote failed".to_owned(),
                    Some(flatpak_error),
                ),
            ],
            Some(123),
        );

        assert_eq!(updates.results.len(), 2);
        assert_ne!(
            updates.results[0].installation_id,
            updates.results[1].installation_id
        );
        assert!(updates.results.iter().any(|result| {
            result.installation_id == rpm.installation_id
                && result.status == UpdateAvailability::Available
        }));
        assert!(updates.results.iter().any(|result| {
            result.installation_id == flatpak.installation_id
                && result.status == UpdateAvailability::CheckFailed
                && result.error.is_some()
        }));
        assert_eq!(updates.sources.len(), 2);
        assert!(updates
            .sources
            .iter()
            .any(|source| source.status == UpdateCheckStatus::Partial));
    }

    #[test]
    fn unavailable_inventory_is_not_reported_as_up_to_date() {
        let status = InventorySourceStatus {
            source: InstallationSource::Snap,
            scope: InstallationScope::System,
            state: BackendState::Unavailable,
            application_count: 0,
            message: Some("snapd is unavailable".to_owned()),
        };

        let result = inventory_failure(
            InstallationSource::Snap,
            InstallationScope::System,
            &[],
            Some(&status),
            Some(123),
        )
        .expect("unavailable inventory must stop update checking");

        assert_eq!(result.source.status, UpdateCheckStatus::Unavailable);
        assert!(result.results.is_empty());
        assert_eq!(
            result.source.error.as_ref().map(|error| &error.code),
            Some(&UpdateErrorCode::ToolUnavailable)
        );
    }

    #[test]
    fn empty_partial_inventory_is_not_reported_as_a_successful_empty_check() {
        let status = InventorySourceStatus {
            source: InstallationSource::Rpm,
            scope: InstallationScope::System,
            state: BackendState::Partial,
            application_count: 0,
            message: Some("desktop entries could not all be inspected".to_owned()),
        };

        let result = inventory_partial(
            InstallationSource::Rpm,
            InstallationScope::System,
            Some(&status),
            Some(123),
            "Cached DNF metadata.",
        )
        .expect("partial inventory must remain visible");

        assert_eq!(result.source.status, UpdateCheckStatus::Partial);
        assert!(result.results.is_empty());
        assert!(result
            .source
            .message
            .as_deref()
            .is_some_and(|message| message.contains("desktop entries")));
    }
}

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;

use crate::inventory::backends::BackendResult;
use crate::inventory::model::{
    ApplicationMetadata, BackendState, InstallationScope, InstallationSource, InstalledApplication,
    InventorySourceStatus,
};
use crate::inventory::updates::{
    inventory_failure, inventory_partial, record, records_with_status, update_error,
    BackendUpdateResult, UpdateAvailability, UpdateErrorCode, UpdateRecord,
};

const SNAP_SOCKET: &str = "/run/snapd.socket";
const SNAP_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct SnapEnvelope {
    #[serde(default, rename = "status-code")]
    status_code: u16,
    result: Value,
}

#[derive(Debug, Deserialize)]
struct SnapRecord {
    name: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default, rename = "type")]
    snap_type: Option<String>,
    #[serde(default)]
    apps: Vec<SnapApp>,
    #[serde(default)]
    architecture: Option<String>,
    #[serde(default, rename = "tracking-channel")]
    tracking_channel: Option<String>,
    #[serde(default, rename = "mount-dir")]
    mount_dir: Option<String>,
    #[serde(default)]
    publisher: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct SnapApp {
    name: String,
    #[serde(default, rename = "common-id")]
    common_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SnapUpdateCandidate {
    name: String,
    #[serde(default)]
    version: Option<String>,
}

pub(crate) async fn discover() -> BackendResult {
    let source = InstallationSource::Snap;
    let scope = InstallationScope::System;
    let response = match request_enabled_snaps().await {
        Ok(response) => response,
        Err(SnapRequestError::Unavailable(message)) => {
            return BackendResult::unavailable(source, scope, message);
        }
        Err(SnapRequestError::Failed(message)) => {
            return BackendResult::failed(source, scope, message);
        }
    };

    let envelope: SnapEnvelope = match serde_json::from_slice(&response) {
        Ok(envelope) => envelope,
        Err(error) => {
            return BackendResult::failed(
                source,
                scope,
                format!("snapd returned invalid JSON: {error}"),
            );
        }
    };
    if !(200..300).contains(&envelope.status_code) {
        return BackendResult::failed(
            source,
            scope,
            format!("snapd returned API status {}", envelope.status_code),
        );
    }

    let snaps: Vec<SnapRecord> = match serde_json::from_value(envelope.result) {
        Ok(snaps) => snaps,
        Err(error) => {
            return BackendResult::failed(
                source,
                scope,
                format!("snapd returned an invalid snap list: {error}"),
            );
        }
    };

    let mut applications = Vec::new();
    for snap in snaps {
        if snap.snap_type.as_deref() != Some("app")
            || snap
                .status
                .as_deref()
                .is_some_and(|status| status != "active")
            || snap.apps.is_empty()
        {
            continue;
        }
        let title = nonempty(snap.title).unwrap_or_else(|| snap.name.clone());
        let publisher = publisher_name(snap.publisher);
        let app_count = snap.apps.len();
        for app in snap.apps {
            let app_name = app.name;
            let app_id =
                nonempty(app.common_id).unwrap_or_else(|| format!("{}:{app_name}", snap.name));
            let display_name = if app_count == 1 {
                title.clone()
            } else {
                format!("{title} ({app_name})")
            };
            applications.push(InstalledApplication::read_only(
                format!("snap:{}:{app_name}", snap.name),
                display_name,
                InstallationSource::Snap,
                InstallationScope::System,
                ApplicationMetadata {
                    application_identifier: Some(app_id),
                    package_name: Some(snap.name.clone()),
                    version: nonempty(snap.version.clone()),
                    architecture: nonempty(snap.architecture.clone()),
                    installation_location: nonempty(snap.mount_dir.clone()),
                    publisher: publisher.clone(),
                    branch: nonempty(snap.tracking_channel.clone()),
                    ..ApplicationMetadata::default()
                },
            ));
        }
    }

    BackendResult::available(source, scope, applications)
}

pub(crate) async fn check_updates(
    applications: &[&InstalledApplication],
    inventory_status: Option<&InventorySourceStatus>,
    checked_at_epoch_ms: Option<u64>,
) -> BackendUpdateResult {
    let source = InstallationSource::Snap;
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
            "Snap inventory was incomplete.",
        ) {
            return result;
        }
        return BackendUpdateResult::checked(
            source,
            scope,
            Vec::new(),
            checked_at_epoch_ms,
            Some("No installed Snap applications require a check.".to_owned()),
        );
    }

    let response = match request("/v2/find?select=refresh").await {
        Ok(response) => response,
        Err(SnapRequestError::Unavailable(message)) => {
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
        Err(SnapRequestError::Failed(message)) => {
            let error = update_error(UpdateErrorCode::QueryFailed, message);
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
    let envelope: SnapEnvelope = match serde_json::from_slice(&response) {
        Ok(envelope) => envelope,
        Err(error) => {
            let error = update_error(
                UpdateErrorCode::InvalidResponse,
                format!("snapd returned invalid update JSON: {error}"),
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
    if !(200..300).contains(&envelope.status_code) {
        let error = update_error(
            UpdateErrorCode::QueryFailed,
            format!("snapd returned API status {}", envelope.status_code),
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
    let candidates: Vec<SnapUpdateCandidate> = match serde_json::from_value(envelope.result) {
        Ok(candidates) => candidates,
        Err(error) => {
            let error = update_error(
                UpdateErrorCode::InvalidResponse,
                format!("snapd returned an invalid refresh-candidate list: {error}"),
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

    let mut missing_package_name = false;
    let results = applications
        .iter()
        .map(|application| {
            let (result, missing_metadata) =
                update_record_for_application(application, &candidates);
            missing_package_name |= missing_metadata;
            result
        })
        .collect();
    if missing_package_name {
        BackendUpdateResult::partial(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            "One or more Snap applications lack a package identity.".to_owned(),
            Some(update_error(
                UpdateErrorCode::MissingMetadata,
                "A Snap application could not be matched by package name.",
            )),
        )
    } else if let Some(status) =
        inventory_status.filter(|status| status.state == BackendState::Partial)
    {
        let detail = status
            .message
            .clone()
            .unwrap_or_else(|| "Snap inventory returned partial results.".to_owned());
        BackendUpdateResult::partial(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            format!(
                "Checked snapd's read-only refresh-candidate API. Inventory was partial: {detail}"
            ),
            Some(update_error(UpdateErrorCode::InventoryFailed, detail)),
        )
    } else {
        BackendUpdateResult::checked(
            source,
            scope,
            results,
            checked_at_epoch_ms,
            Some("Checked snapd's read-only refresh-candidate API.".to_owned()),
        )
    }
}

fn update_record_for_application(
    application: &InstalledApplication,
    candidates: &[SnapUpdateCandidate],
) -> (UpdateRecord, bool) {
    let Some(package_name) = application.package_name.as_deref() else {
        return (
            record(
                application,
                UpdateAvailability::Unknown,
                None,
                None,
                Some(update_error(
                    UpdateErrorCode::MissingMetadata,
                    "Snap package name is missing; the update cannot be matched safely.",
                )),
            ),
            true,
        );
    };
    match candidates
        .iter()
        .find(|candidate| candidate.name == package_name)
    {
        Some(candidate) => (
            record(
                application,
                UpdateAvailability::Available,
                nonempty(candidate.version.clone()),
                None,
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

#[derive(Debug)]
enum SnapRequestError {
    Unavailable(String),
    Failed(String),
}

async fn request_enabled_snaps() -> Result<Vec<u8>, SnapRequestError> {
    request("/v2/snaps?select=enabled").await
}

async fn request(path: &str) -> Result<Vec<u8>, SnapRequestError> {
    timeout(SNAP_TIMEOUT, async {
        let mut stream = match UnixStream::connect(SNAP_SOCKET).await {
            Ok(stream) => stream,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Err(SnapRequestError::Unavailable(format!(
                    "snapd is unavailable: {error}"
                )));
            }
            Err(error) => {
                return Err(SnapRequestError::Failed(format!(
                    "could not connect to snapd: {error}"
                )));
            }
        };

        stream
            .write_all(
                format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .map_err(|error| SnapRequestError::Failed(format!("could not query snapd: {error}")))?;

        let mut response = Vec::new();
        stream
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut response)
            .await
            .map_err(|error| {
                SnapRequestError::Failed(format!("could not read snapd response: {error}"))
            })?;
        if response.len() > MAX_RESPONSE_BYTES {
            return Err(SnapRequestError::Failed(
                "snapd response exceeded the 16 MiB safety limit".to_owned(),
            ));
        }
        parse_http_response(&response)
    })
    .await
    .map_err(|_| SnapRequestError::Failed("snapd request timed out".to_owned()))?
}

fn parse_http_response(response: &[u8]) -> Result<Vec<u8>, SnapRequestError> {
    let separator = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| SnapRequestError::Failed("snapd returned malformed HTTP".to_owned()))?;
    let headers = String::from_utf8_lossy(&response[..separator]);
    let status_line = headers.lines().next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|status| status.parse::<u16>().ok())
        .ok_or_else(|| {
            SnapRequestError::Failed("snapd returned malformed HTTP status".to_owned())
        })?;
    if !(200..300).contains(&status) {
        return Err(SnapRequestError::Failed(format!(
            "snapd HTTP request failed with status {status}"
        )));
    }

    let body = &response[separator + 4..];
    if headers.lines().any(|line| {
        line.to_ascii_lowercase()
            .starts_with("transfer-encoding: chunked")
    }) {
        decode_chunked(body)
    } else {
        Ok(body.to_vec())
    }
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>, SnapRequestError> {
    let mut decoded = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| SnapRequestError::Failed("malformed chunked response".to_owned()))?;
        let size = std::str::from_utf8(&body[..line_end])
            .ok()
            .and_then(|value| value.split(';').next())
            .and_then(|value| usize::from_str_radix(value.trim(), 16).ok())
            .ok_or_else(|| SnapRequestError::Failed("invalid HTTP chunk size".to_owned()))?;
        body = &body[line_end + 2..];
        if size == 0 {
            return Ok(decoded);
        }
        if decoded.len().saturating_add(size) > MAX_RESPONSE_BYTES || body.len() < size + 2 {
            return Err(SnapRequestError::Failed(
                "invalid or oversized chunked response".to_owned(),
            ));
        }
        decoded.extend_from_slice(&body[..size]);
        if &body[size..size + 2] != b"\r\n" {
            return Err(SnapRequestError::Failed(
                "malformed chunk terminator".to_owned(),
            ));
        }
        body = &body[size + 2..];
    }
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

fn publisher_name(value: Option<Value>) -> Option<String> {
    match value? {
        Value::String(value) => nonempty(Some(value)),
        Value::Object(object) => ["display-name", "username"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_str))
            .map(str::to_owned)
            .and_then(|value| nonempty(Some(value))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn application(installation_id: &str, package_name: Option<&str>) -> InstalledApplication {
        InstalledApplication::read_only(
            installation_id.to_owned(),
            "Example".to_owned(),
            InstallationSource::Snap,
            InstallationScope::System,
            ApplicationMetadata {
                application_identifier: Some("example".to_owned()),
                package_name: package_name.map(str::to_owned),
                version: Some("1.0".to_owned()),
                ..ApplicationMetadata::default()
            },
        )
    }

    #[test]
    fn decodes_chunked_snapd_response() {
        let response =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        assert_eq!(
            parse_http_response(response).expect("valid HTTP response"),
            b"hello"
        );
    }

    #[test]
    fn preserves_missing_snap_metadata() {
        let snap: SnapRecord = serde_json::from_str(
            r#"{"name":"example","type":"app","status":"active","apps":[{"name":"example"}]}"#,
        )
        .expect("valid snap record");
        assert_eq!(snap.version, None);
        assert_eq!(snap.architecture, None);
        assert_eq!(snap.apps[0].common_id, None);
    }

    #[test]
    fn matches_refresh_candidates_by_snap_name_without_merging_installations() {
        let first = application("snap:example:editor", Some("example"));
        let second = application("snap:example:viewer", Some("example"));
        let candidates = vec![SnapUpdateCandidate {
            name: "example".to_owned(),
            version: Some("2.0".to_owned()),
        }];

        let (first_result, _) = update_record_for_application(&first, &candidates);
        let (second_result, _) = update_record_for_application(&second, &candidates);
        assert_eq!(first_result.status, UpdateAvailability::Available);
        assert_eq!(second_result.status, UpdateAvailability::Available);
        assert_eq!(first_result.available_version.as_deref(), Some("2.0"));
        assert_ne!(first_result.installation_id, second_result.installation_id);
    }

    #[test]
    fn missing_snap_name_is_unknown_not_up_to_date() {
        let application = application("snap:unknown:app", None);
        let (result, missing_metadata) = update_record_for_application(&application, &[]);
        assert!(missing_metadata);
        assert_eq!(result.status, UpdateAvailability::Unknown);
    }
}

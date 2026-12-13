use std::collections::{BTreeMap, HashSet};
use std::process::{Command, Output};

use rust_lib_steward::inventory::{
    check_for_updates, discover, InstallationScope, InstallationSource, InventorySnapshot,
    UpdateAvailability, UpdateCheckStatus, UpdateSnapshot,
};
use serde_json::Value;

#[test]
#[ignore = "reads the live system; run with: cargo test -- --ignored"]
fn live_update_checks_match_read_only_native_interfaces() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    let inventory = runtime.block_on(discover());
    let first_check = runtime.block_on(check_for_updates());
    let second_check = runtime.block_on(check_for_updates());

    for source in &first_check.sources {
        println!(
            "update source {:?} {:?}: {:?}; message={:?}; error={:?}",
            source.source,
            source.scope,
            source.status,
            source.message,
            source.error.as_ref().map(|error| &error.message)
        );
    }
    for result in &first_check.results {
        println!(
            "application {} {:?} {:?}: {:?}; error={:?}",
            result.display_name,
            result.source,
            result.scope,
            result.status,
            result.error.as_ref().map(|error| &error.message)
        );
    }

    assert_eq!(first_check.sources.len(), 5);
    assert!(first_check.checked_at_epoch_ms.is_some());
    let inventory_ids = inventory
        .applications
        .iter()
        .map(|application| application.installation_id.as_str())
        .collect::<HashSet<_>>();
    let first_result_ids = first_check
        .results
        .iter()
        .map(|result| result.installation_id.as_str())
        .collect::<HashSet<_>>();
    let second_result_ids = second_check
        .results
        .iter()
        .map(|result| result.installation_id.as_str())
        .collect::<HashSet<_>>();
    assert_eq!(first_result_ids, second_result_ids);
    for snapshot in [&first_check, &second_check] {
        let result_ids = snapshot
            .results
            .iter()
            .map(|result| result.installation_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            result_ids.iter().copied().collect::<HashSet<_>>().len(),
            result_ids.len(),
            "each installation should have one update result per check"
        );
        assert!(
            result_ids
                .iter()
                .all(|installation_id| inventory_ids.contains(installation_id)),
            "update checks must only refer to discovered installations"
        );
    }

    verify_rpm_updates(&inventory, &first_check);
    verify_flatpak_updates(&inventory, &first_check);
    verify_snap_updates(&inventory, &first_check);
    verify_appimage_unsupported(&first_check);
}

fn verify_rpm_updates(inventory: &InventorySnapshot, updates: &UpdateSnapshot) {
    let status = source_status(updates, InstallationSource::Rpm, InstallationScope::System);
    let native = match Command::new("dnf5")
        .args(["check-upgrade", "--json", "--assumeno"])
        .output()
    {
        Ok(output) if output.status.success() || output.status.code() == Some(100) => output,
        Ok(_) | Err(_) => {
            assert!(matches!(
                status.status,
                UpdateCheckStatus::Unavailable | UpdateCheckStatus::Failed
            ));
            return;
        }
    };
    let native: Value = serde_json::from_slice(&native.stdout).expect("DNF5 emits update JSON");
    // DNF omits the key entirely when there is nothing to upgrade.
    let candidates = native["upgrades"].as_array().cloned().unwrap_or_default();

    for result in updates
        .results
        .iter()
        .filter(|result| result.source == InstallationSource::Rpm)
    {
        let application = inventory
            .applications
            .iter()
            .find(|application| application.installation_id == result.installation_id)
            .expect("RPM update result refers to an installed application");
        let (Some(package_name), Some(architecture)) = (
            application.package_name.as_deref(),
            application.architecture.as_deref(),
        ) else {
            assert_eq!(result.status, UpdateAvailability::Unknown);
            continue;
        };
        let candidate = candidates.iter().find(|candidate| {
            candidate["name"] == package_name && candidate["arch"] == architecture
        });
        match result.status {
            UpdateAvailability::Available => {
                assert!(
                    !candidate.is_none(),
                    "DNF5 candidate must match the RPM result"
                );
                assert_eq!(
                    result.available_version.as_deref(),
                    candidate.and_then(|candidate| candidate["evr"].as_str())
                );
            }
            UpdateAvailability::UpToDate => {
                assert!(candidate.is_none(), "no DNF5 candidate should match");
            }
            UpdateAvailability::Unknown
            | UpdateAvailability::Unsupported
            | UpdateAvailability::BackendUnavailable
            | UpdateAvailability::CheckFailed => {}
        }
    }
}

fn verify_flatpak_updates(inventory: &InventorySnapshot, updates: &UpdateSnapshot) {
    let applications = inventory
        .applications
        .iter()
        .filter(|application| application.source == InstallationSource::Flatpak)
        .collect::<Vec<_>>();
    let mut groups: BTreeMap<(u8, String), Vec<_>> = BTreeMap::new();
    for application in &applications {
        if let Some(origin) = application.origin.clone() {
            groups
                .entry((scope_sort_key(&application.scope), origin))
                .or_default()
                .push(*application);
        }
    }

    for ((scope_key, origin), applications) in groups {
        let scope_flag = match scope_key {
            0 => "--system",
            1 => "--user",
            _ => {
                panic!("Flatpak inventory must identify installation scope")
            }
        };
        let args = [
            "remote-ls",
            "--updates",
            "--app",
            "--cached",
            "--json",
            "--columns=application,version,arch,branch,origin",
            scope_flag,
            origin.as_str(),
        ];
        let native = Command::new("flatpak").args(args).output();
        let native = match native {
            Ok(output) if output.status.success() => Some(parse_json_list(&output)),
            _ => None,
        };

        for application in applications {
            let result = updates
                .results
                .iter()
                .find(|result| result.installation_id == application.installation_id)
                .expect("each Flatpak installation has an update result");
            match &native {
                // A disabled remote (an install from a file) is reported as
                // unsupported; any other failed query as a failed check.
                None => assert!(
                    matches!(
                        result.status,
                        UpdateAvailability::CheckFailed | UpdateAvailability::Unsupported
                    ),
                    "failed remote query must not become up-to-date"
                ),
                Some(candidates) => {
                    let candidate = candidates.iter().find(|candidate| {
                        let candidate_application = candidate["application"]
                            .as_str()
                            .or_else(|| candidate["application_id"].as_str())
                            .unwrap_or_default();
                        candidate_application
                            == application
                                .application_identifier
                                .as_deref()
                                .unwrap_or_default()
                            && candidate["arch"]
                                == application.architecture.as_deref().unwrap_or_default()
                            && candidate["branch"]
                                == application.branch.as_deref().unwrap_or_default()
                            && candidate["origin"] == origin
                    });
                    match result.status {
                        UpdateAvailability::Available => {
                            assert!(candidate.is_some());
                            if let Some(version) =
                                candidate.and_then(|value| value["version"].as_str())
                            {
                                assert_eq!(result.available_version.as_deref(), Some(version));
                            }
                        }
                        UpdateAvailability::UpToDate => assert!(candidate.is_none()),
                        UpdateAvailability::Unknown
                        | UpdateAvailability::Unsupported
                        | UpdateAvailability::BackendUnavailable
                        | UpdateAvailability::CheckFailed => {}
                    }
                }
            }
        }
    }

    for application in applications
        .iter()
        .filter(|application| application.origin.is_none())
    {
        let result = updates
            .results
            .iter()
            .find(|result| result.installation_id == application.installation_id)
            .expect("each Flatpak installation has an update result");
        assert_eq!(result.status, UpdateAvailability::CheckFailed);
    }
}

fn verify_snap_updates(inventory: &InventorySnapshot, updates: &UpdateSnapshot) {
    let status = source_status(updates, InstallationSource::Snap, InstallationScope::System);
    let native = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--unix-socket",
            "/run/snapd.socket",
            "http://localhost/v2/find?select=refresh",
        ])
        .output();
    let candidates = match native {
        Ok(output) if output.status.success() => {
            let response: Value = serde_json::from_slice(&output.stdout).expect("snapd emits JSON");
            Some(
                response["result"]
                    .as_array()
                    .expect("snapd refresh result is an array")
                    .clone(),
            )
        }
        _ => {
            assert!(matches!(
                status.status,
                UpdateCheckStatus::Unavailable | UpdateCheckStatus::Failed
            ));
            None
        }
    };

    for result in updates
        .results
        .iter()
        .filter(|result| result.source == InstallationSource::Snap)
    {
        let application = inventory
            .applications
            .iter()
            .find(|application| application.installation_id == result.installation_id)
            .expect("Snap update result refers to an installed application");
        let Some(candidates) = &candidates else {
            continue;
        };
        let package_name = application.package_name.as_deref().unwrap_or_default();
        let candidate = candidates
            .iter()
            .find(|candidate| candidate["name"] == package_name);
        match result.status {
            UpdateAvailability::Available => {
                assert!(candidate.is_some());
                if let Some(version) = candidate.and_then(|value| value["version"].as_str()) {
                    assert_eq!(result.available_version.as_deref(), Some(version));
                }
            }
            UpdateAvailability::UpToDate => assert!(candidate.is_none()),
            UpdateAvailability::Unknown
            | UpdateAvailability::Unsupported
            | UpdateAvailability::BackendUnavailable
            | UpdateAvailability::CheckFailed => {}
        }
    }
}

fn verify_appimage_unsupported(updates: &UpdateSnapshot) {
    let status = source_status(
        updates,
        InstallationSource::AppImage,
        InstallationScope::Unknown,
    );
    assert_eq!(status.status, UpdateCheckStatus::Unsupported);
    assert!(updates.results.iter().all(|result| {
        result.source != InstallationSource::AppImage
            || result.status == UpdateAvailability::Unsupported
    }));
}

fn source_status(
    updates: &UpdateSnapshot,
    source: InstallationSource,
    scope: InstallationScope,
) -> &rust_lib_steward::inventory::UpdateSourceStatus {
    updates
        .sources
        .iter()
        .find(|status| status.source == source && status.scope == scope)
        .expect("update checks include a status for each backend scope")
}

fn scope_sort_key(scope: &InstallationScope) -> u8 {
    match scope {
        InstallationScope::System => 0,
        InstallationScope::User => 1,
        InstallationScope::Unknown => 2,
    }
}

fn parse_json_list(output: &Output) -> Vec<Value> {
    if output.stdout.iter().all(u8::is_ascii_whitespace) {
        Vec::new()
    } else {
        serde_json::from_slice(&output.stdout).expect("Flatpak emits JSON candidate lists")
    }
}

use std::process::Command;
use std::{io::Read, path::Path};

use rust_lib_steward::inventory::{
    discover, BackendState, InstallationScope, InstallationSource, InventorySnapshot,
};
use serde_json::Value;

#[test]
#[ignore = "reads the live system; run with: cargo test -- --ignored"]
fn live_inventory_matches_read_only_system_interfaces() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    let inventory = runtime.block_on(discover());

    assert_eq!(inventory.sources.len(), 5);
    assert_eq!(
        inventory
            .applications
            .iter()
            .map(|application| &application.installation_id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        inventory.applications.len(),
        "distinct installations must keep distinct identities"
    );
    assert!(inventory.applications.iter().all(|application| {
        !application.management.can_update
            // Only user-owned AppImages are marked removable at discovery.
            && (!application.management.can_uninstall
                || application.source == InstallationSource::AppImage)
    }));

    verify_rpm_packages(&inventory);
    verify_flatpak_counts(&inventory, InstallationScope::System, "--system");
    verify_flatpak_counts(&inventory, InstallationScope::User, "--user");
    verify_snap_count(&inventory);
    verify_appimage_files(&inventory);
}

fn verify_rpm_packages(inventory: &InventorySnapshot) {
    for application in inventory
        .applications
        .iter()
        .filter(|application| application.source == InstallationSource::Rpm)
    {
        let package_name = application
            .package_name
            .as_deref()
            .expect("RPM application should preserve its owning package");
        let query = Command::new("rpm")
            .args(["-q", "--qf", "%{NAME}", package_name])
            .output()
            .expect("RPM is available when it returned applications");
        assert!(
            query.status.success(),
            "RPM package {package_name} is installed"
        );
        assert_eq!(String::from_utf8_lossy(&query.stdout).trim(), package_name);
    }
}

fn verify_flatpak_counts(
    inventory: &InventorySnapshot,
    scope: InstallationScope,
    scope_flag: &str,
) {
    let native = Command::new("flatpak")
        .args(["list", "--json", "--app", scope_flag])
        .output();
    let Ok(native) = native else {
        return;
    };
    if !native.status.success() {
        return;
    }
    let applications: Vec<Value> =
        serde_json::from_slice(&native.stdout).expect("Flatpak emits JSON inventory");
    let expected_count = applications
        .iter()
        .filter(|application| {
            application
                .get("application_id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.is_empty())
        })
        .count() as u32;
    let backend = inventory
        .sources
        .iter()
        .find(|source| source.source == InstallationSource::Flatpak && source.scope == scope)
        .expect("inventory reports each Flatpak scope");
    assert_eq!(backend.application_count, expected_count);
    assert!(matches!(
        backend.state,
        BackendState::Available | BackendState::Partial
    ));
}

fn verify_snap_count(inventory: &InventorySnapshot) {
    let socket = "/run/snapd.socket";
    if !std::path::Path::new(socket).exists() {
        return;
    }
    let native = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--fail",
            "--unix-socket",
            socket,
            "http://localhost/v2/snaps?select=enabled",
        ])
        .output();
    let Ok(native) = native else {
        return;
    };
    if !native.status.success() {
        return;
    }

    let response: Value = serde_json::from_slice(&native.stdout).expect("snapd emits JSON");
    let expected_count = response["result"]
        .as_array()
        .expect("snapd result is an array")
        .iter()
        .filter(|snap| snap["type"] == "app" && snap["status"] == "active")
        .filter_map(|snap| snap["apps"].as_array())
        .map(Vec::len)
        .sum::<usize>() as u32;
    let backend = inventory
        .sources
        .iter()
        .find(|source| source.source == InstallationSource::Snap)
        .expect("inventory reports Snap availability");
    assert_eq!(backend.application_count, expected_count);
}

fn verify_appimage_files(inventory: &InventorySnapshot) {
    for application in inventory
        .applications
        .iter()
        .filter(|application| application.source == InstallationSource::AppImage)
    {
        let path = application
            .installation_location
            .as_deref()
            .expect("registered AppImage has an executable path");
        let mut file =
            std::fs::File::open(Path::new(path)).expect("registered AppImage is readable");
        let mut header = [0; 11];
        file.read_exact(&mut header)
            .expect("registered AppImage has a complete header");
        assert!(
            &header[8..11] == b"AI\x01" || &header[8..11] == b"AI\x02",
            "{path} has AppImage magic"
        );
    }
}

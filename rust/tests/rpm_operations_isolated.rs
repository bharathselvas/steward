use std::ffi::OsString;
use std::path::PathBuf;

use rust_lib_steward::inventory::InstallationSource;
use rust_lib_steward::operations::{
    confirm_operation, execute_operation, operation_history, preview_operation, OperationOutcome,
    OperationState, OperationType, PackageChangeKind, PreviewStatus,
};

struct IsolatedHistory {
    previous_data_home: Option<OsString>,
    previous_config_home: Option<OsString>,
    root: PathBuf,
}

impl IsolatedHistory {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("steward-rpm-live-{}-{nonce:x}", std::process::id()));
        std::fs::create_dir_all(&root).expect("create isolated RPM test data");
        let previous_data_home = std::env::var_os("XDG_DATA_HOME");
        let previous_config_home = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_DATA_HOME", root.join("data"));
        std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
        Self {
            previous_data_home,
            previous_config_home,
            root,
        }
    }

    fn config_home(&self) -> PathBuf {
        self.root.join("config")
    }
}

impl Drop for IsolatedHistory {
    fn drop(&mut self) {
        restore_env("XDG_DATA_HOME", self.previous_data_home.take());
        restore_env("XDG_CONFIG_HOME", self.previous_config_home.take());
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn restore_env(name: &str, value: Option<OsString>) {
    if let Some(value) = value {
        std::env::set_var(name, value);
    } else {
        std::env::remove_var(name);
    }
}

#[tokio::test]
#[ignore = "destructive transaction test: requires a disposable Fedora 44 VM RPM fixture"]
async fn isolated_rpm_update_and_uninstall_preserve_user_data_and_history() {
    assert_eq!(
        std::env::var("STEWARD_RPM_FIXTURE_ACK").as_deref(),
        Ok("disposable-vm"),
        "set STEWARD_RPM_FIXTURE_ACK=disposable-vm only inside the disposable test VM"
    );
    let package_name = std::env::var("STEWARD_RPM_FIXTURE_PACKAGE")
        .expect("set the installed disposable RPM package name");
    assert!(
        package_name.starts_with("steward-rpm-fixture"),
        "the test refuses to operate on packages outside the fixture namespace"
    );
    let isolated_history = IsolatedHistory::new();
    let marker = isolated_history
        .config_home()
        .join("steward-rpm-fixture/user-data-marker");
    std::fs::create_dir_all(marker.parent().expect("marker parent"))
        .expect("create isolated user configuration directory");
    std::fs::write(&marker, "Steward must not remove user data\n")
        .expect("write preservation marker");

    let inventory = rust_lib_steward::inventory::discover().await;
    let targets = inventory
        .applications
        .iter()
        .filter(|application| {
            application.source == InstallationSource::Rpm
                && application.package_name.as_deref() == Some(package_name.as_str())
        })
        .collect::<Vec<_>>();
    assert_eq!(
        targets.len(),
        1,
        "the disposable fixture must own exactly one discovered desktop application"
    );
    let installation_id = targets[0].installation_id.clone();
    let initial_version = targets[0].version.clone().expect("installed RPM version");

    let update_preview = preview_operation(installation_id.clone(), OperationType::Update).await;
    assert_eq!(
        update_preview.preview_status,
        PreviewStatus::Complete,
        "update preview failed: {update_preview:#?}"
    );
    assert_eq!(update_preview.state, OperationState::AwaitingConfirmation);
    assert_eq!(
        update_preview.target.installed_version,
        Some(initial_version)
    );
    assert!(
        update_preview
            .affected_packages
            .iter()
            .any(|package| { package.is_target && package.change == PackageChangeKind::Update }),
        "update plan must include the selected RPM"
    );
    assert!(
        update_preview
            .affected_packages
            .iter()
            .all(|package| package.change != PackageChangeKind::Remove),
        "update plan must not remove packages"
    );
    assert!(
        update_preview
            .affected_packages
            .iter()
            .all(|package| package.is_target),
        "fixture update must not affect unrelated packages"
    );
    let update_candidate = update_preview
        .target
        .proposed_version
        .clone()
        .expect("PackageKit candidate version");
    let confirmation = confirm_operation(update_preview.operation_id.value.clone());
    assert!(confirmation.error.is_none());
    let update_result = execute_operation(update_preview.operation_id.value.clone()).await;
    assert_eq!(update_result.state, OperationState::Completed);
    assert_eq!(
        update_result.result.as_ref().map(|result| &result.outcome),
        Some(&OperationOutcome::Succeeded)
    );
    assert_eq!(
        update_result.target.proposed_version,
        Some(update_candidate.clone())
    );

    let updated_inventory = rust_lib_steward::inventory::discover().await;
    let updated_application = updated_inventory
        .applications
        .iter()
        .find(|application| application.installation_id == installation_id)
        .expect("fixture remains installed after update");
    assert_eq!(
        updated_application.version.as_deref(),
        Some(update_candidate.as_str())
    );

    let uninstall_preview =
        preview_operation(installation_id.clone(), OperationType::Uninstall).await;
    assert_eq!(
        uninstall_preview.preview_status,
        PreviewStatus::Complete,
        "uninstall preview failed: {uninstall_preview:#?}"
    );
    assert!(
        uninstall_preview
            .affected_packages
            .iter()
            .all(|package| package.is_target && package.change == PackageChangeKind::Remove),
        "uninstall preview must be limited to the exact fixture package"
    );
    let confirmation = confirm_operation(uninstall_preview.operation_id.value.clone());
    assert!(confirmation.error.is_none());
    let uninstall_result = execute_operation(uninstall_preview.operation_id.value.clone()).await;
    assert_eq!(uninstall_result.state, OperationState::Completed);
    assert_eq!(
        uninstall_result
            .result
            .as_ref()
            .map(|result| &result.outcome),
        Some(&OperationOutcome::Succeeded)
    );
    assert!(!rust_lib_steward::inventory::discover()
        .await
        .applications
        .iter()
        .any(|application| application.installation_id == installation_id));
    assert_eq!(
        std::fs::read_to_string(marker).expect("preserved user-data marker"),
        "Steward must not remove user data\n"
    );

    let history = operation_history(100);
    assert!(history.error.is_none());
    assert_eq!(history.entries.len(), 2);
    assert!(history.entries.iter().all(|entry| {
        entry.state == OperationState::Completed
            && entry.outcome == Some(OperationOutcome::Succeeded)
    }));
}

#[tokio::test]
#[ignore = "live DNF5/PackageKit verification: requires a disposable Fedora 44 RPM fixture"]
async fn rpm_preview_does_not_apply_the_fixture_transaction() {
    assert_eq!(
        std::env::var("STEWARD_RPM_FIXTURE_ACK").as_deref(),
        Ok("disposable-vm"),
        "set STEWARD_RPM_FIXTURE_ACK=disposable-vm only inside the disposable test environment"
    );
    let package_name = std::env::var("STEWARD_RPM_FIXTURE_PACKAGE")
        .expect("set the installed disposable RPM package name");
    assert!(
        package_name.starts_with("steward-rpm-fixture"),
        "the test refuses to operate on packages outside the fixture namespace"
    );
    let _isolated_history = IsolatedHistory::new();

    let inventory = rust_lib_steward::inventory::discover().await;
    let target = inventory
        .applications
        .iter()
        .find(|application| {
            application.source == InstallationSource::Rpm
                && application.package_name.as_deref() == Some(package_name.as_str())
        })
        .expect("the fixture must be discovered as an installed application");
    let installation_id = target.installation_id.clone();
    let installed_version = target.version.clone().expect("installed RPM version");
    let preview = preview_operation(installation_id.clone(), OperationType::Update).await;
    assert_eq!(
        preview.preview_status,
        PreviewStatus::Complete,
        "update preview failed: {preview:#?}"
    );
    assert_eq!(preview.state, OperationState::AwaitingConfirmation);

    let after_preview = rust_lib_steward::inventory::discover()
        .await
        .applications
        .into_iter()
        .find(|application| application.installation_id == installation_id)
        .expect("fixture remains installed after preview");
    assert_eq!(
        after_preview.version.as_deref(),
        Some(installed_version.as_str()),
        "a simulated PackageKit preview must not modify installed RPM state"
    );
}

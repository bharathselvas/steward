use std::ffi::OsString;
use std::path::PathBuf;

use rust_lib_steward::inventory::model::{InstallationScope, InstallationSource};
use rust_lib_steward::operations::{
    confirm_operation, execute_operation, preview_operation, OperationState, OperationType,
    PreviewStatus,
};

struct IsolatedEnvironment {
    original_home: Option<OsString>,
    original_xdg_data_home: Option<OsString>,
    original_flatpak_user_dir: Option<OsString>,
    base: PathBuf,
}

impl IsolatedEnvironment {
    fn new() -> Self {
        let base = PathBuf::from("/tmp/steward-flatpak-m3c-20261119");
        let original_home = std::env::var_os("HOME");
        let original_xdg_data_home = std::env::var_os("XDG_DATA_HOME");
        let original_flatpak_user_dir = std::env::var_os("FLATPAK_USER_DIR");
        std::env::set_var("HOME", base.join("xdg-home"));
        std::env::set_var("XDG_DATA_HOME", base.join("xdg-data"));
        std::env::set_var("FLATPAK_USER_DIR", base.join("xdg-data/flatpak"));
        std::fs::create_dir_all(base.join("xdg-home")).expect("isolated HOME");
        std::fs::create_dir_all(base.join("xdg-data")).expect("isolated XDG data");
        Self {
            original_home,
            original_xdg_data_home,
            original_flatpak_user_dir,
            base,
        }
    }
}

impl Drop for IsolatedEnvironment {
    fn drop(&mut self) {
        restore_env("HOME", self.original_home.take());
        restore_env("XDG_DATA_HOME", self.original_xdg_data_home.take());
        restore_env("FLATPAK_USER_DIR", self.original_flatpak_user_dir.take());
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
#[ignore = "reads the live system; run with: cargo test -- --ignored"]
async fn isolated_flatpak_update_and_uninstall_preserve_app_data() {
    let environment = IsolatedEnvironment::new();
    if !environment.base.join("repo").is_dir()
        || !environment.base.join("xdg-data/flatpak").is_dir()
    {
        eprintln!(
            "Skipping disposable Flatpak operation test: fixture {} is unavailable",
            environment.base.display()
        );
        return;
    }
    reset_isolated_fixture_to_v1(&environment);
    std::fs::create_dir_all(
        environment
            .base
            .join("xdg-home/.var/app/org.steward.TestApp"),
    )
    .expect("create test app data directory");
    std::fs::write(
        environment
            .base
            .join("xdg-home/.var/app/org.steward.TestApp/preserve-marker"),
        "must survive uninstall\n",
    )
    .expect("create data preservation marker");

    let inventory = rust_lib_steward::inventory::discover().await;
    let application = inventory
        .applications
        .iter()
        .find(|application| {
            application.source == InstallationSource::Flatpak
                && application.scope == InstallationScope::User
                && application.application_identifier.as_deref() == Some("org.steward.TestApp")
        })
        .expect("isolated fixture application must be visible");

    let update_preview =
        preview_operation(application.installation_id.clone(), OperationType::Update).await;
    println!(
        "Update preview: state={:?}, status={:?}, error={:?}",
        update_preview.state, update_preview.preview_status, update_preview.error
    );
    assert_eq!(update_preview.preview_status, PreviewStatus::Incomplete);
    assert_eq!(update_preview.state, OperationState::AwaitingConfirmation);
    assert_eq!(
        update_preview.target.application_identifier.as_deref(),
        Some("org.steward.TestApp")
    );
    assert_eq!(update_preview.target.scope, Some(InstallationScope::User));

    let confirmed = confirm_operation(update_preview.operation_id.value.clone());
    assert!(confirmed.error.is_none());
    let updated = execute_operation(update_preview.operation_id.value.clone()).await;
    assert_eq!(updated.state, OperationState::Completed);
    assert_eq!(
        updated.result.as_ref().map(|result| &result.outcome),
        Some(&rust_lib_steward::operations::OperationOutcome::Succeeded)
    );

    let inventory = rust_lib_steward::inventory::discover().await;
    let application = inventory
        .applications
        .iter()
        .find(|application| {
            application.source == InstallationSource::Flatpak
                && application.scope == InstallationScope::User
                && application.application_identifier.as_deref() == Some("org.steward.TestApp")
        })
        .expect("fixture must remain installed after update");
    assert_eq!(
        application.installation_id,
        "flatpak:user:org.steward.TestApp:x86_64:stable"
    );

    let uninstall_preview = preview_operation(
        application.installation_id.clone(),
        OperationType::Uninstall,
    )
    .await;
    assert_eq!(uninstall_preview.preview_status, PreviewStatus::Incomplete);
    assert_eq!(
        uninstall_preview.target.scope,
        Some(InstallationScope::User)
    );
    let confirmed = confirm_operation(uninstall_preview.operation_id.value.clone());
    assert!(confirmed.error.is_none());
    let uninstalled = execute_operation(uninstall_preview.operation_id.value.clone()).await;
    assert_eq!(uninstalled.state, OperationState::Completed);

    let inventory = rust_lib_steward::inventory::discover().await;
    assert!(!inventory.applications.iter().any(|application| {
        application.source == InstallationSource::Flatpak
            && application.scope == InstallationScope::User
            && application.application_identifier.as_deref() == Some("org.steward.TestApp")
    }));
    assert_eq!(
        std::fs::read_to_string(
            environment
                .base
                .join("xdg-home/.var/app/org.steward.TestApp/preserve-marker")
        )
        .expect("application data marker"),
        "must survive uninstall\n"
    );
}

fn reset_isolated_fixture_to_v1(environment: &IsolatedEnvironment) {
    let install = std::process::Command::new("/usr/bin/flatpak")
        .args([
            "--user",
            "install",
            "-y",
            "--no-deps",
            "steward-test",
            "org.steward.TestApp//stable",
        ])
        .env("XDG_DATA_HOME", environment.base.join("xdg-data"))
        .env(
            "FLATPAK_USER_DIR",
            environment.base.join("xdg-data/flatpak"),
        )
        .env("HOME", environment.base.join("xdg-home"))
        .stdin(std::process::Stdio::null())
        .output()
        .expect("reset fixture install");
    if !install.status.success()
        && !String::from_utf8_lossy(&install.stderr).contains("already installed")
    {
        panic!(
            "Could not reset isolated fixture install: {}",
            String::from_utf8_lossy(&install.stderr)
        );
    }

    let downgrade = std::process::Command::new("/usr/bin/flatpak")
        .args([
            "--user",
            "update",
            "-y",
            "--no-related",
            "--commit=f2ceb55549d855ebc367a289185c7384814f4726881cbe6dbce56df1128fab7c",
            "org.steward.TestApp",
            "stable",
        ])
        .env("XDG_DATA_HOME", environment.base.join("xdg-data"))
        .env(
            "FLATPAK_USER_DIR",
            environment.base.join("xdg-data/flatpak"),
        )
        .env("HOME", environment.base.join("xdg-home"))
        .stdin(std::process::Stdio::null())
        .output()
        .expect("reset fixture commit");
    assert!(
        downgrade.status.success(),
        "Could not reset isolated fixture to v1: {}",
        String::from_utf8_lossy(&downgrade.stderr)
    );
}

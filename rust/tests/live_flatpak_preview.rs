use std::ffi::OsString;
use std::path::PathBuf;

use rust_lib_steward::inventory::model::{InstallationScope, InstallationSource};
use rust_lib_steward::operations::{
    cancel_operation, preview_operation, OperationState, OperationType, PreviewStatus,
};

struct IsolatedHistory {
    original_data_home: Option<OsString>,
    path: PathBuf,
}

impl IsolatedHistory {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "steward-flatpak-preview-{}-{unique:x}",
            std::process::id()
        ));
        let original_data_home = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", &path);
        Self {
            original_data_home,
            path,
        }
    }
}

impl Drop for IsolatedHistory {
    fn drop(&mut self) {
        if let Some(value) = self.original_data_home.take() {
            std::env::set_var("XDG_DATA_HOME", value);
        } else {
            std::env::remove_var("XDG_DATA_HOME");
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test]
#[ignore = "reads the live system; run with: cargo test -- --ignored"]
async fn live_system_flatpak_uninstall_preview_is_scoped_and_cancellable() {
    let _history = IsolatedHistory::new();
    let inventory = rust_lib_steward::inventory::discover().await;
    let application = inventory
        .applications
        .iter()
        .find(|application| {
            application.source == InstallationSource::Flatpak
                && application.scope == InstallationScope::System
        })
        .expect("Fedora test host should have a system Flatpak application");

    let preview = preview_operation(
        application.installation_id.clone(),
        OperationType::Uninstall,
    )
    .await;

    assert_eq!(
        preview.target.installation.value,
        application.installation_id
    );
    assert_eq!(preview.target.scope, Some(InstallationScope::System));
    assert_eq!(
        preview.target.application_identifier,
        application.application_identifier
    );
    assert_eq!(preview.preview_status, PreviewStatus::Incomplete);
    assert_eq!(preview.state, OperationState::AwaitingConfirmation);
    assert!(preview
        .affected_packages
        .iter()
        .any(|package| package.is_target));
    println!(
        "Read-only Flatpak uninstall preview: {} ({}) / {:?}, {:?}, direct target only",
        preview
            .target
            .display_name
            .as_deref()
            .unwrap_or("unknown application"),
        preview
            .target
            .application_identifier
            .as_deref()
            .unwrap_or("unknown ID"),
        preview.target.scope,
        preview.preview_status
    );

    let discarded = cancel_operation(preview.operation_id.value.clone()).await;
    assert_eq!(discarded.state, Some(OperationState::Cancelled));
    assert!(discarded.error.is_none());
}

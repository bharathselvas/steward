use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use crate::inventory::backends::appimage as inventory_appimage;
use crate::inventory::backends::desktop_entry;
use crate::inventory::model::{
    InstallationScope, InstallationSource, InstalledApplication, InventorySnapshot,
};
use crate::inventory::{self};

use super::model::{
    AuthorizationRequirement, ConfirmationStatus, OperationError, OperationErrorCode,
    OperationOutcome, OperationPreview, OperationResult, OperationState, OperationType,
    OperationWarningCode, PreviewStatus, WarningSeverity,
};
use super::preview;
use super::store::OperationStore;
use super::{progress, timestamp_epoch_ms};

const MAX_DESKTOP_ENTRY_BYTES: u64 = 1024 * 1024;

pub(crate) fn build_preview(
    mut operation: OperationPreview,
    application: &InstalledApplication,
    inventory: &InventorySnapshot,
) -> OperationPreview {
    if operation.operation_type != OperationType::Uninstall {
        return preview::failed_preview_from(
            operation,
            OperationErrorCode::PreviewUnsupported,
            "Automatic AppImage updates are unsupported because no verified updater is registered.",
            PreviewStatus::Unsupported,
        );
    }

    match validate_target(application, inventory) {
        Ok((_, _, fingerprint)) => {
            operation.target.preview_fingerprint = Some(fingerprint);
            operation.state = OperationState::AwaitingConfirmation;
            operation.preview_status = PreviewStatus::Complete;
            operation.confirmation_status = ConfirmationStatus::Pending;
            operation.authorization_requirement = AuthorizationRequirement::NotRequired;
            operation.dependency_effects_complete = true;
            operation.preview_text = Some(format!(
                "Files to remove:\n  AppImage: {}\n  Desktop launcher: {}\n\nUser data, settings, and other files will be preserved.",
                application.installation_location.as_deref().unwrap_or_default(),
                application.backend_identity.as_deref().unwrap_or_default(),
            ));
            operation.warnings.push(preview::warning(
                OperationWarningCode::UserDataRetention,
                WarningSeverity::Information,
                "Only the selected AppImage file and its matching user desktop launcher are removed. Application data and settings are not inspected or deleted.",
            ));
            operation
        }
        Err(error) => {
            let mut failed = preview::failed_preview_from(
                operation,
                error.code,
                &error.message,
                PreviewStatus::Unsupported,
            );
            failed.warnings.push(preview::warning(
                OperationWarningCode::SharedFileRisk,
                WarningSeverity::Caution,
                "Uninstall is disabled unless Steward can prove the AppImage and launcher are a unique, managed user installation.",
            ));
            failed
        }
    }
}

pub(crate) async fn execute(operation_id: String) -> OperationPreview {
    let mut store = match OperationStore::open_default() {
        Ok(store) => store,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let mut operation = match store.begin_execution(&operation_id) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };

    let inventory = inventory::discover().await;
    let application = match inventory
        .applications
        .iter()
        .find(|application| application.installation_id == operation.target.installation.value)
    {
        Some(application) => application,
        None => {
            return finish(
                &mut store,
                operation,
                OperationState::Failed,
                OperationOutcome::Failed,
                "The AppImage installation is no longer present.",
                Some(operation_error(
                    OperationErrorCode::InvalidTarget,
                    "The selected AppImage is no longer present in the current inventory.",
                )),
            );
        }
    };
    let (image_path, launcher_path, fingerprint) = match validate_target(application, &inventory) {
        Ok(target) => target,
        Err(error) => {
            return finish(
                &mut store,
                operation,
                OperationState::Failed,
                OperationOutcome::Failed,
                "The managed AppImage target changed after confirmation.",
                Some(error),
            );
        }
    };
    if operation.target.source != Some(InstallationSource::AppImage)
        || operation.target.scope != Some(InstallationScope::User)
        || operation.target.backend_identity.as_deref()
            != Some(launcher_path.to_string_lossy().as_ref())
        || operation.target.installation.value != application.installation_id
        || operation.target.installed_version != application.version
        || operation.target.preview_fingerprint.as_deref() != Some(&fingerprint)
    {
        return finish(
            &mut store,
            operation,
            OperationState::Failed,
            OperationOutcome::Failed,
            "The AppImage target no longer matches the confirmed preview.",
            Some(operation_error(
                OperationErrorCode::InvalidTarget,
                "The selected AppImage or launcher changed after confirmation; create a new preview.",
            )),
        );
    }

    let update_progress = progress("Removing the selected managed AppImage.");
    operation.progress = Some(update_progress.clone());
    if let Err(error) = store.update_progress(&operation_id, update_progress) {
        return super::flatpak::operation_error_preview(operation_id, error);
    }
    let latest_fingerprint = match validate_target(application, &inventory) {
        Ok((_, _, fingerprint)) => fingerprint,
        Err(error) => {
            return finish(
                &mut store,
                operation,
                OperationState::Failed,
                OperationOutcome::Failed,
                "The AppImage target changed immediately before removal.",
                Some(error),
            );
        }
    };
    if latest_fingerprint != fingerprint {
        return finish(
            &mut store,
            operation,
            OperationState::Failed,
            OperationOutcome::Failed,
            "The AppImage target changed immediately before removal.",
            Some(operation_error(
                OperationErrorCode::InvalidTarget,
                "The AppImage file or launcher changed after validation; no files were removed.",
            )),
        );
    }
    let removal = remove_files(&image_path, &launcher_path);

    operation = match store.begin_verification(operation) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(operation_id, error),
    };
    let image_absent = path_is_absent(&image_path);
    let launcher_absent = path_is_absent(&launcher_path);
    let (state, outcome, message, error) = match (removal, image_absent, launcher_absent) {
        (_, Ok(true), Ok(true)) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "The AppImage and its selected launcher were removed. User data was left untouched.",
            None,
        ),
        (Err(RemovalFailure::Launcher(remove_error)), Ok(true), Ok(false)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The AppImage file was removed, but its launcher remains. Inspect the launcher before retrying.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                &format!("Could not remove the selected desktop launcher: {remove_error}"),
            )),
        ),
        (_, Ok(true), Ok(false)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The AppImage file was removed, but its launcher remains. Inspect the launcher before retrying.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                "The desktop launcher is still present after the removal attempt.",
            )),
        ),
        (Err(RemovalFailure::Image(remove_error)), Ok(false), _) => (
            OperationState::Failed,
            OperationOutcome::Failed,
            "The AppImage file could not be removed.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                &format!("Could not remove the selected AppImage: {remove_error}"),
            )),
        ),
        (_, Err(error), _) | (_, _, Err(error)) => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "Steward could not verify the AppImage removal result.",
            Some(error),
        ),
        _ => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "The AppImage removal result is incomplete; inspect the file and launcher before retrying.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                "The expected AppImage and launcher state was not observed.",
            )),
        ),
    };
    operation.state = state;
    operation.completed_at_epoch_ms = timestamp_epoch_ms();
    operation.error = error.clone();
    operation.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: operation.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    match store.finish(operation.clone()) {
        Ok(operation) => operation,
        Err(error) => super::flatpak::operation_error_preview(operation_id, error),
    }
}

pub(crate) async fn recover_interrupted(
    operation: OperationPreview,
) -> Result<OperationPreview, OperationError> {
    if !matches!(
        operation.state,
        OperationState::Running | OperationState::PartiallyCompleted
    ) {
        return Ok(operation);
    }
    let image_path = operation
        .target
        .installation_location
        .as_deref()
        .map(PathBuf::from);
    let launcher_path = operation
        .target
        .backend_identity
        .as_deref()
        .map(PathBuf::from);
    let (Some(image_path), Some(launcher_path)) = (image_path, launcher_path) else {
        return finish_recovery(
            operation,
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "Steward restarted during AppImage removal and could not recover its exact file targets.",
            Some(operation_error(
                OperationErrorCode::InvalidTarget,
                "The saved AppImage target identity is incomplete.",
            )),
        );
    };
    let inventory = inventory::discover().await;
    let target_present = inventory
        .applications
        .iter()
        .any(|application| application.installation_id == operation.target.installation.value);
    let image_absent = path_is_absent(&image_path);
    let launcher_absent = path_is_absent(&launcher_path);
    let (state, outcome, message, error) = match (target_present, image_absent, launcher_absent) {
        (false, Ok(true), Ok(true)) => (
            OperationState::Completed,
            OperationOutcome::Succeeded,
            "Recovered after restart; the AppImage and its launcher are absent.",
            None,
        ),
        (true, Ok(false), Ok(false)) => (
            OperationState::Failed,
            OperationOutcome::Failed,
            "Recovered after restart; the AppImage and its launcher are still present.",
            None,
        ),
        _ => (
            OperationState::PartiallyCompleted,
            OperationOutcome::Partial,
            "Recovered after restart, but only part of the AppImage removal is reflected on disk.",
            Some(operation_error(
                OperationErrorCode::PreviewFailed,
                "Inspect the AppImage file and launcher before retrying.",
            )),
        ),
    };
    finish_recovery(operation, state, outcome, message, error)
}

#[derive(Debug)]
enum RemovalFailure {
    Image(std::io::Error),
    Launcher(std::io::Error),
}

fn remove_files(image_path: &Path, launcher_path: &Path) -> Result<(), RemovalFailure> {
    std::fs::remove_file(image_path).map_err(RemovalFailure::Image)?;
    std::fs::remove_file(launcher_path).map_err(RemovalFailure::Launcher)
}

fn validate_target(
    application: &InstalledApplication,
    inventory: &InventorySnapshot,
) -> Result<(PathBuf, PathBuf, String), OperationError> {
    validate_target_in_paths(
        application,
        inventory,
        &inventory_appimage::home_directory(),
        &inventory_appimage::user_applications_directory(),
    )
}

fn validate_target_in_paths(
    application: &InstalledApplication,
    inventory: &InventorySnapshot,
    image_root: &Path,
    user_applications_directory: &Path,
) -> Result<(PathBuf, PathBuf, String), OperationError> {
    if application.source != InstallationSource::AppImage
        || application.scope != InstallationScope::User
        || !application.management.can_uninstall
    {
        return Err(operation_error(
            OperationErrorCode::PreviewUnsupported,
            "This AppImage is not a safely managed user installation; uninstall is disabled.",
        ));
    }
    let image_path = application
        .installation_location
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                "The AppImage executable path is missing.",
            )
        })?;
    let launcher_path = application
        .backend_identity
        .as_deref()
        .map(PathBuf::from)
        .ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                "The AppImage desktop launcher path is missing.",
            )
        })?;
    if !image_path.is_absolute()
        || !launcher_path.is_absolute()
        || !inventory_appimage::is_managed_file(&image_path, image_root)
        || !inventory_appimage::is_managed_file(&launcher_path, user_applications_directory)
    {
        return Err(operation_error(
            OperationErrorCode::PreviewUnsupported,
            "The AppImage must be inside your home folder with its own menu entry, and neither file may be a link.",
        ));
    }
    let references = inventory
        .applications
        .iter()
        .filter(|candidate| {
            candidate.installation_location.as_deref()
                == Some(image_path.to_string_lossy().as_ref())
        })
        .count();
    if references != 1 {
        return Err(operation_error(
            OperationErrorCode::PreviewUnsupported,
            "More than one discovered launcher refers to this AppImage; removing the shared file is unsafe.",
        ));
    }
    let metadata = std::fs::symlink_metadata(&image_path).map_err(|error| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            &format!("Could not inspect the selected AppImage: {error}"),
        )
    })?;
    let appimage_magic = inventory_appimage::has_appimage_magic(&image_path)
        .map_err(|message| operation_error(OperationErrorCode::InvalidTarget, &message))?;
    if !metadata.is_file() || !inventory_appimage::is_executable(&metadata) || !appimage_magic {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The selected target is no longer an executable AppImage.",
        ));
    }
    let launcher_contents = read_launcher(&launcher_path)?;
    let entry =
        desktop_entry::parse(&launcher_path, &launcher_contents, None).ok_or_else(|| {
            operation_error(
                OperationErrorCode::InvalidTarget,
                "The selected desktop entry is no longer a visible application launcher.",
            )
        })?;
    if entry.desktop_id
        != application
            .application_identifier
            .as_deref()
            .unwrap_or_default()
        || desktop_entry::first_exec_argument(&entry.exec).as_deref()
            != Some(image_path.to_string_lossy().as_ref())
    {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The desktop launcher no longer points directly to the selected AppImage.",
        ));
    }
    let fingerprint = fingerprint(&image_path, &launcher_path, &launcher_contents)?;
    Ok((image_path, launcher_path, fingerprint))
}

fn read_launcher(path: &Path) -> Result<String, OperationError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|error| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            &format!("Could not inspect the desktop launcher: {error}"),
        )
    })?;
    if metadata.len() > MAX_DESKTOP_ENTRY_BYTES {
        return Err(operation_error(
            OperationErrorCode::InvalidTarget,
            "The desktop launcher exceeds the supported size limit.",
        ));
    }
    std::fs::read_to_string(path).map_err(|error| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            &format!("Could not read the desktop launcher: {error}"),
        )
    })
}

fn fingerprint(
    image_path: &Path,
    launcher_path: &Path,
    launcher_contents: &str,
) -> Result<String, OperationError> {
    use std::os::unix::fs::MetadataExt;

    let image = std::fs::symlink_metadata(image_path).map_err(|error| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            &format!("Could not re-inspect the AppImage: {error}"),
        )
    })?;
    let launcher = std::fs::symlink_metadata(launcher_path).map_err(|error| {
        operation_error(
            OperationErrorCode::InvalidTarget,
            &format!("Could not re-inspect the desktop launcher: {error}"),
        )
    })?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    launcher_contents.hash(&mut hasher);
    Ok(format!(
        "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        image.dev(),
        image.ino(),
        image.len(),
        image.mtime(),
        image.mtime_nsec(),
        image.ctime(),
        image.ctime_nsec(),
        image.mode(),
        image.nlink(),
        launcher.dev(),
        launcher.ino(),
        launcher.len(),
        launcher.mtime(),
        launcher.mtime_nsec(),
        launcher.ctime(),
        launcher.ctime_nsec(),
        hasher.finish()
    ))
}

fn path_is_absent(path: &Path) -> Result<bool, OperationError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(operation_error(
            OperationErrorCode::PreviewFailed,
            &format!("Could not verify {}: {error}", path.display()),
        )),
    }
}

fn finish(
    store: &mut OperationStore,
    operation: OperationPreview,
    state: OperationState,
    outcome: OperationOutcome,
    message: &str,
    error: Option<OperationError>,
) -> OperationPreview {
    let id = operation.operation_id.value.clone();
    let mut operation = match store.begin_verification(operation) {
        Ok(operation) => operation,
        Err(error) => return super::flatpak::operation_error_preview(id, error),
    };
    operation.state = state;
    operation.completed_at_epoch_ms = timestamp_epoch_ms();
    operation.error = error.clone();
    operation.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: operation.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    match store.finish(operation.clone()) {
        Ok(operation) => operation,
        Err(error) => super::flatpak::operation_error_preview(operation.operation_id.value, error),
    }
}

fn finish_recovery(
    operation: OperationPreview,
    state: OperationState,
    outcome: OperationOutcome,
    message: &str,
    error: Option<OperationError>,
) -> Result<OperationPreview, OperationError> {
    let mut store = OperationStore::open_default()?;
    let mut operation = store.begin_verification(operation)?;
    operation.state = state;
    operation.completed_at_epoch_ms = timestamp_epoch_ms();
    operation.error = error.clone();
    operation.result = Some(OperationResult {
        outcome,
        completed_at_epoch_ms: operation.completed_at_epoch_ms,
        message: Some(message.to_owned()),
        error,
    });
    store.finish(operation)
}

fn operation_error(code: OperationErrorCode, message: &str) -> OperationError {
    OperationError {
        code,
        message: message.chars().take(512).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::ApplicationMetadata;

    fn fixture() -> (PathBuf, InstalledApplication, InventorySnapshot) {
        use std::os::unix::fs::PermissionsExt;

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "steward-appimage-operation-{}-{unique}",
            std::process::id()
        ));
        let image_directory = root.join("Applications");
        let user_applications = root.join("data/applications");
        std::fs::create_dir_all(&image_directory).expect("image directory");
        std::fs::create_dir_all(&user_applications).expect("applications directory");
        let image_path = image_directory.join("fixture.AppImage");
        let launcher_path = user_applications.join("fixture.desktop");
        let mut bytes = vec![0; 11];
        bytes[8..11].copy_from_slice(b"AI\x02");
        std::fs::write(&image_path, bytes).expect("test AppImage");
        std::fs::set_permissions(&image_path, std::fs::Permissions::from_mode(0o755))
            .expect("executable permissions");
        std::fs::write(
            &launcher_path,
            format!(
                "[Desktop Entry]\nType=Application\nName=Fixture\nExec={} %U\n",
                image_path.display()
            ),
        )
        .expect("test desktop entry");
        let application = InstalledApplication::read_only(
            format!(
                "appimage:{}:{}",
                image_path.display(),
                launcher_path.display()
            ),
            "Fixture".to_owned(),
            InstallationSource::AppImage,
            InstallationScope::User,
            ApplicationMetadata {
                application_identifier: Some("fixture".to_owned()),
                backend_identity: Some(launcher_path.to_string_lossy().into_owned()),
                installation_location: Some(image_path.to_string_lossy().into_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let mut application = application;
        application.management.can_uninstall = true;
        let inventory = InventorySnapshot {
            applications: vec![application.clone()],
            sources: Vec::new(),
        };
        (root, application, inventory)
    }

    #[test]
    fn managed_preview_validation_binds_unique_image_and_launcher() {
        let (root, application, inventory) = fixture();
        let result = validate_target_in_paths(
            &application,
            &inventory,
            &root.join("Applications"),
            &root.join("data/applications"),
        )
        .expect("managed target");
        assert_eq!(
            result.0,
            PathBuf::from(application.installation_location.as_ref().unwrap())
        );
        assert_eq!(
            result.1,
            PathBuf::from(application.backend_identity.as_ref().unwrap())
        );
        assert!(!result.2.is_empty());
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn validation_rejects_duplicate_launchers_and_symlink_targets() {
        use std::os::unix::fs::symlink;

        let (root, application, mut inventory) = fixture();
        let mut duplicate = application.clone();
        duplicate.installation_id.push_str(":duplicate");
        inventory.applications.push(duplicate);
        assert_eq!(
            validate_target_in_paths(
                &application,
                &inventory,
                &root.join("Applications"),
                &root.join("data/applications"),
            )
            .expect_err("shared AppImage"),
            operation_error(
                OperationErrorCode::PreviewUnsupported,
                "More than one discovered launcher refers to this AppImage; removing the shared file is unsafe."
            )
        );

        inventory.applications.pop();
        let image_path = PathBuf::from(application.installation_location.as_ref().unwrap());
        let real_path = root.join("outside.AppImage");
        std::fs::rename(&image_path, &real_path).expect("move image outside managed directory");
        symlink(&real_path, &image_path).expect("symlink fixture");
        assert!(validate_target_in_paths(
            &application,
            &inventory,
            &root.join("Applications"),
            &root.join("data/applications"),
        )
        .is_err());
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn any_folder_inside_home_is_accepted_but_nothing_outside_it() {
        let (root, application, inventory) = fixture();
        // `root` stands in for the home directory: the image is in a subfolder.
        assert!(validate_target_in_paths(
            &application,
            &inventory,
            &root,
            &root.join("data/applications"),
        )
        .is_ok());
        assert!(validate_target_in_paths(
            &application,
            &inventory,
            &root.join("data"),
            &root.join("data/applications"),
        )
        .is_err());
        std::fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn removal_deletes_only_selected_files_and_preserves_user_data() {
        let (root, application, _) = fixture();
        let image_path = PathBuf::from(application.installation_location.as_ref().unwrap());
        let launcher_path = PathBuf::from(application.backend_identity.as_ref().unwrap());
        let data_marker = root.join("user-data-marker");
        std::fs::write(&data_marker, b"preserve").expect("data marker");

        remove_files(&image_path, &launcher_path).expect("remove managed files");

        assert!(!image_path.exists());
        assert!(!launcher_path.exists());
        assert_eq!(
            std::fs::read(data_marker).expect("data marker"),
            b"preserve"
        );
        std::fs::remove_dir_all(root).expect("remove fixture");
    }
}

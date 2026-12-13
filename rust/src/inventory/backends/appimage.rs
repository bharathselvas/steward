use std::path::{Path, PathBuf};

use crate::inventory::backends::desktop_entry::{self, DesktopEntry};
use crate::inventory::backends::BackendResult;
use crate::inventory::model::{
    ApplicationMetadata, BackendState, InstallationScope, InstallationSource, InstalledApplication,
    InventorySourceStatus, StorageBreakdown, StorageValue,
};
use crate::inventory::updates::{
    inventory_failure, record, update_error, BackendUpdateResult, UpdateAvailability,
    UpdateErrorCode,
};

const MAX_APPIMAGE_MAGIC_READ: usize = 11;
pub(crate) async fn discover() -> BackendResult {
    let source = InstallationSource::AppImage;
    let mut directories = application_directories();
    directories.sort();
    directories.dedup();
    let mut applications = Vec::new();
    let mut errors = Vec::new();

    for directory in directories {
        let items = match std::fs::read_dir(&directory) {
            Ok(items) => items,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                errors.push(format!(
                    "could not read desktop-entry directory {}: {error}",
                    directory.display()
                ));
                continue;
            }
        };
        for item in items {
            let item = match item {
                Ok(item) => item,
                Err(error) => {
                    errors.push(format!(
                        "could not enumerate desktop-entry directory {}: {error}",
                        directory.display()
                    ));
                    continue;
                }
            };
            let entry_path = item.path();
            if entry_path
                .extension()
                .map_or(true, |extension| extension != "desktop")
            {
                continue;
            }
            let contents = match std::fs::read_to_string(&entry_path) {
                Ok(contents) => contents,
                Err(error) => {
                    errors.push(format!(
                        "could not read desktop entry {}: {error}",
                        entry_path.display()
                    ));
                    continue;
                }
            };
            let locale = locale();
            let Some(entry) = desktop_entry::parse(&entry_path, &contents, locale.as_deref())
            else {
                continue;
            };
            match registered_appimage(&entry_path, &entry) {
                Ok(Some(application)) => applications.push(application),
                Ok(None) => {}
                Err(error) => errors.push(error),
            }
        }
    }

    let mut image_counts = std::collections::HashMap::<String, usize>::new();
    for application in &applications {
        if let Some(path) = application.installation_location.as_ref() {
            *image_counts.entry(path.clone()).or_default() += 1;
        }
    }
    for application in &mut applications {
        if application
            .installation_location
            .as_ref()
            .and_then(|path| image_counts.get(path))
            .is_some_and(|count| *count > 1)
        {
            application.management.can_uninstall = false;
        }
    }

    if errors.is_empty() {
        BackendResult::available(source, InstallationScope::Unknown, applications)
    } else {
        BackendResult::partial(
            source,
            InstallationScope::Unknown,
            applications,
            errors.into_iter().take(5).collect::<Vec<_>>().join("; "),
        )
    }
}

pub(crate) fn check_updates(
    applications: &[&InstalledApplication],
    inventory_status: Option<&InventorySourceStatus>,
    checked_at_epoch_ms: Option<u64>,
) -> BackendUpdateResult {
    let source = InstallationSource::AppImage;
    let scope = InstallationScope::Unknown;
    if let Some(result) = inventory_failure(
        source.clone(),
        scope.clone(),
        applications,
        inventory_status,
        checked_at_epoch_ms,
    ) {
        return result;
    }

    let error = update_error(
        UpdateErrorCode::UnsupportedMechanism,
        "No verified AppImage update metadata and checker are registered.",
    );
    let results = applications
        .iter()
        .map(|application| {
            record(
                application,
                UpdateAvailability::Unsupported,
                None,
                None,
                Some(error.clone()),
            )
        })
        .collect();
    let message = inventory_status
        .filter(|status| status.state == BackendState::Partial)
        .and_then(|status| status.message.as_deref())
        .map_or_else(
            || {
                "AppImage update checking is unsupported; no update URL is inferred and no updater is invoked."
                    .to_owned()
            },
            |detail| {
                format!(
                    "AppImage update checking is unsupported; no update URL is inferred and no updater is invoked. Inventory was partial: {detail}"
                )
            },
        );
    BackendUpdateResult::unsupported(source, scope, results, checked_at_epoch_ms, message)
}

fn application_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        directories.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        directories.push(PathBuf::from(home).join(".local/share/applications"));
    }

    let data_dirs =
        std::env::var_os("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    directories.extend(std::env::split_paths(&data_dirs).map(|path| path.join("applications")));
    directories
}

fn registered_appimage(
    entry_path: &Path,
    entry: &DesktopEntry,
) -> Result<Option<InstalledApplication>, String> {
    let Some(exec_target) = desktop_entry::first_exec_argument(&entry.exec) else {
        return Ok(None);
    };
    if !Path::new(&exec_target).is_absolute() {
        return Ok(None);
    }
    let resolved = match std::fs::canonicalize(&exec_target) {
        Ok(path) => path,
        Err(_) => return Ok(None),
    };
    let metadata = match std::fs::metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(_) => return Ok(None),
    };
    if !metadata.is_file() || !is_executable(&metadata) {
        return Ok(None);
    }
    if !has_appimage_magic(&resolved)? {
        return Ok(None);
    }

    let scope = if is_user_entry(entry_path) {
        InstallationScope::User
    } else {
        InstallationScope::System
    };
    let image_path = Path::new(&exec_target);
    let path = image_path.to_string_lossy();
    let entry_path_string = entry_path.to_string_lossy();
    let installation_id = format!("appimage:{path}:{entry_path_string}");
    let storage = StorageBreakdown {
        application_owned: StorageValue::measured(
            metadata.len(),
            "Exact AppImage file size; excludes shared files and application data.",
        ),
        total: StorageValue::unknown(
            "The image file is measured, but associated data and other storage are not.",
        ),
        ..StorageBreakdown::default()
    };
    let mut application = InstalledApplication::read_only(
        installation_id,
        entry.name.clone(),
        InstallationSource::AppImage,
        scope,
        ApplicationMetadata {
            application_identifier: Some(entry.desktop_id.clone()),
            backend_identity: Some(entry_path_string.into_owned()),
            version: entry.appimage_version.clone(),
            installation_location: Some(path.into_owned()),
            icon_name: entry.icon.clone(),
            storage: Some(storage),
            ..ApplicationMetadata::default()
        },
    );
    application.management.can_uninstall = application.scope == InstallationScope::User
        && is_managed_file(image_path, &home_directory())
        && is_managed_file(entry_path, &user_applications_directory());
    Ok(Some(application))
}

pub(crate) fn has_appimage_magic(path: &Path) -> Result<bool, String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|error| {
        format!(
            "could not inspect registered AppImage {}: {error}",
            path.display()
        )
    })?;
    let mut header = [0u8; MAX_APPIMAGE_MAGIC_READ];
    let bytes_read = file
        .by_ref()
        .take(MAX_APPIMAGE_MAGIC_READ as u64)
        .read(&mut header)
        .map_err(|error| {
            format!(
                "could not inspect registered AppImage {}: {error}",
                path.display()
            )
        })?;
    Ok(bytes_read >= 11 && (&header[8..11] == b"AI\x02" || &header[8..11] == b"AI\x01"))
}

#[cfg(unix)]
pub(crate) fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
pub(crate) fn is_executable(_metadata: &std::fs::Metadata) -> bool {
    false
}

fn is_user_entry(path: &Path) -> bool {
    path.starts_with(user_applications_directory())
}

pub(crate) fn user_applications_directory() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_default()
        .join("applications")
}

/// AppImages may be removed only from inside the user's own home directory.
pub(crate) fn home_directory() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

pub(crate) fn is_managed_file(path: &Path, root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let Ok(root_metadata) = std::fs::symlink_metadata(root) else {
        return false;
    };
    if root_metadata.file_type().is_symlink() || !root_metadata.is_dir() {
        return false;
    }
    let Ok(path_metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if path_metadata.file_type().is_symlink()
        || !path_metadata.is_file()
        || path_metadata.nlink() != 1
    {
        return false;
    }
    let (Ok(canonical_root), Ok(canonical_path)) =
        (std::fs::canonicalize(root), std::fs::canonicalize(path))
    else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(root) else {
        return false;
    };
    if !canonical_path.starts_with(&canonical_root) {
        return false;
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        let Ok(metadata) = std::fs::symlink_metadata(&current) else {
            return false;
        };
        if metadata.file_type().is_symlink() {
            return false;
        }
    }
    true
}

fn locale() -> Option<String> {
    std::env::var("LC_MESSAGES")
        .or_else(|_| std::env::var("LANG"))
        .ok()
        .map(|value| {
            value
                .split(['.', '@'])
                .next()
                .unwrap_or_default()
                .to_owned()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::updates::UpdateCheckStatus;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn update_check_is_explicitly_unsupported_without_registered_metadata() {
        let application = InstalledApplication::read_only(
            "appimage:/opt/example.AppImage:example.desktop".to_owned(),
            "Example".to_owned(),
            InstallationSource::AppImage,
            InstallationScope::User,
            ApplicationMetadata {
                application_identifier: Some("example.desktop".to_owned()),
                installation_location: Some("/opt/example.AppImage".to_owned()),
                ..ApplicationMetadata::default()
            },
        );

        let result = check_updates(&[&application], None, Some(123));

        assert_eq!(result.source.status, UpdateCheckStatus::Unsupported);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.results[0].status, UpdateAvailability::Unsupported);
        assert_eq!(
            result.results[0].error.as_ref().map(|error| &error.code),
            Some(&UpdateErrorCode::UnsupportedMechanism)
        );
    }

    #[test]
    fn only_registers_executable_files_with_appimage_magic() {
        use std::os::unix::fs::PermissionsExt;

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "steward-appimage-test-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).expect("temporary test directory");
        let image_path = directory.join("sample.AppImage");
        let entry_path = directory.join("sample.desktop");
        let mut bytes = vec![0; MAX_APPIMAGE_MAGIC_READ];
        bytes[8..11].copy_from_slice(b"AI\x02");
        std::fs::write(&image_path, bytes).expect("test AppImage");
        std::fs::set_permissions(&image_path, std::fs::Permissions::from_mode(0o755))
            .expect("executable permissions");

        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=Sample App\nX-AppImage-Version=1.2.3\nExec=\"{}\" %U\n",
            image_path.display()
        );
        let entry =
            desktop_entry::parse(&entry_path, &contents, None).expect("desktop entry should parse");
        let registered = registered_appimage(&entry_path, &entry)
            .expect("AppImage inspection")
            .expect("matching executable should be registered");
        assert_eq!(registered.display_name, "Sample App");
        assert_eq!(
            registered.installation_location.as_deref(),
            Some(image_path.to_string_lossy().as_ref())
        );
        assert_eq!(registered.version.as_deref(), Some("1.2.3"));
        assert_eq!(
            registered.storage.application_owned.bytes,
            Some(MAX_APPIMAGE_MAGIC_READ as u64)
        );
        assert_eq!(
            registered.storage.total.status,
            crate::inventory::model::StorageMeasurementStatus::Unknown
        );

        std::fs::write(&image_path, b"not an AppImage").expect("replace test fixture");
        assert!(registered_appimage(&entry_path, &entry)
            .expect("regular executable inspection")
            .is_none());

        std::fs::remove_file(&image_path).expect("remove test AppImage");
        std::fs::remove_dir(&directory).expect("remove temporary test directory");
    }
}

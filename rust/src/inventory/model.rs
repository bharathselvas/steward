use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationSource {
    Rpm,
    Flatpak,
    Snap,
    AppImage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationScope {
    User,
    System,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendState {
    Available,
    Partial,
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageMeasurementStatus {
    Measured,
    Estimated,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageValue {
    pub bytes: Option<u64>,
    pub status: StorageMeasurementStatus,
    pub explanation: Option<String>,
}

impl StorageValue {
    pub fn unknown(explanation: impl Into<String>) -> Self {
        Self {
            bytes: None,
            status: StorageMeasurementStatus::Unknown,
            explanation: Some(explanation.into()),
        }
    }

    pub fn measured(bytes: u64, explanation: impl Into<String>) -> Self {
        Self {
            bytes: Some(bytes),
            status: StorageMeasurementStatus::Measured,
            explanation: Some(explanation.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageBreakdown {
    pub application_owned: StorageValue,
    pub package_owned: StorageValue,
    pub shared_dependencies: StorageValue,
    pub cached_downloads: StorageValue,
    pub user_data: StorageValue,
    pub total: StorageValue,
}

impl Default for StorageBreakdown {
    fn default() -> Self {
        Self {
            application_owned: StorageValue::unknown("Not measured."),
            package_owned: StorageValue::unknown("Not measured."),
            shared_dependencies: StorageValue::unknown("Not measured."),
            cached_downloads: StorageValue::unknown("Not measured."),
            user_data: StorageValue::unknown("Not measured."),
            total: StorageValue::unknown("A complete per-application total is unavailable."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagementCapabilities {
    pub can_update: bool,
    pub can_uninstall: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplicationMetadata {
    pub application_identifier: Option<String>,
    pub package_name: Option<String>,
    pub backend_identity: Option<String>,
    pub version: Option<String>,
    pub revision: Option<String>,
    pub architecture: Option<String>,
    pub installation_location: Option<String>,
    pub publisher: Option<String>,
    pub origin: Option<String>,
    pub branch: Option<String>,
    pub icon_name: Option<String>,
    pub storage: Option<StorageBreakdown>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledApplication {
    pub installation_id: String,
    pub application_identifier: Option<String>,
    pub package_name: Option<String>,
    pub backend_identity: Option<String>,
    pub display_name: String,
    pub source: InstallationSource,
    pub version: Option<String>,
    pub revision: Option<String>,
    pub architecture: Option<String>,
    pub scope: InstallationScope,
    pub installation_location: Option<String>,
    pub publisher: Option<String>,
    pub origin: Option<String>,
    pub branch: Option<String>,
    /// Icon name or path declared by the application, e.g. a desktop entry's
    /// `Icon=` value.
    pub icon_name: Option<String>,
    /// Absolute path of a PNG or SVG icon resolved on this system, if any.
    pub icon_path: Option<String>,
    pub management: ManagementCapabilities,
    pub storage: StorageBreakdown,
}

impl InstalledApplication {
    pub fn read_only(
        installation_id: String,
        display_name: String,
        source: InstallationSource,
        scope: InstallationScope,
        metadata: ApplicationMetadata,
    ) -> Self {
        Self {
            installation_id,
            application_identifier: metadata.application_identifier,
            package_name: metadata.package_name,
            backend_identity: metadata.backend_identity,
            display_name,
            source,
            version: metadata.version,
            revision: metadata.revision,
            architecture: metadata.architecture,
            scope,
            installation_location: metadata.installation_location,
            publisher: metadata.publisher,
            origin: metadata.origin,
            branch: metadata.branch,
            icon_name: metadata.icon_name,
            icon_path: None,
            management: ManagementCapabilities {
                can_update: false,
                can_uninstall: false,
            },
            storage: metadata.storage.unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySourceStatus {
    pub source: InstallationSource,
    pub scope: InstallationScope,
    pub state: BackendState,
    pub application_count: u32,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySnapshot {
    pub applications: Vec<InstalledApplication>,
    pub sources: Vec<InventorySourceStatus>,
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageMeasurementStatus {
    NotMeasured,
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
    pub management: ManagementCapabilities,
    pub storage_status: StorageMeasurementStatus,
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
            management: ManagementCapabilities {
                can_update: false,
                can_uninstall: false,
            },
            storage_status: StorageMeasurementStatus::NotMeasured,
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

pub(crate) mod backends;
mod engine;
mod icons;
pub mod model;
pub mod updates;

pub use engine::discover;
pub use model::{
    BackendState, InstallationScope, InstallationSource, InstalledApplication, InventorySnapshot,
    InventorySourceStatus, ManagementCapabilities, StorageMeasurementStatus,
};
pub use updates::{
    check_for_updates, UpdateAvailability, UpdateCheckStatus, UpdateError, UpdateErrorCode,
    UpdateRecord, UpdateSnapshot, UpdateSourceStatus, UpdateTargetKind,
};

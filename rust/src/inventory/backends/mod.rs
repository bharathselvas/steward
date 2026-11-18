pub(crate) mod appimage;
pub(crate) mod command;
pub(crate) mod desktop_entry;
pub(crate) mod flatpak;
pub(crate) mod rpm;
pub(crate) mod snap;

use crate::inventory::model::{
    BackendState, InstallationScope, InstallationSource, InstalledApplication,
    InventorySourceStatus,
};

pub(crate) struct BackendResult {
    pub applications: Vec<InstalledApplication>,
    pub status: InventorySourceStatus,
}

impl BackendResult {
    pub(crate) fn available(
        source: InstallationSource,
        scope: InstallationScope,
        applications: Vec<InstalledApplication>,
    ) -> Self {
        Self::with_state(source, scope, BackendState::Available, applications, None)
    }

    pub(crate) fn partial(
        source: InstallationSource,
        scope: InstallationScope,
        applications: Vec<InstalledApplication>,
        message: String,
    ) -> Self {
        Self::with_state(
            source,
            scope,
            BackendState::Partial,
            applications,
            Some(message),
        )
    }

    pub(crate) fn unavailable(
        source: InstallationSource,
        scope: InstallationScope,
        message: String,
    ) -> Self {
        Self::with_state(
            source,
            scope,
            BackendState::Unavailable,
            Vec::new(),
            Some(message),
        )
    }

    pub(crate) fn failed(
        source: InstallationSource,
        scope: InstallationScope,
        message: String,
    ) -> Self {
        Self::with_state(
            source,
            scope,
            BackendState::Failed,
            Vec::new(),
            Some(message),
        )
    }

    fn with_state(
        source: InstallationSource,
        scope: InstallationScope,
        state: BackendState,
        applications: Vec<InstalledApplication>,
        message: Option<String>,
    ) -> Self {
        Self {
            status: InventorySourceStatus {
                source,
                scope,
                state,
                application_count: applications.len() as u32,
                message,
            },
            applications,
        }
    }
}

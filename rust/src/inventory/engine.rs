use crate::inventory::backends::{self, BackendResult};
use crate::inventory::model::{InstallationSource, InventorySnapshot};

pub async fn discover() -> InventorySnapshot {
    let (rpm, flatpak_system, flatpak_user, snap, appimage) = futures::join!(
        backends::rpm::discover(),
        backends::flatpak::discover_system(),
        backends::flatpak::discover_user(),
        backends::snap::discover(),
        backends::appimage::discover(),
    );

    let mut snapshot = assemble(vec![rpm, flatpak_system, flatpak_user, snap, appimage]);
    super::icons::resolve_icon_paths(&mut snapshot.applications);
    snapshot
}

fn assemble(results: Vec<BackendResult>) -> InventorySnapshot {
    let mut applications = Vec::new();
    let mut sources = Vec::with_capacity(results.len());

    for mut result in results {
        result.status.application_count = result.applications.len() as u32;
        applications.append(&mut result.applications);
        sources.push(result.status);
    }

    applications.sort_by(|left, right| {
        source_sort_key(&left.source)
            .cmp(&source_sort_key(&right.source))
            .then_with(|| left.display_name.cmp(&right.display_name))
            .then_with(|| left.installation_id.cmp(&right.installation_id))
    });

    InventorySnapshot {
        applications,
        sources,
    }
}

fn source_sort_key(source: &InstallationSource) -> u8 {
    match source {
        InstallationSource::Rpm => 0,
        InstallationSource::Flatpak => 1,
        InstallationSource::Snap => 2,
        InstallationSource::AppImage => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{
        ApplicationMetadata, BackendState, InstallationScope, InstalledApplication,
    };

    #[test]
    fn keeps_same_named_installations_and_preserves_partial_failures() {
        let rpm_app = InstalledApplication::read_only(
            "rpm:firefox:desktop".to_owned(),
            "Firefox".to_owned(),
            InstallationSource::Rpm,
            InstallationScope::System,
            ApplicationMetadata {
                application_identifier: Some("firefox.desktop".to_owned()),
                package_name: Some("firefox".to_owned()),
                version: Some("1.0".to_owned()),
                architecture: Some("x86_64".to_owned()),
                ..ApplicationMetadata::default()
            },
        );
        let flatpak_app = InstalledApplication::read_only(
            "flatpak:user:org.mozilla.firefox".to_owned(),
            "Firefox".to_owned(),
            InstallationSource::Flatpak,
            InstallationScope::User,
            ApplicationMetadata {
                application_identifier: Some("org.mozilla.firefox".to_owned()),
                version: Some("2.0".to_owned()),
                architecture: Some("x86_64".to_owned()),
                origin: Some("flathub".to_owned()),
                branch: Some("stable".to_owned()),
                ..ApplicationMetadata::default()
            },
        );

        let snapshot = assemble(vec![
            BackendResult::available(
                InstallationSource::Rpm,
                InstallationScope::System,
                vec![rpm_app],
            ),
            BackendResult::failed(
                InstallationSource::Snap,
                InstallationScope::System,
                "snapd is unavailable".to_owned(),
            ),
            BackendResult::available(
                InstallationSource::Flatpak,
                InstallationScope::User,
                vec![flatpak_app],
            ),
        ]);

        assert_eq!(snapshot.applications.len(), 2);
        assert_eq!(snapshot.sources.len(), 3);
        assert!(snapshot
            .applications
            .iter()
            .all(|application| application.display_name == "Firefox"));
        assert!(snapshot
            .sources
            .iter()
            .any(|source| source.state == BackendState::Failed));
    }
}

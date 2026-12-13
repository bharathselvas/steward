//! Resolves application icons to image files on disk so the UI can show them.
//!
//! This is a deliberately small subset of the freedesktop icon theme lookup:
//! it searches the `hicolor` fallback theme (where applications install their
//! icons), Flatpak exports, Snap metadata and `/usr/share/pixmaps`. Only PNG
//! and SVG files are returned because those are what the UI can render.

use std::path::{Path, PathBuf};

use super::model::{InstallationSource, InstalledApplication};

/// Raster sizes in order of preference for a ~48 logical px avatar on HiDPI.
const SIZES: [&str; 9] = [
    "128x128", "256x256", "96x96", "64x64", "512x512", "48x48", "scalable", "32x32", "24x24",
];
const THEMES: [&str; 3] = ["hicolor", "Adwaita", "breeze"];
const EXTENSIONS: [&str; 2] = ["png", "svg"];
const CONTEXTS: [&str; 7] = [
    "apps",
    "categories",
    "preferences",
    "actions",
    "places",
    "devices",
    "status",
];
/// Size directory names used by themes with a context/size layout (Breeze).
const CONTEXT_FIRST_SIZES: [&str; 5] = ["64", "48", "32", "22", "16"];

pub(crate) fn resolve_icon_paths(applications: &mut [InstalledApplication]) {
    let bases = icon_base_directories();
    for application in applications.iter_mut() {
        application.icon_path = resolve(application, &bases).map(|path| path.display().to_string());
    }
}

fn resolve(application: &InstalledApplication, bases: &[PathBuf]) -> Option<PathBuf> {
    for candidate in candidates(application) {
        if let Some(path) = resolve_candidate(&candidate, application, bases) {
            return Some(path);
        }
    }
    if application.source == InstallationSource::Snap {
        let mount = application.installation_location.as_deref()?;
        for name in ["icon.png", "icon.svg"] {
            let path = Path::new(mount).join("meta/gui").join(name);
            if is_renderable_file(&path) {
                return Some(path);
            }
        }
    }
    None
}

/// Icon names to try, most specific first.
fn candidates(application: &InstalledApplication) -> Vec<String> {
    let mut names = Vec::new();
    let mut push = |value: Option<&str>| {
        if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
            if !names.iter().any(|existing| existing == value) {
                names.push(value.to_owned());
            }
        }
    };
    push(application.icon_name.as_deref());
    if application.source == InstallationSource::Snap {
        push(snap_desktop_icon(application).as_deref());
    }
    push(application.application_identifier.as_deref());
    if let Some(identifier) = application.application_identifier.as_deref() {
        push(identifier.strip_suffix(".desktop"));
    }
    push(application.package_name.as_deref());
    names
}

fn resolve_candidate(
    candidate: &str,
    application: &InstalledApplication,
    bases: &[PathBuf],
) -> Option<PathBuf> {
    // Snap desktop files may reference ${SNAP}/path inside the mounted snap.
    let expanded = match application.installation_location.as_deref() {
        Some(mount) if application.source == InstallationSource::Snap => {
            candidate.replace("${SNAP}", mount)
        }
        _ => candidate.to_owned(),
    };
    let path = Path::new(&expanded);
    if path.is_absolute() {
        return is_renderable_file(path).then(|| path.to_path_buf());
    }
    // Icon names never contain path separators; refuse anything that would
    // escape the icon directories.
    if expanded.contains('/') || expanded.contains("..") {
        return None;
    }
    find_named_icon(&expanded, bases)
}

fn find_named_icon(name: &str, bases: &[PathBuf]) -> Option<PathBuf> {
    // A name may already carry an extension (e.g. "foo.png" in older entries).
    let stem = EXTENSIONS
        .iter()
        .find_map(|extension| name.strip_suffix(&format!(".{extension}")))
        .unwrap_or(name);
    for base in bases {
        for theme in THEMES {
            for size in SIZES {
                for extension in EXTENSIONS {
                    let path = base
                        .join(theme)
                        .join(size)
                        .join("apps")
                        .join(format!("{stem}.{extension}"));
                    if is_renderable_file(&path) {
                        return Some(path);
                    }
                }
            }
        }
    }
    for extension in EXTENSIONS {
        let path = Path::new("/usr/share/pixmaps").join(format!("{stem}.{extension}"));
        if is_renderable_file(&path) {
            return Some(path);
        }
    }
    // Desktop environment apps often use generic themed names (for example
    // "help-browser") that live outside the "apps" context. Breeze also uses
    // a context/size directory layout instead of size/context.
    for base in bases {
        for theme in THEMES {
            for context in CONTEXTS {
                for size in SIZES {
                    for extension in EXTENSIONS {
                        let path = base
                            .join(theme)
                            .join(size)
                            .join(context)
                            .join(format!("{stem}.{extension}"));
                        if is_renderable_file(&path) {
                            return Some(path);
                        }
                    }
                }
                for size in CONTEXT_FIRST_SIZES {
                    for extension in EXTENSIONS {
                        let path = base
                            .join(theme)
                            .join(context)
                            .join(size)
                            .join(format!("{stem}.{extension}"));
                        if is_renderable_file(&path) {
                            return Some(path);
                        }
                    }
                }
            }
        }
    }
    None
}

/// Reads `Icon=` from the snapd-generated desktop entry for this snap app.
fn snap_desktop_icon(application: &InstalledApplication) -> Option<String> {
    let rest = application.installation_id.strip_prefix("snap:")?;
    let (snap, app) = rest.split_once(':')?;
    let file_name = if snap == app {
        format!("{snap}_{snap}.desktop")
    } else {
        format!("{snap}_{app}.desktop")
    };
    let contents =
        std::fs::read_to_string(Path::new("/var/lib/snapd/desktop/applications").join(file_name))
            .ok()?;
    desktop_icon_value(&contents)
}

fn desktop_icon_value(contents: &str) -> Option<String> {
    let mut in_main_section = false;
    for line in contents.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            in_main_section = line == "[Desktop Entry]";
            continue;
        }
        if in_main_section {
            if let Some(value) = line.strip_prefix("Icon=") {
                let value = value.trim();
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
    }
    None
}

fn icon_base_directories() -> Vec<PathBuf> {
    let mut bases = Vec::new();
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/share"))
        });
    if let Some(data_home) = data_home {
        bases.push(data_home.join("icons"));
        bases.push(data_home.join("flatpak/exports/share/icons"));
    }
    bases.push(PathBuf::from("/var/lib/flatpak/exports/share/icons"));
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    for directory in data_dirs.split(':').filter(|value| !value.is_empty()) {
        let base = Path::new(directory).join("icons");
        if !bases.contains(&base) {
            bases.push(base);
        }
    }
    bases.retain(|base| base.is_dir());
    bases
}

fn is_renderable_file(path: &Path) -> bool {
    let renderable = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()));
    renderable && path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::model::{ApplicationMetadata, InstallationScope};

    fn temporary_directory(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        let directory = std::env::temp_dir().join(format!(
            "steward-icons-{name}-{}-{unique:x}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("temporary directory");
        directory
    }

    fn application(icon_name: Option<&str>, identifier: Option<&str>) -> InstalledApplication {
        InstalledApplication::read_only(
            "flatpak:user:org.example.App:x86_64:stable".to_owned(),
            "Example".to_owned(),
            InstallationSource::Flatpak,
            InstallationScope::User,
            ApplicationMetadata {
                application_identifier: identifier.map(str::to_owned),
                icon_name: icon_name.map(str::to_owned),
                ..ApplicationMetadata::default()
            },
        )
    }

    #[test]
    fn prefers_large_raster_icons_from_the_hicolor_theme() {
        let base = temporary_directory("hicolor");
        for size in ["48x48", "128x128", "scalable"] {
            let directory = base.join("hicolor").join(size).join("apps");
            std::fs::create_dir_all(&directory).expect("icon directory");
            let extension = if size == "scalable" { "svg" } else { "png" };
            std::fs::write(
                directory.join(format!("org.example.App.{extension}")),
                b"icon",
            )
            .expect("icon file");
        }

        let resolved = resolve(
            &application(None, Some("org.example.App")),
            std::slice::from_ref(&base),
        );

        assert_eq!(
            resolved,
            Some(base.join("hicolor/128x128/apps/org.example.App.png"))
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn uses_the_declared_icon_before_the_identifier() {
        let base = temporary_directory("declared");
        let directory = base.join("hicolor/scalable/apps");
        std::fs::create_dir_all(&directory).expect("icon directory");
        std::fs::write(directory.join("declared-icon.svg"), b"<svg/>").expect("icon file");

        let resolved = resolve(
            &application(Some("declared-icon"), Some("org.example.Missing")),
            std::slice::from_ref(&base),
        );

        assert_eq!(
            resolved,
            Some(base.join("hicolor/scalable/apps/declared-icon.svg"))
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn accepts_absolute_paths_but_rejects_traversal_and_unrenderable_files() {
        let base = temporary_directory("absolute");
        let png = base.join("app.png");
        let xpm = base.join("app.xpm");
        std::fs::write(&png, b"icon").expect("png");
        std::fs::write(&xpm, b"icon").expect("xpm");

        let png_path = png.display().to_string();
        let xpm_path = xpm.display().to_string();
        assert_eq!(resolve(&application(Some(&png_path), None), &[]), Some(png));
        assert_eq!(resolve(&application(Some(&xpm_path), None), &[]), None);
        assert_eq!(
            resolve(
                &application(Some("../../etc/passwd"), None),
                std::slice::from_ref(&base)
            ),
            None
        );
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn reads_the_icon_from_the_main_desktop_entry_section_only() {
        let contents = "[Desktop Action new]\nIcon=wrong\n[Desktop Entry]\nName=Example\nIcon=${SNAP}/meta/gui/icon.png\n";
        assert_eq!(
            desktop_icon_value(contents).as_deref(),
            Some("${SNAP}/meta/gui/icon.png")
        );
    }
}

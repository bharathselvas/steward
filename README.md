<p align="center">
  <img src="docs/images/logo.png" alt="Steward logo" width="128">
</p>

# Steward

**See and safely manage every app on your Fedora system.** Nothing changes
until you have seen what will happen and confirmed it.

![The Applications page](docs/images/applications.png)

## Download

Get the RPM from the [latest release](https://github.com/bharathselvas/steward/releases/latest),
then run `sudo dnf install ./steward-1.0.1-1.x86_64.rpm`.

## About

Steward is a Fedora-first Linux desktop application manager. It presents
installed applications from RPM/DNF5, Flatpak, Snap, and registered AppImages
in one Flutter desktop application backed by Rust.

Steward is not an application store. It has no cloud account or remote
synchronization service.

## Capability and verification matrix

| Capability | Status | Verification |
|---|---|---|
| RPM, Flatpak, Snap, and registered AppImage inventory | Implemented | Automated tests and live read-only Fedora inventory checks |
| RPM, Flatpak, and Snap update checks | Implemented | Automated tests and live read-only backend checks |
| AppImage automatic updates | Unsupported without verified updater metadata | Explicitly reported as unsupported |
| Individual RPM update and uninstall | Implemented | Automated tests; uninstall also used on a real Fedora system |
| Individual Flatpak update and uninstall | Implemented | Automated tests and disposable user-installation transactions |
| Individual Snap refresh and removal | Implemented | Automated tests and disposable Fedora VM transactions |
| Managed AppImage uninstall | Implemented for unique user-managed files | Automated filesystem safety tests; live transaction not verified |
| Update All | Implemented sequentially with partial-result reporting | Automated tests; live multi-backend transaction not verified |
| Storage breakdown | Implemented with measured, estimated, and unknown values | Automated tests; no complete per-application totals claimed |
| Operation history and restart reconciliation | Implemented | Automated persistence/recovery tests; backend-specific limitations apply |
| Fedora RPM distribution package | Released, unsigned, for Fedora 44 x86_64 | Fresh install/upgrade/removal test pending |

Flatpak, RPM, and Snap behavior and limitations are documented in
[`apps/desktop/README.md`](apps/desktop/README.md). Live transaction results
are not inferred from unit tests.

## Supported environment

- Fedora 44, x86_64, KDE or GNOME desktop.
- Flutter 3.50.x / Dart 3.14.x.
- Stable Rust and Cargo.
- `flutter_rust_bridge` 2.13.0.
- Linux desktop build dependencies, including GTK 3 development files,
  CMake, Ninja, and a C/C++ toolchain.

Other distributions and architectures are not claimed as supported.

## Install

The Fedora RPM is the intended installation format. Build artifacts are
written to `dist/`. Packages are not signed. Install, upgrade, and remove with:

```sh
sudo dnf install ./dist/steward-<version>-<release>.x86_64.rpm
sudo dnf upgrade ./dist/steward-<new-version>-<release>.x86_64.rpm
sudo dnf remove steward
```

The GUI runs as the logged-in user. Backend authorization is delegated to
PackageKit, snapd, Flatpak, and Polkit as applicable; Steward does not run as
root and does not use unrestricted `sudo`.

## Build and test from source

Install the supported Flutter SDK, stable Rust, and Fedora Linux desktop build
dependencies first. From the repository root:

```sh
bash scripts/generate-bridge.sh
(cd rust && cargo fmt --check && cargo test)
# Tests that read the live Fedora system are skipped by default:
(cd rust && cargo test --test live_inventory --test live_updates --test live_flatpak_preview -- --ignored)
(cd apps/desktop && flutter pub get && flutter analyze && flutter test)
(cd rust && cargo build --release)
(cd apps/desktop && flutter test integration_test -d linux)
(cd apps/desktop && flutter build linux --release)
```

Clippy and Rust release-build checks:

```sh
(cd rust && cargo clippy --all-targets -- -D warnings)
(cd rust && cargo build --release)
```

The package recipe and release instructions are in [`packaging/rpm`](packaging/rpm)
and [`docs/releases`](docs/releases).

## Storage reporting

Storage is shown as separate application-owned, package-owned, shared
dependency/runtime, cached-download, user-data, and total values. AppImage
image-file size is measured exactly. RPM, Flatpak, and Snap sizes are
manager-reported estimates. Shared or incomplete values and totals remain
unknown, not zero. Steward does not clean caches or application data.

## Security and data safety

- The Flutter application is never elevated.
- Each operation resolves and revalidates one source-specific installation
  identity. Confirmation is bound to the previewed target and transaction
  plan.
- RPM transactions use PackageKit's DNF5 backend and Polkit; Flatpak and Snap
  use their native transaction and authorization mechanisms.
- AppImage uninstall is limited to a unique AppImage and launcher in managed
  user locations. User data is not removed.
- Snap removal does not request purge. Flatpak removal does not request
  application-data deletion or remove unused runtimes.
- Update All is sequential. Cancellation requests are not described as
  rollback, and a failed or unsupported source is never reported as current.
- Operation history is stored locally in SQLite under
  `$XDG_DATA_HOME/steward/operations.sqlite3` (falling back to
  `$HOME/.local/share/steward/operations.sqlite3`).

## Troubleshooting

- **A source is unavailable:** Check whether its native service or package
  manager is installed and running. Other sources remain usable.
- **An update check failed:** Refresh and inspect that source's error. A failed
  check is not treated as “up to date.”
- **An operation is blocked:** Review the transaction preview, stale-target
  message, or authorization error. Refresh inventory and create a new preview
  rather than retrying a stale operation.
- **An AppImage cannot be removed:** The AppImage must be inside your home
  folder and have its own direct desktop launcher. Links and files shared by
  two launchers are not removed.
- **The UI fails to start:** Launch Steward from a terminal to see diagnostic
  output and verify the installed GTK runtime and Wayland/X11 session.

## License

Steward is free software, licensed under the GNU General Public License v3.0
or later. See [LICENSE](LICENSE).

## Release status

The current release is **1.0.1**; see its
[release notes](docs/releases/1.0.1.md), or [all releases](docs/releases/).

Known limits: the RPM is not yet signed, and it has not yet had a clean
install, upgrade and remove test on a fresh Fedora 44 machine.

### Building a release

Releases are built with Flutter 3.50.x / Dart 3.14.x using
`scripts/package-rpm.sh`. The script checks the version against
`rust/Cargo.toml` and requires matching release notes in `docs/releases/`.

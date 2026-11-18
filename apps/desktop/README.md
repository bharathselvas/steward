# Steward Linux Application Manager

The current milestone implements read-only application inventory through
Flutter 3.50.0 (Dart 3.14.0), Rust stable, and `flutter_rust_bridge` 2.13.0.
The FRB runtime and code generator are pinned to 2.13.0.

## Inventory backends

- **RPM:** Enumerates visible desktop launchers in `/usr/share/applications`
  and `/usr/local/share/applications`, then obtains ownership and package
  metadata with RPM's structured query format. Only RPM-owned entries with
  `Type=Application`, a name, and an `Exec` field are shown; `Hidden` and
  `NoDisplay` entries are excluded. This avoids presenting every library or
  dependency as an application, but omits command-line-only packages and
  applications without desktop launchers. DNF5 daemon and development
  interfaces were not installed on the target Fedora system, so inventory
  uses RPM's installed-package database rather than libdnf5.
- **Flatpak:** Reads `flatpak list --json --app` separately for user and system
  installations, excluding runtimes. `flatpak info --show-location` supplies
  installation locations; the list supplies IDs, versions, architecture,
  branch, and remote where available.
- **Snap:** Reads the local snapd REST API at `/v2/snaps?select=enabled` over
  `/run/snapd.socket`. Only active snaps with application entries are shown;
  support snaps and retained revisions are excluded. Missing snapd is reported
  as unavailable rather than an empty inventory.
- **AppImage:** Inspects only XDG application desktop-entry directories.
  Entries must directly reference an absolute executable path whose file has
  AppImage type 1 or 2 magic. Nothing is executed or found by scanning the
  filesystem. Unregistered AppImages and entries that use wrapper commands are
  not detected; version and publisher remain unknown.

Each source reports availability independently, so one backend failure does
not suppress other results. Installation IDs remain source-specific and
separate across scopes or launchers. Storage is explicitly **not measured**;
update and uninstall capabilities are disabled in this read-only milestone.

## Operation previews (Milestone 3B)

The operation layer is preview-only. A request must resolve to one current
inventory `installation_id`; display names and application IDs are not accepted
as operation targets. SQLite records operation identity, source, scope, state,
timestamps, outcome, and structured errors in
`$XDG_DATA_HOME/steward/operations.sqlite3` (or
`$HOME/.local/share/steward/operations.sqlite3`). The database file is mode
`0600`. Command output is excluded from persisted history.

- **RPM / DNF5:** A package-scoped `dnf5 --assumeno --cacheonly upgrade/remove`
  preview runs as the normal user. It never uses an affirmative option and
  does not refresh metadata. DNF5 on the target does not provide structured
  transaction output, so its `LC_ALL=C` output is parsed for direct package
  changes and the full text is shown for inspection. Such previews are always
  marked incomplete; dependency effects or sizes are not inferred when absent.
  An observed Fedora 44 removal preview for `bleachbit` listed removal of
  `bleachbit` and unused dependency `python3-chardet`, estimated 27 MiB freed,
  then reported “Operation aborted by the user.” The command exited nonzero
  after the explicit `--assumeno` abort; no package transaction was applied.
- **Flatpak:** An available application update candidate and versions can be
  shown, but no reliable read-only transaction plan exists. Update previews
  are incomplete; uninstall previews are unsupported. Application data is
  never deleted.
- **Snap:** An available refresh candidate can be shown, but snapd does not
  provide a reliable read-only per-snap transaction or removal plan. Update
  previews are incomplete; uninstall previews are unsupported. `--purge` is
  never used.
- **AppImage:** Update and uninstall previews are unsupported. No updater
  metadata is invented, and no desktop entry, binary, or user data is removed.

Preview and update checks are non-privileged. The Flutter process never runs
as root and receives no arbitrary command-execution API. Current operation
contracts define progress, cancellation, and authorization boundaries, but no
backend executes transactions in this milestone. The UI offers only preview
inspection and discarding a pending preview; it has no Update, Uninstall, or
approval action. A later execution milestone must revalidate the installation
identity and exact preview, then use each package manager's supported
authorization path rather than unrestricted `sudo`.

The target environment has no DNF5 daemon, so RPM previews are direct
unprivileged DNF5 queries and RPM execution authorization remains unresolved.
Flatpak and snapd expose Polkit policy/service boundaries, but this milestone
does not call them. Their availability alone is not treated as proof that an
operation can be safely authorized or previewed.

## Generate, test, and build

Install the pinned generator with:

```sh
cargo install --locked --version 2.13.0 flutter_rust_bridge_codegen
```

From the repository root, regenerate bindings with:

```sh
bash scripts/generate-bridge.sh
```

From the repository root, run:

```sh
(cd rust && cargo test && cargo build --release)
(cd apps/desktop && flutter analyze && flutter test)
(cd apps/desktop && flutter test integration_test/simple_test.dart -d linux)
(cd apps/desktop && flutter build linux --release)
```

The live integration test checks the Rust inventory against installed
RPM/Flatpak/Snap interfaces where available and verifies the Flutter screen
renders the response returned through generated FRB bindings.

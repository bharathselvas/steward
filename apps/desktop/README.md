# Steward Linux Application Manager

The desktop project targets Flutter 3.50.0 (Dart 3.14.0), Rust stable, and
`flutter_rust_bridge` 2.13.0. The FRB runtime and code generator are pinned to
2.13.0.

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
separate across scopes or launchers. Storage is explicitly **not measured**.

## Operations (Milestones 3C and 3D)

Flatpak update and uninstall workflows are implemented. A request must resolve
to one current inventory `installation_id`; display names and application IDs
are not accepted as operation targets. Before execution, Steward re-queries
inventory and Flatpak's installed ref, origin, architecture, branch, scope, and
commit. Update previews bind the candidate commit and revalidate it before
execution. A changed or ambiguous target invalidates the preview.

SQLite records operation identity, source, scope, state transitions,
timestamps, outcome, and structured errors in
`$XDG_DATA_HOME/steward/operations.sqlite3` (or
`$HOME/.local/share/steward/operations.sqlite3`). The database file is mode
`0600`. Credentials and raw command output are not persisted. A process left in
`Running` after restart is reconciled against the actual installation state;
Steward does not assume it succeeded.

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
- **Flatpak:** Uses the installed Flatpak CLI at `/usr/bin/flatpak`; no shell
  is involved and arguments are passed separately. The app ID, branch,
  architecture, and `--user` or `--system` scope come from the validated
  installation identity. Flatpak 1.18.4 has no read-only per-app transaction
  plan, so previews are **incomplete**: they identify the exact app/ref and
  known version or direct removal, but do not claim a complete list of runtime
  or dependency effects or disk impact. Required runtime changes may accompany
  an update; related refs and cleanup are excluded.

  Updates use `flatpak update --app --no-related --assumeyes`
  with the exact ref and previewed commit. Uninstalls use
  `flatpak uninstall --app --no-related --assumeyes` for the
  exact ref. Neither passes `--delete-data` or `--unused`; application data is
  retained by default, related refs and unused runtimes remain installed, and
  there is no data-deletion control in this workflow. The UI shows the
  incomplete-preview warning and requires a separate confirmation naming the
  application, operation, and scope. System-scope transactions run as the
  normal desktop user through Flatpak's native system helper and Polkit; the
  application itself is never elevated. User-scope transactions use the
  current user's installation.

  CLI progress is captured and reduced to bounded progress messages. Raw
  output is not stored. There is no running-operation cancellation in this
  milestone; a 30-minute timeout terminates the child and then verifies the
  resulting installation state. A process error is not treated as proof of
  failure or success: Steward verifies the installed ref/commit or absence
  before recording an outcome.

  A read-only live check on the Fedora host produced an incomplete
  system-scope uninstall preview for `ai.storyteller.artcraft-launcher`
  (ArtCraft Launcher), listing only that direct app target. The test then
  cancelled the preview; it did not uninstall or otherwise change the app.

  A disposable local OSTree/Flatpak fixture named
  `org.steward.TestApp` was used for destructive integration verification.
  Steward updated only the isolated user installation from commit
  `f2ceb55549d855ebc367a289185c7384814f4726881cbe6dbce56df1128fab7c` to
  `7e1dee586a02fdecba81b1da5c735c87a0f2751ef93d16cb9008fae989c52c5e`,
  re-queried inventory and confirmed the new commit, previewed and then
  uninstalled only that app installation, and verified that
  `~/.var/app/org.steward.TestApp/preserve-marker` survived under the fixture's
  isolated HOME layout. The test passed twice and did not
  touch a host Flatpak installation.
- **Snap:** Preview, refresh, and removal use snapd's local REST API over
  `/run/snapd.socket`. Steward re-queries the exact installed snap name and
  checks snapd's stable snap ID, selected app, version, revision, and tracking
  channel before approval and immediately before execution. The target key is
  canonicalized to `snap:<name>`, so multiple app launchers from one snap
  cannot start overlapping operations. Refresh posts only
  `{"action":"refresh"}` to `/v2/snaps/<name>`; it sends no channel and never
  requests a global refresh. Removal posts only `{"action":"remove"}`; it
  omits `purge`, does not remove other snaps, and does not delete data itself.
  snapd may create a restorable data snapshot according to its configuration;
  that snapshot is not the same as leaving the original data in place.

  Previews bind the selected snap, current revision/version, channel, and
  candidate revision/version when snapd provides them. The preview is always
  marked incomplete because snapd does not expose a read-only transaction
  plan. Requests include `X-Allow-Interaction: true`, leaving authentication
  to snapd's Polkit policy; Steward does not elevate itself or collect
  credentials. The async change ID is saved in SQLite before polling
  `/v2/changes/<id>`. Task progress, structured daemon errors, and abort
  requests are persisted/displayed. An abort is not described as rollback;
  Steward waits for snapd's terminal status and verifies the installed
  revision or absence before reporting success. On restart, saved change IDs
  are reconciled against snapd and current installed state. If no change ID was
  received, the operation remains partial/unknown unless the requested final
  state can be verified.

  Unit tests cover request/header construction, removal without `purge`,
  response/error parsing, change polling and terminal states, progress,
  revision-target invalidation, duplicate-operation prevention, and persisted
  change-ID recovery.

  Real transactions were verified in a disposable Fedora 44 KVM guest running
  snapd 2.77.1. The guest had no pre-existing Snaps; the only test application
  was Canonical's signed `hello-world` Snap (`buPKUD3TKqCOgLEjjHx5kSiCpIs5cMuQ`).
  Steward discovered its exact `snap:hello-world:hello-world` launcher at
  revision 28, previewed candidate revision 29, and refreshed only that Snap.
  snapd change 4 completed successfully; Steward recorded the change ID and
  progress, verified version 6.4/revision 29 and unchanged `latest/stable`
  tracking, and persisted a successful operation.

  Steward then previewed and removed only the same Snap without `purge`.
  snapd change 5 completed successfully, reported the `save-snapshot` task,
  and Steward confirmed the Snap was absent from inventory and recorded the
  successful result. A marker written to the fixture user's
  `~/snap/hello-world/common` was absent from the original path after removal
  but present inside snapd's automatic snapshot export. This verifies snapshot
  preservation, not retention of the original data directory.

  An initial removal request without an authorization grant was denied by
  snapd (`access denied`); the Snap remained installed. The successful guest
  transactions then used a VM-local Polkit rule granting only the test user
  `io.snapcraft.snapd.manage`. This exercised snapd's authorization path but
  not an interactive desktop Polkit authentication prompt. Recovery was also
  verified in a fresh process using actual completed change IDs after
  simulating a persisted `Running` record. Killing Steward while a snapd change
  was active was attempted, but the short transaction completed before the
  process-kill request reached it; active-change process interruption remains
  unverified. No host Snap installation or host Snap data was modified.
- **AppImage:** Update and uninstall previews are unsupported. No updater
  metadata is invented, and no desktop entry, binary, or user data is removed.

Flutter passes an operation ID to the Rust API; it cannot provide executable
paths, arbitrary arguments, or substitute a target after preview. Rust owns
target resolution, validation, fixed executable selection, process execution,
Polkit handoff, result verification, and persistence. Steward and Flutter never
run as root and do not use `sudo`.

The target environment has no DNF5 daemon, so RPM previews are direct
unprivileged DNF5 queries and RPM execution authorization remains unresolved.
AppImage transactions remain disabled. Flatpak destructive operations were
verified against the disposable user installation described above; no
existing application was changed. Snap operation code has been unit tested and
exercised against real single-Snap refresh and non-purge removal transactions
in the disposable guest. The live host Snap installations were read only. A
real desktop Polkit authentication prompt and an actual process restart during
an active change have not been verified. The live host Flatpak test only
creates and cancels a read-only system-scope uninstall preview.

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
(cd apps/desktop && flutter build linux --release)
```

The Linux integration tests include read-only live inventory/update queries and
a DNF `--assumeno` preview. Run them with an isolated data directory so
operation-preview history is not written to the user's normal Steward
database:

```sh
verification_data="$(mktemp -d)"
trap 'rm -rf "$verification_data"' EXIT
(cd apps/desktop && XDG_DATA_HOME="$verification_data" flutter test integration_test -d linux)
```

They verify the Rust inventory and update responses over generated FRB bindings,
and exercise an RPM preview without applying a package transaction.

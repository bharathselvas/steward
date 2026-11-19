import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/main.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/inventory/updates.dart';
import 'package:steward/src/rust/operations/model.dart';

void main() {
  testWidgets('keeps the application available during operation recovery', (
    tester,
  ) async {
    final recovery = Completer<OperationHistorySnapshot>();
    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(
          loadInventory: () async =>
              const InventorySnapshot(applications: [], sources: []),
          recoverOperations: () => recovery.future,
        ),
      ),
    );
    await tester.pump();

    expect(find.text('Installed applications'), findsOneWidget);
    expect(find.text('Reconciling interrupted operations'), findsOneWidget);

    recovery.complete(const OperationHistorySnapshot(entries: []));
    await tester.pump();
    expect(find.text('Reconciling interrupted operations'), findsNothing);
  });

  testWidgets('renders discovered applications and backend status', (
    tester,
  ) async {
    final snapshot = InventorySnapshot(
      applications: [_application()],
      sources: [
        _source(
          InstallationSource.flatpak,
          InstallationScope.user,
          BackendState.available,
          1,
        ),
        _source(
          InstallationSource.snap,
          InstallationScope.system,
          BackendState.unavailable,
          0,
          message: 'snapd is unavailable',
        ),
      ],
    );

    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(loadInventory: () async => snapshot),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Installed applications'), findsOneWidget);
    expect(find.text('Bitwarden'), findsOneWidget);
    expect(
      find.text('Flatpak · User · Version 2025.1 · Storage not measured'),
      findsOneWidget,
    );
    expect(find.text('Snap · snapd-managed'), findsOneWidget);
    expect(find.textContaining('snapd is unavailable'), findsOneWidget);
  });

  testWidgets('shows an honest empty state when sources fail', (tester) async {
    final snapshot = InventorySnapshot(
      applications: const [],
      sources: [
        _source(
          InstallationSource.snap,
          InstallationScope.system,
          BackendState.failed,
          0,
          message: 'API request failed',
        ),
      ],
    );

    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(loadInventory: () async => snapshot),
      ),
    );
    await tester.pumpAndSettle();

    expect(
      find.text('No applications could be loaded. Check source status above.'),
      findsOneWidget,
    );
    expect(find.textContaining('API request failed'), findsOneWidget);
  });

  testWidgets('refresh requests a new inventory snapshot', (tester) async {
    var calls = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(
          loadInventory: () async {
            calls++;
            return InventorySnapshot(
              applications: [_application(name: 'Application $calls')],
              sources: [
                _source(
                  InstallationSource.flatpak,
                  InstallationScope.user,
                  BackendState.available,
                  1,
                ),
              ],
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('Application 1'), findsOneWidget);

    await tester.tap(find.byTooltip('Refresh applications'));
    await tester.pumpAndSettle();

    expect(calls, 2);
    expect(find.text('Application 2'), findsOneWidget);
  });

  testWidgets('surfaces bridge failures with a retry action', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(
          loadInventory: () => Future.error(StateError('bridge failed')),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Could not load installed applications'), findsOneWidget);
    expect(find.textContaining('bridge failed'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
  });

  testWidgets(
    'shows update versions and source failures without install actions',
    (tester) async {
      final snapshot = UpdateSnapshot(
        checkedAtEpochMs: BigInt.from(123),
        results: [
          _update(
            id: 'rpm:example:/usr/share/applications/example.desktop',
            source: InstallationSource.rpm,
            status: UpdateAvailability.available,
            installedVersion: '1.0',
            availableVersion: '2.0-1.fc44',
            availableOrigin: 'updates',
          ),
          _update(
            id: 'flatpak:user:org.example.App:x86_64:stable',
            source: InstallationSource.flatpak,
            scope: InstallationScope.user,
            status: UpdateAvailability.checkFailed,
            error: const UpdateError(
              code: UpdateErrorCode.metadataUnavailable,
              message: 'remote is disabled',
            ),
          ),
        ],
        sources: [
          _updateSource(
            InstallationSource.rpm,
            InstallationScope.system,
            UpdateCheckStatus.checked,
          ),
          _updateSource(
            InstallationSource.flatpak,
            InstallationScope.user,
            UpdateCheckStatus.partial,
            message: 'One remote failed',
          ),
        ],
      );

      await tester.pumpWidget(
        MaterialApp(home: UpdatesScreen(loadUpdates: () async => snapshot)),
      );
      await tester.pumpAndSettle();

      expect(find.text('Updates'), findsOneWidget);
      expect(find.text('Example Browser'), findsNWidgets(2));
      expect(find.text('Inspect preview'), findsOneWidget);
      expect(
        find.textContaining('Available version 2.0-1.fc44'),
        findsOneWidget,
      );
      expect(find.textContaining('remote is disabled'), findsOneWidget);
      expect(
        find.textContaining('Failed checks are not treated as up to date'),
        findsOneWidget,
      );
      expect(find.byTooltip('Install update'), findsNothing);
    },
  );

  testWidgets('shows non-Flatpak previews without transaction actions', (
    tester,
  ) async {
    var discardCalls = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'rpm:example:/usr/share/applications/example.desktop',
          operationType: OperationType.update,
          loadPreview: (_, _) async => _operationPreview(),
          discardPreview: (operationId) async {
            discardCalls++;
            expect(operationId, 'operation-1');
            return const OperationCommandResult(
              operationId: OperationId(value: 'operation-1'),
              state: OperationState.cancelled,
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Update preview'), findsOneWidget);
    expect(
      find.text('Preview only — this backend cannot change packages.'),
      findsOneWidget,
    );
    expect(find.text('Example Browser'), findsOneWidget);
    expect(find.text('example-package'), findsOneWidget);
    expect(find.text('Inspect preview'), findsNothing);
    expect(find.text('Update now'), findsNothing);
    expect(find.text('Confirm and update'), findsNothing);

    await tester.tap(find.text('Discard preview'));
    await tester.pumpAndSettle();

    expect(discardCalls, 1);
    expect(
      find.text('Preview discarded. No package changes were made.'),
      findsOneWidget,
    );
  });

  testWidgets('requires exact Flatpak confirmation before execution', (
    tester,
  ) async {
    var confirmCalls = 0;
    var executeCalls = 0;
    var refreshCalls = 0;
    final candidateCommit = List<String>.filled(64, 'b').join();
    final preview = _flatpakOperationPreview(proposedCommit: candidateCommit);
    final completed = _flatpakOperationPreview(
      state: OperationState.completed,
      confirmationStatus: ConfirmationStatus.confirmed,
      progress: null,
      result: const OperationResult(
        outcome: OperationOutcome.succeeded,
        message:
            'Flatpak transaction completed and installation state verified.',
      ),
    );

    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: preview.target.installation.value,
          operationType: OperationType.update,
          loadPreview: (_, _) async => preview,
          confirm: (operationId) async {
            confirmCalls++;
            expect(operationId, 'operation-flatpak');
            return const OperationCommandResult(
              operationId: OperationId(value: 'operation-flatpak'),
              state: OperationState.awaitingAuthorization,
            );
          },
          execute: (operationId) async {
            executeCalls++;
            expect(operationId, 'operation-flatpak');
            return completed;
          },
          loadStatus: (_) async => completed,
          refreshInventory: () async {
            refreshCalls++;
          },
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Confirm and update'), findsOneWidget);
    expect(find.textContaining('Runtime/dependency'), findsOneWidget);
    await tester.tap(find.text('Confirm and update'));
    await tester.pumpAndSettle();

    expect(find.text('Confirm Flatpak update'), findsOneWidget);
    expect(find.textContaining('org.example.App'), findsNWidgets(2));
    expect(
      find.textContaining('Candidate commit: $candidateCommit'),
      findsOneWidget,
    );
    expect(confirmCalls, 0);
    expect(executeCalls, 0);

    await tester.tap(find.text('Confirm update'));
    await tester.pump(const Duration(milliseconds: 701));
    await tester.pumpAndSettle();

    expect(confirmCalls, 1);
    expect(executeCalls, 1);
    expect(refreshCalls, 1);
    expect(find.text('succeeded'), findsOneWidget);
  });

  testWidgets('Snap refresh preview shows exact revision and confirmation', (
    tester,
  ) async {
    var confirmCalls = 0;
    var executeCalls = 0;
    final preview = _snapOperationPreview();
    final completed = _snapOperationPreview(
      state: OperationState.completed,
      confirmationStatus: ConfirmationStatus.confirmed,
      result: const OperationResult(
        outcome: OperationOutcome.succeeded,
        message: 'Snap refresh verified.',
      ),
    );
    expect(preview.state, OperationState.awaitingConfirmation);
    expect(preview.confirmationStatus, ConfirmationStatus.pending);
    expect(preview.previewStatus, PreviewStatus.incomplete);
    expect(
      preview.authorizationRequirement,
      AuthorizationRequirement.polkitRequired,
    );

    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'snap:example:example',
          operationType: OperationType.update,
          loadPreview: (_, _) async => preview,
          confirm: (operationId) async {
            confirmCalls++;
            expect(operationId, 'operation-snap');
            return const OperationCommandResult(
              operationId: OperationId(value: 'operation-snap'),
              state: OperationState.awaitingAuthorization,
            );
          },
          execute: (_) async {
            executeCalls++;
            return completed;
          },
          loadStatus: (_) async => completed,
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(
      find.text('Snap operations are available after confirmation.'),
      findsOneWidget,
    );
    expect(
      find.textContaining('Operation awaitingConfirmation'),
      findsOneWidget,
    );
    await tester.drag(find.byType(ListView).first, const Offset(0, -900));
    await tester.pumpAndSettle();
    expect(find.text('Confirm and update'), findsOneWidget);
    await tester.tap(find.text('Confirm and update').first);
    await tester.pumpAndSettle();

    expect(find.text('Confirm Snap refresh'), findsOneWidget);
    expect(find.textContaining('Snap: example'), findsWidgets);
    expect(find.textContaining('Current revision: 10'), findsOneWidget);
    expect(
      find.textContaining('Tracking channel: latest/stable'),
      findsWidgets,
    );
    expect(
      find.textContaining('snapd may request authorization through Polkit.'),
      findsOneWidget,
    );

    await tester.tap(find.text('Confirm update'));
    await tester.pump(const Duration(milliseconds: 701));
    await tester.pumpAndSettle();

    expect(confirmCalls, 1);
    expect(executeCalls, 1);
    expect(find.text('succeeded'), findsOneWidget);
  });

  testWidgets('Snap uninstall confirmation explains non-purge snapshots', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'snap:example:example',
          operationType: OperationType.uninstall,
          loadPreview: (_, _) async =>
              _snapOperationPreview(operationType: OperationType.uninstall),
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.drag(find.byType(ListView).first, const Offset(0, -900));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Confirm and uninstall').first);
    await tester.pumpAndSettle();

    expect(find.text('Confirm Snap removal'), findsOneWidget);
    expect(find.textContaining('Purge is not requested'), findsOneWidget);
    expect(
      find.textContaining('original data is not left in place'),
      findsOneWidget,
    );
  });

  testWidgets('operation history is reachable and shows persisted results', (
    tester,
  ) async {
    final history = OperationHistorySnapshot(
      entries: [
        OperationHistoryEntry(
          operationId: const OperationId(value: 'history-snap'),
          operationType: OperationType.update,
          targetInstallation: const InstallationIdentity(value: 'snap:example'),
          targetDisplayName: 'Example Snap',
          source: InstallationSource.snap,
          scope: InstallationScope.system,
          state: OperationState.completed,
          outcome: OperationOutcome.succeeded,
        ),
      ],
    );
    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(
          loadInventory: () async =>
              const InventorySnapshot(applications: [], sources: []),
          loadHistory: () async => history,
        ),
      ),
    );
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('Operation history'));
    await tester.pumpAndSettle();

    expect(find.text('Operation history'), findsOneWidget);
    expect(find.text('update · Example Snap'), findsOneWidget);
    expect(find.textContaining('succeeded'), findsOneWidget);
  });

  testWidgets('marks AppImage checks unsupported and refreshes update data', (
    tester,
  ) async {
    var calls = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: UpdatesScreen(
          loadUpdates: () async {
            calls++;
            return UpdateSnapshot(
              results: [
                _update(
                  id: 'appimage:/opt/example.AppImage:example.desktop',
                  source: InstallationSource.appImage,
                  scope: InstallationScope.user,
                  status: UpdateAvailability.unsupported,
                ),
              ],
              sources: [
                _updateSource(
                  InstallationSource.appImage,
                  InstallationScope.unknown,
                  UpdateCheckStatus.unsupported,
                  message: 'No verified updater is registered',
                ),
              ],
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(calls, 1);
    expect(find.textContaining('Update check unsupported'), findsOneWidget);
    expect(
      find.textContaining('No verified updater is registered'),
      findsOneWidget,
    );

    await tester.tap(find.byTooltip('Refresh update checks'));
    await tester.pumpAndSettle();

    expect(calls, 2);
  });

  testWidgets('shows update bridge errors with retry', (tester) async {
    await tester.pumpWidget(
      MaterialApp(
        home: UpdatesScreen(
          loadUpdates: () => Future.error(StateError('update bridge failed')),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Could not check for updates'), findsOneWidget);
    expect(find.textContaining('update bridge failed'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
  });
}

InstalledApplication _application({String name = 'Bitwarden'}) =>
    InstalledApplication(
      installationId: 'flatpak:user:com.bitwarden.desktop',
      applicationIdentifier: 'com.bitwarden.desktop',
      packageName: null,
      displayName: name,
      source: InstallationSource.flatpak,
      version: '2025.1',
      architecture: 'x86_64',
      scope: InstallationScope.user,
      installationLocation: '/home/user/.local/share/flatpak',
      publisher: null,
      origin: 'flathub',
      branch: 'stable',
      management: const ManagementCapabilities(
        canUpdate: false,
        canUninstall: false,
      ),
      storageStatus: StorageMeasurementStatus.notMeasured,
    );

InventorySourceStatus _source(
  InstallationSource source,
  InstallationScope scope,
  BackendState state,
  int count, {
  String? message,
}) => InventorySourceStatus(
  source: source,
  scope: scope,
  state: state,
  applicationCount: count,
  message: message,
);

UpdateRecord _update({
  required String id,
  required InstallationSource source,
  InstallationScope scope = InstallationScope.system,
  UpdateAvailability status = UpdateAvailability.upToDate,
  String? installedVersion,
  String? availableVersion,
  String? availableOrigin,
  UpdateError? error,
}) => UpdateRecord(
  installationId: id,
  applicationIdentifier: 'org.example.App',
  packageName: 'example-package',
  displayName: 'Example Browser',
  source: source,
  scope: scope,
  installedVersion: installedVersion,
  availableVersion: availableVersion,
  architecture: 'x86_64',
  availableOrigin: availableOrigin,
  targetKind: UpdateTargetKind.application,
  status: status,
  error: error,
);

OperationPreview _operationPreview() => const OperationPreview(
  operationId: OperationId(value: 'operation-1'),
  operationType: OperationType.update,
  target: OperationTarget(
    installation: InstallationIdentity(
      value: 'rpm:example:/usr/share/applications/example.desktop',
    ),
    displayName: 'Example Browser',
    source: InstallationSource.rpm,
    scope: InstallationScope.system,
  ),
  state: OperationState.awaitingConfirmation,
  previewStatus: PreviewStatus.incomplete,
  affectedPackages: [
    AffectedPackage(
      packageName: 'example-package',
      architecture: 'x86_64',
      installedVersion: '1.0',
      proposedVersion: '2.0',
      change: PackageChangeKind.update,
      isTarget: true,
    ),
  ],
  dependenciesAdded: [],
  dependenciesRemoved: [],
  dependencyEffectsComplete: false,
  warnings: [
    OperationWarning(
      code: OperationWarningCode.dependenciesNotResolved,
      severity: WarningSeverity.caution,
      message: 'Dependency changes are incomplete.',
    ),
  ],
  authorizationRequirement: AuthorizationRequirement.polkitUnavailable,
  confirmationStatus: ConfirmationStatus.pending,
  previewText: 'DNF5 transaction preview',
);

OperationPreview _flatpakOperationPreview({
  OperationState state = OperationState.awaitingConfirmation,
  ConfirmationStatus confirmationStatus = ConfirmationStatus.pending,
  OperationProgress? progress,
  OperationResult? result,
  String? proposedCommit,
}) => OperationPreview(
  operationId: const OperationId(value: 'operation-flatpak'),
  operationType: OperationType.update,
  target: OperationTarget(
    installation: const InstallationIdentity(
      value: 'flatpak:user:org.example.App:x86_64:stable',
    ),
    displayName: 'Example App',
    source: InstallationSource.flatpak,
    scope: InstallationScope.user,
    applicationIdentifier: 'org.example.App',
    architecture: 'x86_64',
    branch: 'stable',
    origin: 'flathub',
    installedVersion: '1.0',
    installedCommit: List<String>.filled(64, 'a').join(),
    proposedVersion: '2.0',
    proposedCommit: proposedCommit ?? List<String>.filled(64, 'b').join(),
    previewFingerprint: 'operation-flatpak',
  ),
  state: state,
  previewStatus: PreviewStatus.incomplete,
  affectedPackages: const [
    AffectedPackage(
      packageName: 'org.example.App',
      architecture: 'x86_64',
      installedVersion: '1.0',
      proposedVersion: '2.0',
      change: PackageChangeKind.update,
      isTarget: true,
    ),
  ],
  dependenciesAdded: const [],
  dependenciesRemoved: const [],
  dependencyEffectsComplete: false,
  warnings: const [
    OperationWarning(
      code: OperationWarningCode.incompletePreview,
      severity: WarningSeverity.caution,
      message: 'Runtime/dependency effects are not fully enumerated.',
    ),
  ],
  authorizationRequirement: AuthorizationRequirement.notRequired,
  confirmationStatus: confirmationStatus,
  progress: progress,
  result: result,
);

OperationPreview _snapOperationPreview({
  OperationType operationType = OperationType.update,
  OperationState state = OperationState.awaitingConfirmation,
  ConfirmationStatus confirmationStatus = ConfirmationStatus.pending,
  OperationResult? result,
}) => OperationPreview(
  operationId: const OperationId(value: 'operation-snap'),
  operationType: operationType,
  target: const OperationTarget(
    installation: InstallationIdentity(value: 'snap:example'),
    displayName: 'Example Snap',
    source: InstallationSource.snap,
    scope: InstallationScope.system,
    applicationIdentifier: 'org.example.App',
    branch: 'latest/stable',
    backendIdentity: 'snap-store-id',
    installedVersion: '1.0',
    installedRevision: '10',
    proposedVersion: '2.0',
    proposedRevision: '20',
    previewFingerprint: 'snap-fingerprint',
  ),
  state: state,
  previewStatus: PreviewStatus.incomplete,
  affectedPackages: [
    AffectedPackage(
      packageName: 'example',
      installedVersion: '1.0',
      proposedVersion: operationType == OperationType.update ? '2.0' : null,
      change: operationType == OperationType.update
          ? PackageChangeKind.update
          : PackageChangeKind.remove,
      isTarget: true,
    ),
  ],
  dependenciesAdded: const [],
  dependenciesRemoved: const [],
  dependencyEffectsComplete: false,
  warnings: const [
    OperationWarning(
      code: OperationWarningCode.incompletePreview,
      severity: WarningSeverity.caution,
      message: 'snapd transaction effects are not fully enumerable.',
    ),
  ],
  authorizationRequirement: AuthorizationRequirement.polkitRequired,
  confirmationStatus: confirmationStatus,
  result: result,
  previewText: 'Snap: example\nInstalled version: 1.0\nInstalled revision: 10\nTracking channel: latest/stable',
);

UpdateSourceStatus _updateSource(
  InstallationSource source,
  InstallationScope scope,
  UpdateCheckStatus status, {
  String? message,
}) => UpdateSourceStatus(
  source: source,
  scope: scope,
  status: status,
  message: message,
);

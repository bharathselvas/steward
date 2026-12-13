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

    recovery.complete(
      const OperationHistorySnapshot(entries: [], updateAll: []),
    );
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
    expect(find.text('2025.1'), findsOneWidget);
    expect(find.text('Flatpak · User'), findsOneWidget);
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
      expect(find.text('Update…'), findsOneWidget);
      expect(find.textContaining('1.0 → 2.0-1.fc44'), findsOneWidget);
      await tester.drag(find.byType(ListView).first, const Offset(0, -900));
      await tester.pumpAndSettle();
      expect(find.textContaining('remote is disabled'), findsOneWidget);
      expect(
        find.textContaining('Failed checks are not treated as up to date'),
        findsOneWidget,
      );
      expect(find.byTooltip('Install update'), findsNothing);
    },
  );

  testWidgets(
    'keeps RPM execution disabled when authorization is unavailable',
    (tester) async {
      var discardCalls = 0;
      await tester.pumpWidget(
        MaterialApp(
          home: OperationPreviewScreen(
            installationId:
                'rpm:example:/usr/share/applications/example.desktop',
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

      expect(find.text('Review update'), findsOneWidget);
      expect(find.text('Steward won\'t run this update'), findsOneWidget);
      expect(find.text('Example Browser'), findsWidgets);
      expect(find.text('example-package'), findsOneWidget);
      expect(find.text('Update…'), findsNothing);
      expect(find.text('Update now'), findsNothing);
      expect(find.text('Confirm and update'), findsNothing);

      await tester.tap(find.text('Discard preview'));
      await tester.pumpAndSettle();

      expect(discardCalls, 1);
      expect(
        find.text('Preview discarded. No package changes were made.'),
        findsOneWidget,
      );
    },
  );

  testWidgets('blocks RPM execution when the transaction plan is incomplete', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'rpm:example:/usr/share/applications/example.desktop',
          operationType: OperationType.update,
          loadPreview: (_, _) async =>
              _rpmOperationPreview(previewStatus: PreviewStatus.incomplete),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Steward won\'t run this update'), findsOneWidget);
    expect(
      find.text('The PackageKit transaction plan is incomplete.'),
      findsOneWidget,
    );
    expect(find.text('Confirm and update'), findsNothing);
  });

  testWidgets('requires exact RPM confirmation before execution', (
    tester,
  ) async {
    var confirmCalls = 0;
    var executeCalls = 0;
    var refreshCalls = 0;
    final preview = _rpmOperationPreview();
    final completed = _rpmOperationPreview(
      state: OperationState.completed,
      confirmationStatus: ConfirmationStatus.confirmed,
      result: const OperationResult(
        outcome: OperationOutcome.succeeded,
        message: 'RPM package version verified.',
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
            expect(operationId, 'operation-rpm');
            return const OperationCommandResult(
              operationId: OperationId(value: 'operation-rpm'),
              state: OperationState.awaitingAuthorization,
            );
          },
          execute: (operationId) async {
            executeCalls++;
            expect(operationId, 'operation-rpm');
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

    expect(find.text('Nothing changes until you confirm'), findsOneWidget);
    await tester.tap(find.text('Confirm and update'));
    await tester.pumpAndSettle();
    expect(find.text('Confirm RPM update'), findsOneWidget);
    expect(
      find.textContaining('RPM package: example (x86_64)'),
      findsOneWidget,
    );
    expect(
      find.textContaining('Only this package ID is requested'),
      findsOneWidget,
    );
    expect(find.textContaining('authorization through Polkit'), findsOneWidget);
    expect(confirmCalls, 0);
    expect(executeCalls, 0);

    await tester.tap(find.text('Confirm update'));
    await tester.pump(const Duration(milliseconds: 701));
    await tester.pumpAndSettle();
    expect(confirmCalls, 1);
    expect(executeCalls, 1);
    expect(refreshCalls, 1);
    expect(find.textContaining('was updated'), findsOneWidget);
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
    expect(find.textContaining('Runtime/dependency'), findsWidgets);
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
    expect(find.textContaining('was updated'), findsOneWidget);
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

    expect(find.text('Nothing changes until you confirm'), findsOneWidget);
    expect(
      find.textContaining('Operation Awaiting confirmation'),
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
    expect(find.textContaining('was updated'), findsOneWidget);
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
      updateAll: [],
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
    expect(find.text('Update · Example Snap'), findsOneWidget);
    expect(find.textContaining('Succeeded'), findsOneWidget);

    await tester.tap(find.byTooltip('Refresh operation history'));
    await tester.pumpAndSettle();
    expect(find.text('Update · Example Snap'), findsOneWidget);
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

  testWidgets(
    'Update All confirms sequential updates and reports partial results',
    (tester) async {
      var confirmationCalls = 0;
      var executionCalls = 0;
      var refreshCalls = 0;
      final update = _update(
        id: 'flatpak:user:org.example.App:x86_64:stable',
        source: InstallationSource.flatpak,
        scope: InstallationScope.user,
        status: UpdateAvailability.available,
        installedVersion: '1.0',
        availableVersion: '2.0',
      );
      final appImageUpdate = _update(
        id: 'appimage:/home/user/Applications/example.AppImage:example.desktop',
        source: InstallationSource.appImage,
        scope: InstallationScope.user,
        status: UpdateAvailability.unsupported,
      );
      final terminal = UpdateAllPreview(
        operationId: const OperationId(value: 'update-all-1'),
        state: UpdateAllState.partiallyCompleted,
        items: [
          UpdateAllItem(
            update: update,
            state: UpdateAllItemState.succeeded,
            operationId: const OperationId(value: 'child-1'),
            operation: _flatpakOperationPreview(
              state: OperationState.completed,
              confirmationStatus: ConfirmationStatus.confirmed,
              result: const OperationResult(
                outcome: OperationOutcome.succeeded,
                message: 'Flatpak update verified.',
              ),
            ),
            remainingPending: false,
          ),
          UpdateAllItem(
            update: appImageUpdate,
            state: UpdateAllItemState.unsupported,
            remainingPending: false,
          ),
        ],
        sources: [
          _updateSource(
            InstallationSource.flatpak,
            InstallationScope.user,
            UpdateCheckStatus.checked,
          ),
          _updateSource(
            InstallationSource.appImage,
            InstallationScope.unknown,
            UpdateCheckStatus.unsupported,
            message: 'No verified updater is registered',
          ),
        ],
        cancellationRequested: false,
      );

      await tester.pumpWidget(
        MaterialApp(
          home: UpdateAllScreen(
            loadPreview: () async => UpdateAllPreview(
              operationId: const OperationId(value: 'update-all-1'),
              state: UpdateAllState.awaitingConfirmation,
              items: [
                UpdateAllItem(
                  update: update,
                  state: UpdateAllItemState.ready,
                  operationId: const OperationId(value: 'child-1'),
                  operation: _flatpakOperationPreview(),
                  remainingPending: true,
                ),
                UpdateAllItem(
                  update: appImageUpdate,
                  state: UpdateAllItemState.unsupported,
                  remainingPending: false,
                ),
              ],
              sources: terminal.sources,
              cancellationRequested: false,
            ),
            loadStatus: (_) async => terminal,
            confirm: (operationId) async {
              confirmationCalls++;
              expect(operationId, 'update-all-1');
              return const UpdateAllCommandResult(
                operationId: OperationId(value: 'update-all-1'),
                state: UpdateAllState.approved,
              );
            },
            execute: (operationId) async {
              executionCalls++;
              expect(operationId, 'update-all-1');
              return terminal;
            },
            cancel: (_) async => const UpdateAllCommandResult(
              operationId: OperationId(value: 'update-all-1'),
              state: UpdateAllState.cancelled,
            ),
            refreshInventory: () async {
              refreshCalls++;
            },
          ),
        ),
      );
      await tester.pumpAndSettle();

      expect(find.text('Review 1 update'), findsOneWidget);
      expect(find.text('Example Browser'), findsNWidgets(2));
      expect(find.text('Flatpak updates'), findsOneWidget);
      await tester.drag(find.byType(ListView).last, const Offset(0, -900));
      await tester.pumpAndSettle();
      expect(find.text('AppImage updates'), findsOneWidget);
      await tester.tap(find.text('Update 1 application'));
      await tester.pumpAndSettle();

      expect(find.text('Confirm Update All'), findsOneWidget);
      expect(
        find.textContaining('Run 1 validated update sequentially'),
        findsOneWidget,
      );
      expect(confirmationCalls, 0);
      expect(executionCalls, 0);

      await tester.tap(find.text('Confirm updates'));
      await tester.pumpAndSettle();

      expect(confirmationCalls, 1);
      expect(executionCalls, 1);
      expect(refreshCalls, 1);
      expect(find.text('Some updates need attention'), findsOneWidget);
      expect(find.textContaining('1 succeeded'), findsOneWidget);
      await tester.drag(find.byType(ListView).last, const Offset(0, -900));
      await tester.pumpAndSettle();
      expect(find.textContaining('Unsupported'), findsWidgets);
    },
  );

  testWidgets('leaving an unconfirmed preview releases it', (tester) async {
    final released = <String>[];
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'flatpak:user:org.example.App:x86_64:stable',
          operationType: OperationType.update,
          loadPreview: (_, _) async => _flatpakOperationPreview(),
          discardPreview: (operationId) async {
            released.add(operationId);
            return OperationCommandResult(
              operationId: OperationId(value: operationId),
            );
          },
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(released, isEmpty);

    await tester.pumpWidget(const SizedBox());
    expect(released, [_flatpakOperationPreview().operationId.value]);
  });

  testWidgets('leaving Update All before confirming cancels the batch', (
    tester,
  ) async {
    final cancelled = <String>[];
    await tester.pumpWidget(
      MaterialApp(
        home: UpdateAllScreen(
          loadPreview: () async => const UpdateAllPreview(
            operationId: OperationId(value: 'abandoned-batch'),
            state: UpdateAllState.awaitingConfirmation,
            items: [],
            sources: [],
            cancellationRequested: false,
          ),
          loadStatus: (_) => throw StateError('not executed'),
          confirm: (_) => throw StateError('not confirmed'),
          execute: (_) => throw StateError('not executed'),
          cancel: (operationId) async {
            cancelled.add(operationId);
            return UpdateAllCommandResult(
              operationId: OperationId(value: operationId),
            );
          },
          refreshInventory: () async {},
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(cancelled, isEmpty);

    await tester.pumpWidget(const SizedBox());
    expect(cancelled, ['abandoned-batch']);
  });

  testWidgets('a refused uninstall says so once and offers no confirm', (
    tester,
  ) async {
    const reason = 'It would also remove Photo Viewer.';
    const error = OperationError(
      code: OperationErrorCode.dependencyResolutionFailed,
      message: reason,
    );
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'rpm:kstars:/usr/share/applications/kstars.desktop',
          operationType: OperationType.uninstall,
          loadPreview: (_, _) async => _rpmRemovalPreview(
            state: OperationState.failed,
            previewStatus: PreviewStatus.unsupported,
            confirmationStatus: ConfirmationStatus.notApplicable,
            error: error,
            result: const OperationResult(
              outcome: OperationOutcome.failed,
              message: reason,
              error: error,
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Steward won\'t run this uninstall'), findsOneWidget);
    expect(find.text('The uninstall failed'), findsNothing);
    expect(find.textContaining(reason), findsOneWidget);
    expect(find.text('What this would have changed'), findsOneWidget);
    expect(find.textContaining('asked for your password'), findsNothing);
    expect(find.text('Confirm and uninstall'), findsNothing);
  });

  testWidgets('unused dependencies are listed once and named before removal', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1200, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'rpm:kstars:/usr/share/applications/kstars.desktop',
          operationType: OperationType.uninstall,
          loadPreview: (_, _) async => _rpmRemovalPreview(),
          discardPreview: (id) async =>
              OperationCommandResult(operationId: OperationId(value: id)),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('libindi'), findsOneWidget);
    expect(find.text('1 other package will also be removed.'), findsOneWidget);

    await tester.tap(find.text('Confirm and uninstall'));
    await tester.pumpAndSettle();
    expect(find.text('libindi'), findsNWidgets(2));
    expect(find.text('Remove 2 packages'), findsOneWidget);
  });

  testWidgets('removing a second application needs its own tick', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1200, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        home: OperationPreviewScreen(
          installationId: 'rpm:notebook:/usr/share/applications/n.desktop',
          operationType: OperationType.uninstall,
          loadPreview: (_, _) async => _rpmRemovalPreview(
            warnings: const [
              OperationWarning(
                code: OperationWarningCode.alsoRemovesApplications,
                severity: WarningSeverity.critical,
                message: 'JupyterLab',
              ),
            ],
          ),
          discardPreview: (id) async =>
              OperationCommandResult(operationId: OperationId(value: id)),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(find.text('This also removes: JupyterLab'), findsOneWidget);

    await tester.tap(find.text('Confirm and uninstall'));
    await tester.pumpAndSettle();
    VoidCallback? removeAction() => tester
        .widget<FilledButton>(
          find.ancestor(
            of: find.text('Remove 2 packages'),
            matching: find.byType(FilledButton),
          ),
        )
        .onPressed;
    expect(removeAction(), isNull);

    await tester.tap(find.text('Also remove JupyterLab'));
    await tester.pump();
    expect(removeAction(), isNotNull);
  });

  testWidgets('no updates never claims the system is certainly current', (
    tester,
  ) async {
    await tester.pumpWidget(
      MaterialApp(
        home: UpdatesScreen(
          loadUpdates: () async => UpdateSnapshot(
            results: const [],
            sources: [
              _updateSource(
                InstallationSource.rpm,
                InstallationScope.system,
                UpdateCheckStatus.checked,
              ),
            ],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('No updates found'), findsOneWidget);
    expect(find.text('Everything is up to date'), findsNothing);
    expect(find.textContaining('can be some hours old'), findsOneWidget);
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
      storage: const StorageBreakdown(
        applicationOwned: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'Not measured.',
        ),
        packageOwned: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'Not measured.',
        ),
        sharedDependencies: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'Not measured.',
        ),
        cachedDownloads: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'Not measured.',
        ),
        userData: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'Not measured.',
        ),
        total: StorageValue(
          status: StorageMeasurementStatus.unknown,
          explanation: 'A complete per-application total is unavailable.',
        ),
      ),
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

OperationPreview _rpmOperationPreview({
  OperationState state = OperationState.awaitingConfirmation,
  PreviewStatus previewStatus = PreviewStatus.complete,
  ConfirmationStatus confirmationStatus = ConfirmationStatus.pending,
  OperationResult? result,
}) => OperationPreview(
  operationId: const OperationId(value: 'operation-rpm'),
  operationType: OperationType.update,
  target: const OperationTarget(
    installation: InstallationIdentity(
      value: 'rpm:example:/usr/share/applications/example.desktop',
    ),
    displayName: 'Example Browser',
    source: InstallationSource.rpm,
    scope: InstallationScope.system,
    applicationIdentifier: 'example.desktop',
    architecture: 'x86_64',
    origin: 'updates',
    backendIdentity: 'example;2.0-1.fc44;x86_64;updates',
    installedVersion: '1.0-1.fc44',
    proposedVersion: '2.0-1.fc44',
  ),
  state: state,
  previewStatus: previewStatus,
  affectedPackages: const [
    AffectedPackage(
      packageName: 'example',
      architecture: 'x86_64',
      installedVersion: '1.0-1.fc44',
      proposedVersion: '2.0-1.fc44',
      change: PackageChangeKind.update,
      isTarget: true,
    ),
    AffectedPackage(
      packageName: 'example-lib',
      architecture: 'x86_64',
      proposedVersion: '2.0-1.fc44',
      change: PackageChangeKind.update,
      isTarget: false,
    ),
  ],
  dependenciesAdded: const [],
  dependenciesRemoved: const [],
  dependencyEffectsComplete: true,
  warnings: const [],
  authorizationRequirement: AuthorizationRequirement.polkitRequired,
  confirmationStatus: confirmationStatus,
  result: result,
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

/// A plan as the RPM backend returns it: the dependency appears both in
/// `affectedPackages` and in `dependenciesRemoved`.
OperationPreview _rpmRemovalPreview({
  OperationState state = OperationState.awaitingConfirmation,
  PreviewStatus previewStatus = PreviewStatus.complete,
  ConfirmationStatus confirmationStatus = ConfirmationStatus.pending,
  OperationError? error,
  OperationResult? result,
  List<OperationWarning> warnings = const [],
}) {
  const target = AffectedPackage(
    packageName: 'kstars',
    architecture: 'x86_64',
    installedVersion: '3.8',
    change: PackageChangeKind.remove,
    isTarget: true,
  );
  const dependency = AffectedPackage(
    packageName: 'libindi',
    architecture: 'x86_64',
    installedVersion: '2.2',
    change: PackageChangeKind.remove,
    isTarget: false,
  );
  return OperationPreview(
    operationId: const OperationId(value: 'operation-removal'),
    operationType: OperationType.uninstall,
    target: const OperationTarget(
      installation: InstallationIdentity(value: 'rpm:kstars'),
      displayName: 'KStars',
      source: InstallationSource.rpm,
      scope: InstallationScope.system,
    ),
    state: state,
    previewStatus: previewStatus,
    affectedPackages: const [target, dependency],
    dependenciesAdded: const [],
    dependenciesRemoved: const [dependency],
    dependencyEffectsComplete: true,
    warnings: warnings,
    authorizationRequirement: AuthorizationRequirement.polkitRequired,
    confirmationStatus: confirmationStatus,
    error: error,
    result: result,
  );
}

import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/ui/applications.dart';
import 'package:steward/src/ui/bridge.dart';
import 'package:steward/src/ui/history.dart';
import 'package:steward/src/ui/theme.dart';
import 'package:steward/src/ui/updates.dart';
import 'package:steward/src/ui/widgets.dart';

/// The application window: a sidebar with Applications, Updates and History.
class InstalledApplicationsScreen extends StatefulWidget {
  const InstalledApplicationsScreen({
    super.key,
    required this.loadInventory,
    this.recoverOperations,
    this.loadUpdates = checkForUpdates,
    this.loadHistory = defaultLoadOperationHistory,
    this.loadOperationPreview = defaultLoadOperationPreview,
    this.discardOperationPreview = defaultDiscardOperationPreview,
  });

  final LoadInventory loadInventory;
  final LoadHistory? recoverOperations;
  final LoadUpdates loadUpdates;
  final LoadHistory loadHistory;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;

  @override
  State<InstalledApplicationsScreen> createState() =>
      _InstalledApplicationsScreenState();
}

enum _Destination { applications, updates, history }

class _InstalledApplicationsScreenState
    extends State<InstalledApplicationsScreen> {
  InventorySnapshot? _snapshot;
  Object? _inventoryError;
  bool _isLoadingInventory = false;
  Map<String, String> _icons = const {};
  bool _isRecoveringOperations = false;
  String? _recoveryError;
  _Destination _destination = _Destination.applications;

  /// Pages are built when first visited so update checks stay on demand.
  final Set<_Destination> _visited = {_Destination.applications};
  int _availableUpdates = 0;
  int _historyRevision = 0;

  @override
  void initState() {
    super.initState();
    unawaited(_refresh());
    final recoverOperations = widget.recoverOperations;
    if (recoverOperations != null) {
      _isRecoveringOperations = true;
      unawaited(_recoverOperations(recoverOperations));
    }
  }

  Future<void> _recoverOperations(LoadHistory recover) async {
    String? errorMessage;
    try {
      errorMessage = (await recover()).error?.message;
    } catch (error) {
      errorMessage = error.toString();
    }
    if (!mounted) return;
    setState(() {
      _isRecoveringOperations = false;
      _recoveryError = errorMessage;
    });
  }

  /// Reloads the inventory while keeping the current list on screen.
  Future<void> _refresh() async {
    if (_isLoadingInventory) return;
    setState(() {
      _isLoadingInventory = true;
      _inventoryError = null;
    });
    try {
      final snapshot = await widget.loadInventory();
      if (!mounted) return;
      setState(() {
        _snapshot = snapshot;
        _icons = {
          for (final application in snapshot.applications)
            if (application.iconPath != null)
              application.installationId: application.iconPath!,
        };
        _isLoadingInventory = false;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _inventoryError = error;
        _isLoadingInventory = false;
      });
    }
  }

  void _select(_Destination destination) {
    setState(() {
      // History is reloaded on each visit so it shows the latest operations.
      if (destination == _Destination.history && destination != _destination) {
        _historyRevision++;
      }
      _destination = destination;
      _visited.add(destination);
    });
  }

  Widget _applications() {
    final error = _inventoryError;
    if (error != null) {
      return ErrorState(
        title: 'Could not load installed applications',
        message: error.toString(),
        onRetry: _refresh,
      );
    }
    final snapshot = _snapshot;
    if (snapshot == null) {
      return const LoadingState(message: 'Looking for installed applications…');
    }
    return ApplicationsPage(
      snapshot: snapshot,
      onRefresh: _refresh,
      isRefreshing: _isLoadingInventory,
      loadOperationPreview: widget.loadOperationPreview,
      discardOperationPreview: widget.discardOperationPreview,
    );
  }

  Widget _page(_Destination destination) {
    if (!_visited.contains(destination)) return const SizedBox.shrink();
    return switch (destination) {
      _Destination.applications => _applications(),
      _Destination.updates => UpdatesScreen(
        loadUpdates: widget.loadUpdates,
        loadOperationPreview: widget.loadOperationPreview,
        discardOperationPreview: widget.discardOperationPreview,
        refreshInventory: _refresh,
        iconFor: (installationId) => _icons[installationId],
        onAvailableCountChanged: (count) {
          if (mounted) setState(() => _availableUpdates = count);
        },
      ),
      _Destination.history => OperationHistoryScreen(
        key: ValueKey(_historyRevision),
        loadHistory: widget.loadHistory,
      ),
    };
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final extended = MediaQuery.sizeOf(context).width >= 1000;
    Widget updatesIcon(IconData icon) => _availableUpdates == 0
        ? Icon(icon)
        : Badge(label: Text('$_availableUpdates'), child: Icon(icon));

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.digit1, control: true): () =>
            _select(_Destination.applications),
        const SingleActivator(LogicalKeyboardKey.digit2, control: true): () =>
            _select(_Destination.updates),
        const SingleActivator(LogicalKeyboardKey.digit3, control: true): () =>
            _select(_Destination.history),
      },
      child: Scaffold(
        body: Row(
          children: [
            NavigationRail(
              extended: extended,
              minExtendedWidth: 200,
              labelType: extended
                  ? NavigationRailLabelType.none
                  : NavigationRailLabelType.all,
              selectedIndex: _destination.index,
              onDestinationSelected: (index) =>
                  _select(_Destination.values[index]),
              leading: Padding(
                padding: const EdgeInsets.symmetric(vertical: Space.md),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    const StewardLogo(size: 36),
                    if (extended) ...[
                      const SizedBox(width: Space.md),
                      Text(
                        'Steward',
                        style: Theme.of(context).textTheme.titleLarge
                            ?.copyWith(fontWeight: FontWeight.w700),
                      ),
                    ],
                  ],
                ),
              ),
              destinations: [
                const NavigationRailDestination(
                  icon: Tooltip(
                    message: 'Applications (Ctrl+1)',
                    child: Icon(Icons.apps_outlined),
                  ),
                  selectedIcon: Icon(Icons.apps),
                  label: Text('Applications'),
                ),
                NavigationRailDestination(
                  icon: Tooltip(
                    message: 'Check for updates',
                    child: updatesIcon(Icons.system_update_alt_outlined),
                  ),
                  selectedIcon: updatesIcon(Icons.system_update_alt),
                  label: const Text('Updates'),
                ),
                const NavigationRailDestination(
                  icon: Tooltip(
                    message: 'Operation history',
                    child: Icon(Icons.history),
                  ),
                  selectedIcon: Icon(Icons.history),
                  label: Text('History'),
                ),
              ],
            ),
            VerticalDivider(width: 1, color: scheme.outlineVariant),
            Expanded(
              child: Column(
                children: [
                  if (_isRecoveringOperations)
                    const Padding(
                      padding: EdgeInsets.fromLTRB(
                        Space.xl,
                        Space.md,
                        Space.xl,
                        0,
                      ),
                      child: NoticeBanner(
                        tone: Tone.info,
                        icon: Icons.sync,
                        title: 'Reconciling interrupted operations',
                        message: 'The app remains available while package operation status is checked.',
                      ),
                    ),
                  if (_recoveryError != null)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(
                        Space.xl,
                        Space.md,
                        Space.xl,
                        0,
                      ),
                      child: NoticeBanner(
                        tone: Tone.error,
                        title: 'Operation recovery needs attention',
                        message: _recoveryError,
                        action: IconButton(
                          tooltip: 'Dismiss',
                          onPressed: () =>
                              setState(() => _recoveryError = null),
                          icon: const Icon(Icons.close),
                        ),
                      ),
                    ),
                  Expanded(
                    child: IndexedStack(
                      index: _destination.index,
                      children: [
                        for (final destination in _Destination.values)
                          _page(destination),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

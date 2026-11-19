import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/inventory/updates.dart';
import 'package:steward/src/rust/operations/model.dart';

Future<OperationPreview> _loadOperationPreview(
  String installationId,
  OperationType operationType,
) => previewOperation(
  installationId: installationId,
  operationType: operationType,
);

Future<OperationCommandResult> _discardOperationPreview(String operationId) =>
    cancelOperation(operationId: operationId);

Future<OperationCommandResult> _confirmOperation(String operationId) =>
    confirmOperation(operationId: operationId);

Future<OperationPreview> _executeOperation(String operationId) =>
    executeOperation(operationId: operationId);

Future<OperationPreview> _loadOperationStatus(String operationId) =>
    operationStatus(operationId: operationId);

Future<OperationHistorySnapshot> _loadOperationHistory() => operationHistory();

Future<void> _noopRefreshInventory() async {}

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init();
  runApp(const StewardApp());
}

class StewardApp extends StatelessWidget {
  const StewardApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Steward',
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(seedColor: Colors.teal),
      ),
      home: InstalledApplicationsScreen(
        loadInventory: installedApplications,
        recoverOperations: recoverInterruptedOperations,
      ),
    );
  }
}

class InstalledApplicationsScreen extends StatefulWidget {
  const InstalledApplicationsScreen({
    super.key,
    required this.loadInventory,
    this.recoverOperations,
    this.loadUpdates = checkForUpdates,
    this.loadHistory = _loadOperationHistory,
    this.loadOperationPreview = _loadOperationPreview,
    this.discardOperationPreview = _discardOperationPreview,
  });

  final Future<InventorySnapshot> Function() loadInventory;
  final Future<OperationHistorySnapshot> Function()? recoverOperations;
  final Future<UpdateSnapshot> Function() loadUpdates;
  final Future<OperationHistorySnapshot> Function() loadHistory;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  State<InstalledApplicationsScreen> createState() =>
      _InstalledApplicationsScreenState();
}

class _InstalledApplicationsScreenState
    extends State<InstalledApplicationsScreen> {
  late Future<InventorySnapshot> _inventory;
  bool _isRecoveringOperations = false;
  String? _recoveryError;

  @override
  void initState() {
    super.initState();
    _inventory = widget.loadInventory();
    final recoverOperations = widget.recoverOperations;
    if (recoverOperations != null) {
      _isRecoveringOperations = true;
      unawaited(_recoverOperations(recoverOperations));
    }
  }

  Future<void> _recoverOperations(
    Future<OperationHistorySnapshot> Function() recover,
  ) async {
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

  Future<void> _refresh() async {
    final nextInventory = widget.loadInventory();
    setState(() {
      _inventory = nextInventory;
    });
    await nextInventory;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Installed applications'),
        actions: [
          IconButton(
            tooltip: 'Operation history',
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(
                builder: (context) =>
                    OperationHistoryScreen(loadHistory: widget.loadHistory),
              ),
            ),
            icon: const Icon(Icons.history),
          ),
          IconButton(
            tooltip: 'Check for updates',
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(
                builder: (context) => UpdatesScreen(
                  loadUpdates: widget.loadUpdates,
                  loadOperationPreview: widget.loadOperationPreview,
                  discardOperationPreview: widget.discardOperationPreview,
                  refreshInventory: _refresh,
                ),
              ),
            ),
            icon: const Icon(Icons.system_update_alt),
          ),
          IconButton(
            tooltip: 'Refresh applications',
            onPressed: _refresh,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: Column(
        children: [
          if (_isRecoveringOperations)
            const Card(
              child: ListTile(
                leading: SizedBox(
                  width: 24,
                  height: 24,
                  child: CircularProgressIndicator(strokeWidth: 2),
                ),
                title: Text('Reconciling interrupted operations'),
                subtitle: Text(
                  'The app remains available while package operation status is checked.',
                ),
              ),
            ),
          if (_recoveryError != null)
            Card(
              child: ListTile(
                leading: const Icon(Icons.error_outline),
                title: const Text('Operation recovery needs attention'),
                subtitle: Text(_recoveryError!),
              ),
            ),
          Expanded(
            child: FutureBuilder<InventorySnapshot>(
              future: _inventory,
              builder: (context, snapshot) {
                if (snapshot.hasError) {
                  return _InventoryLoadError(
                    message: snapshot.error.toString(),
                    onRetry: _refresh,
                  );
                }
                if (!snapshot.hasData) {
                  return const Center(child: CircularProgressIndicator());
                }
                return _InventoryContents(
                  snapshot: snapshot.data!,
                  onRefresh: _refresh,
                  loadOperationPreview: widget.loadOperationPreview,
                  discardOperationPreview: widget.discardOperationPreview,
                );
              },
            ),
          ),
        ],
      ),
    );
  }
}

class UpdatesScreen extends StatefulWidget {
  const UpdatesScreen({
    super.key,
    required this.loadUpdates,
    this.loadOperationPreview = _loadOperationPreview,
    this.discardOperationPreview = _discardOperationPreview,
    this.refreshInventory = _noopRefreshInventory,
  });

  final Future<UpdateSnapshot> Function() loadUpdates;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;
  final Future<void> Function() refreshInventory;

  @override
  State<UpdatesScreen> createState() => _UpdatesScreenState();
}

class OperationHistoryScreen extends StatefulWidget {
  const OperationHistoryScreen({
    super.key,
    this.loadHistory = _loadOperationHistory,
  });

  final Future<OperationHistorySnapshot> Function() loadHistory;

  @override
  State<OperationHistoryScreen> createState() => _OperationHistoryScreenState();
}

class _OperationHistoryScreenState extends State<OperationHistoryScreen> {
  late Future<OperationHistorySnapshot> _history;

  @override
  void initState() {
    super.initState();
    _history = widget.loadHistory();
  }

  Future<void> _refresh() async {
    final nextHistory = widget.loadHistory();
    setState(() => _history = nextHistory);
    await nextHistory;
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(
      title: const Text('Operation history'),
      actions: [
        IconButton(
          tooltip: 'Refresh operation history',
          onPressed: _refresh,
          icon: const Icon(Icons.refresh),
        ),
      ],
    ),
    body: FutureBuilder<OperationHistorySnapshot>(
      future: _history,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return _InventoryLoadError(
            title: 'Could not load operation history',
            message: snapshot.error.toString(),
            onRetry: _refresh,
          );
        }
        if (!snapshot.hasData) {
          return const Center(child: CircularProgressIndicator());
        }
        final history = snapshot.data!;
        if (history.error != null) {
          return _InventoryLoadError(
            title: 'Could not load operation history',
            message: history.error!.message,
            onRetry: _refresh,
          );
        }
        if (history.entries.isEmpty) {
          return const Center(child: Text('No package operations recorded.'));
        }
        return ListView(
          padding: const EdgeInsets.all(16),
          children: [
            for (final entry in history.entries)
              Card(
                child: ListTile(
                  leading: Icon(
                    entry.outcome == OperationOutcome.succeeded
                        ? Icons.check_circle_outline
                        : entry.error != null ||
                              entry.outcome == OperationOutcome.partial
                        ? Icons.error_outline
                        : Icons.history,
                  ),
                  title: Text(
                    '${entry.operationType.name} · '
                    '${entry.targetDisplayName ?? entry.targetInstallation.value}',
                  ),
                  subtitle: Text(
                    [
                      if (entry.source != null) _sourceName(entry.source!),
                      entry.state.name,
                      if (entry.outcome != null) entry.outcome!.name,
                      if (entry.error != null) entry.error!.message,
                      if (entry.completedAtEpochMs != null)
                        DateTime.fromMillisecondsSinceEpoch(
                          entry.completedAtEpochMs!.toInt(),
                        ).toLocal().toString(),
                    ].join('\n'),
                  ),
                  isThreeLine: entry.error != null,
                ),
              ),
          ],
        );
      },
    ),
  );
}

class _UpdatesScreenState extends State<UpdatesScreen> {
  late Future<UpdateSnapshot> _updates;

  @override
  void initState() {
    super.initState();
    _updates = widget.loadUpdates();
  }

  Future<void> _refresh() async {
    final nextUpdates = widget.loadUpdates();
    setState(() {
      _updates = nextUpdates;
    });
    await nextUpdates;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Updates'),
        actions: [
          IconButton(
            tooltip: 'Refresh update checks',
            onPressed: _refresh,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: FutureBuilder<UpdateSnapshot>(
        future: _updates,
        builder: (context, snapshot) {
          if (snapshot.hasError) {
            return _InventoryLoadError(
              title: 'Could not check for updates',
              message: snapshot.error.toString(),
              onRetry: _refresh,
            );
          }
          if (!snapshot.hasData) {
            return const Center(child: CircularProgressIndicator());
          }
          return _UpdateContents(
            snapshot: snapshot.data!,
            onRefresh: _refresh,
            refreshInventory: widget.refreshInventory,
            loadOperationPreview: widget.loadOperationPreview,
            discardOperationPreview: widget.discardOperationPreview,
          );
        },
      ),
    );
  }
}

class _UpdateContents extends StatelessWidget {
  const _UpdateContents({
    required this.snapshot,
    required this.onRefresh,
    required this.refreshInventory,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final UpdateSnapshot snapshot;
  final Future<void> Function() onRefresh;
  final Future<void> Function() refreshInventory;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final hasFailures = snapshot.sources.any(
      (source) =>
          source.status == UpdateCheckStatus.partial ||
          source.status == UpdateCheckStatus.failed ||
          source.status == UpdateCheckStatus.unavailable,
    );
    final availableCount = snapshot.results
        .where((result) => result.status == UpdateAvailability.available)
        .length;

    return RefreshIndicator(
      onRefresh: onRefresh,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.all(16),
        children: [
          Card(
            child: ListTile(
              leading: const Icon(Icons.info_outline),
              title: const Text('Read-only update checks'),
              subtitle: Text(
                'Found $availableCount available update${availableCount == 1 ? '' : 's'}. '
                'This screen does not install or change packages. Cached repository metadata may be stale.',
              ),
            ),
          ),
          if (hasFailures)
            const Padding(
              padding: EdgeInsets.only(bottom: 8),
              child: Text(
                'Some sources could not be fully checked. Failed checks are not treated as up to date.',
              ),
            ),
          for (final source in snapshot.sources)
            _UpdateSourceCard(source: source),
          const SizedBox(height: 12),
          if (snapshot.results.isEmpty)
            _EmptyUpdates(sources: snapshot.sources)
          else
            for (final result in snapshot.results)
              _UpdateRecordCard(
                result: result,
                refreshInventory: () async {
                  await refreshInventory();
                  await onRefresh();
                },
                loadOperationPreview: loadOperationPreview,
                discardOperationPreview: discardOperationPreview,
              ),
        ],
      ),
    );
  }
}

class _UpdateSourceCard extends StatelessWidget {
  const _UpdateSourceCard({required this.source});

  final UpdateSourceStatus source;

  @override
  Widget build(BuildContext context) {
    final stateText = switch (source.status) {
      UpdateCheckStatus.checked => 'Checked',
      UpdateCheckStatus.partial => 'Partial results',
      UpdateCheckStatus.unavailable => 'Unavailable',
      UpdateCheckStatus.failed => 'Failed',
      UpdateCheckStatus.unsupported => 'Unsupported',
    };
    final scope = _scopeName(source.source, source.scope);
    final checkedAt = source.checkedAtEpochMs == null
        ? null
        : DateTime.fromMillisecondsSinceEpoch(source.checkedAtEpochMs!.toInt())
              .toLocal();

    return Card(
      child: ListTile(
        leading: Icon(switch (source.status) {
          UpdateCheckStatus.checked => Icons.check_circle_outline,
          UpdateCheckStatus.partial => Icons.warning_amber_outlined,
          UpdateCheckStatus.unavailable => Icons.cloud_off_outlined,
          UpdateCheckStatus.failed => Icons.error_outline,
          UpdateCheckStatus.unsupported => Icons.not_interested,
        }),
        title: Text('${_sourceName(source.source)} · $scope'),
        subtitle: Text(
          [
            stateText,
            if (source.message != null) source.message!,
            if (source.error != null) source.error!.message,
            if (checkedAt != null) 'Checked ${checkedAt.toString()}',
          ].join('\n'),
        ),
        isThreeLine: source.message != null || source.error != null,
      ),
    );
  }
}

class _UpdateRecordCard extends StatelessWidget {
  const _UpdateRecordCard({
    required this.result,
    required this.refreshInventory,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final UpdateRecord result;
  final Future<void> Function() refreshInventory;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final statusText = switch (result.status) {
      UpdateAvailability.available => 'Update available',
      UpdateAvailability.upToDate => 'Up to date',
      UpdateAvailability.unknown => 'Status unknown',
      UpdateAvailability.unsupported => 'Update check unsupported',
      UpdateAvailability.backendUnavailable => 'Backend unavailable',
      UpdateAvailability.checkFailed => 'Check failed',
    };
    final scope = _scopeName(result.source, result.scope);
    final versionText = switch (result.status) {
      UpdateAvailability.available =>
        result.availableVersion == null
            ? 'An update is available; its version was not reported.'
            : 'Available version ${result.availableVersion}',
      _ => null,
    };

    return Card(
      child: ListTile(
        leading: Icon(
          result.status == UpdateAvailability.available
              ? Icons.arrow_circle_up_outlined
              : result.status == UpdateAvailability.upToDate
              ? Icons.check_circle_outline
              : Icons.warning_amber_outlined,
        ),
        title: Text(result.displayName),
        subtitle: Text(
          [
            '${_sourceName(result.source)} · $scope',
            'Installed version ${result.installedVersion ?? 'unknown'}',
            statusText,
            ?versionText,
            if (result.availableOrigin case final origin?) 'Repository $origin',
            if (result.error case final error?) error.message,
          ].join('\n'),
        ),
        isThreeLine: true,
        trailing: result.status == UpdateAvailability.available
            ? TextButton(
                onPressed: () => _openOperationPreview(
                  context,
                  result.installationId,
                  OperationType.update,
                  loadOperationPreview,
                  discardOperationPreview,
                  refreshInventory,
                ),
                child: const Text('Inspect preview'),
              )
            : null,
      ),
    );
  }
}

class _EmptyUpdates extends StatelessWidget {
  const _EmptyUpdates({required this.sources});

  final List<UpdateSourceStatus> sources;

  @override
  Widget build(BuildContext context) {
    final anyQueryableSource = sources.any(
      (source) =>
          source.status == UpdateCheckStatus.checked ||
          source.status == UpdateCheckStatus.partial,
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 40),
      child: Center(
        child: Text(
          anyQueryableSource
              ? 'No installed application results were returned.'
              : 'No update results are available. Review source status above.',
          textAlign: TextAlign.center,
        ),
      ),
    );
  }
}

class _InventoryContents extends StatelessWidget {
  const _InventoryContents({
    required this.snapshot,
    required this.onRefresh,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final InventorySnapshot snapshot;
  final Future<void> Function() onRefresh;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final hasUnavailableSource = snapshot.sources.any(
      (source) =>
          source.state == BackendState.unavailable ||
          source.state == BackendState.failed ||
          source.state == BackendState.partial,
    );

    return RefreshIndicator(
      onRefresh: onRefresh,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.all(16),
        children: [
          if (hasUnavailableSource)
            const Padding(
              padding: EdgeInsets.only(bottom: 12),
              child: Text(
                'Some sources could not be fully queried. Review their status below.',
              ),
            ),
          for (final source in snapshot.sources)
            _SourceStatusCard(source: source),
          const SizedBox(height: 12),
          if (snapshot.applications.isEmpty)
            _EmptyInventory(sources: snapshot.sources)
          else
            for (final application in snapshot.applications)
              _ApplicationCard(
                application: application,
                refreshInventory: onRefresh,
                loadOperationPreview: loadOperationPreview,
                discardOperationPreview: discardOperationPreview,
              ),
        ],
      ),
    );
  }
}

class _SourceStatusCard extends StatelessWidget {
  const _SourceStatusCard({required this.source});

  final InventorySourceStatus source;

  @override
  Widget build(BuildContext context) {
    final stateText = switch (source.state) {
      BackendState.available => 'Available',
      BackendState.partial => 'Partial results',
      BackendState.unavailable => 'Unavailable',
      BackendState.failed => 'Failed',
    };
    final scope = _scopeName(source.source, source.scope);

    return Card(
      child: ListTile(
        leading: Icon(
          source.state == BackendState.available
              ? Icons.check_circle_outline
              : Icons.warning_amber_outlined,
        ),
        title: Text('${_sourceName(source.source)} · $scope'),
        subtitle: Text(
          [
            '$stateText · ${source.applicationCount} applications',
            if (source.message != null) source.message!,
          ].join('\n'),
        ),
        isThreeLine: source.message != null,
      ),
    );
  }
}

class _ApplicationCard extends StatelessWidget {
  const _ApplicationCard({
    required this.application,
    required this.refreshInventory,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final InstalledApplication application;
  final Future<void> Function() refreshInventory;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final details = <String>[
      _sourceName(application.source),
      _scopeName(application.source, application.scope),
      if (application.version != null) 'Version ${application.version}',
      switch (application.storageStatus) {
        StorageMeasurementStatus.notMeasured => 'Storage not measured',
      },
    ];

    return Card(
      child: ListTile(
        leading: const Icon(Icons.apps),
        title: Text(application.displayName),
        subtitle: Text(details.join(' · ')),
        isThreeLine: application.publisher != null,
        trailing: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (application.publisher != null)
              Padding(
                padding: const EdgeInsets.only(right: 8),
                child: Text(application.publisher!),
              ),
            TextButton(
              onPressed: () => _openOperationPreview(
                context,
                application.installationId,
                OperationType.uninstall,
                loadOperationPreview,
                discardOperationPreview,
                refreshInventory,
              ),
              child: const Text('Inspect uninstall preview'),
            ),
          ],
        ),
      ),
    );
  }
}

Future<void> _openOperationPreview(
  BuildContext context,
  String installationId,
  OperationType operationType,
  Future<OperationPreview> Function(String, OperationType) loadPreview,
  Future<OperationCommandResult> Function(String) discardPreview,
  Future<void> Function() refreshInventory,
) => Navigator.of(context).push(
  MaterialPageRoute<void>(
    builder: (context) => OperationPreviewScreen(
      installationId: installationId,
      operationType: operationType,
      loadPreview: loadPreview,
      discardPreview: discardPreview,
      refreshInventory: refreshInventory,
    ),
  ),
);

class OperationPreviewScreen extends StatefulWidget {
  const OperationPreviewScreen({
    super.key,
    required this.installationId,
    required this.operationType,
    this.loadPreview = _loadOperationPreview,
    this.discardPreview = _discardOperationPreview,
    this.confirm = _confirmOperation,
    this.execute = _executeOperation,
    this.loadStatus = _loadOperationStatus,
    this.refreshInventory = _noopRefreshInventory,
  });

  final String installationId;
  final OperationType operationType;
  final Future<OperationPreview> Function(String, OperationType) loadPreview;
  final Future<OperationCommandResult> Function(String) discardPreview;
  final Future<OperationCommandResult> Function(String) confirm;
  final Future<OperationPreview> Function(String) execute;
  final Future<OperationPreview> Function(String) loadStatus;
  final Future<void> Function() refreshInventory;

  @override
  State<OperationPreviewScreen> createState() => _OperationPreviewScreenState();
}

class _OperationPreviewScreenState extends State<OperationPreviewScreen> {
  late Future<OperationPreview> _preview;
  bool _discarded = false;
  bool _discarding = false;
  String? _discardError;
  bool _executing = false;
  String? _executionError;
  String? _cancellationMessage;
  bool _cancelling = false;
  OperationPreview? _currentPreview;

  @override
  void initState() {
    super.initState();
    _preview = widget.loadPreview(widget.installationId, widget.operationType);
  }

  Future<void> _discard(OperationPreview preview) async {
    setState(() {
      _discarding = true;
      _discardError = null;
    });
    try {
      final result = await widget.discardPreview(preview.operationId.value);
      if (!mounted) return;
      setState(() {
        _discarding = false;
        _discarded = result.error == null;
        _discardError = result.error?.message;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _discarding = false;
        _discardError = error.toString();
      });
    }
  }

  Future<void> _confirmAndExecute(OperationPreview preview) async {
    final isSnap = preview.target.source == InstallationSource.snap;
    final isUpdate = widget.operationType == OperationType.update;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(
          isSnap
              ? (isUpdate ? 'Confirm Snap refresh' : 'Confirm Snap removal')
              : (isUpdate
                    ? 'Confirm Flatpak update'
                    : 'Confirm Flatpak uninstall'),
        ),
        content: Text(
          [
            'Application: ${preview.target.displayName ?? 'Unknown'}',
            'ID: ${preview.target.applicationIdentifier ?? 'Unknown'}',
            if (isSnap)
              'Snap: ${preview.target.installation.value.replaceFirst('snap:', '')}',
            if (!isSnap)
              'Installation: ${preview.target.scope?.name ?? 'Unknown'}',
            if (isUpdate)
              'Current version: ${preview.target.installedVersion ?? 'Unknown'} → '
                  '${preview.target.proposedVersion ?? 'version not reported'}',
            if (isSnap)
              'Current revision: ${preview.target.installedRevision ?? 'Unknown'}',
            if (isSnap)
              'Tracking channel: ${preview.target.branch ?? 'Unknown'}',
            if (isUpdate && !isSnap)
              'Candidate commit: ${preview.target.proposedCommit ?? 'Unknown'}',
            if (!isUpdate && isSnap) 'Purge is not requested. snapd may create a restorable data snapshot; the original data is not left in place and snapshot behavior depends on snapd configuration.',
            if (!isUpdate && !isSnap) 'Application data will be preserved. Related refs and unused runtimes will remain installed.',
            if (preview.previewStatus == PreviewStatus.incomplete) 'The preview is incomplete: runtime/dependency transaction effects cannot be fully enumerated.',
            isSnap ? 'snapd may request authorization through Polkit.' : 'Flatpak may request authorization through the system Polkit agent.',
          ].join('\n\n'),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: Text(
              widget.operationType == OperationType.update
                  ? 'Confirm update'
                  : 'Confirm uninstall',
            ),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;

    setState(() {
      _executing = true;
      _executionError = null;
      _currentPreview = preview;
      _cancellationMessage = null;
    });
    try {
      final confirmation = await widget.confirm(preview.operationId.value);
      if (!mounted) return;
      if (confirmation.error != null) {
        setState(() {
          _executing = false;
          _executionError = confirmation.error!.message;
        });
        return;
      }

      final execution = widget.execute(preview.operationId.value);
      while (mounted) {
        await Future<void>.delayed(const Duration(milliseconds: 700));
        OperationPreview status;
        try {
          status = await widget.loadStatus(preview.operationId.value);
        } catch (error) {
          if (mounted) {
            setState(() => _executionError = error.toString());
          }
          break;
        }
        if (!mounted) return;
        setState(() => _currentPreview = status);
        if (_isTerminalOperationState(status.state)) break;
      }
      final result = await execution;
      if (!mounted) return;
      setState(() {
        _currentPreview = result;
        _executing = false;
      });
      await widget.refreshInventory();
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _executing = false;
        _executionError = error.toString();
      });
    }
  }

  Future<void> _cancelSnapChange(OperationPreview preview) async {
    setState(() {
      _cancelling = true;
      _cancellationMessage = null;
    });
    try {
      final result = await widget.discardPreview(preview.operationId.value);
      if (!mounted) return;
      setState(() {
        _cancelling = false;
        _cancellationMessage = result.error?.message ?? 'Abort requested from snapd. This is not a rollback; Steward will verify the final state.';
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _cancelling = false;
        _cancellationMessage = error.toString();
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final operationName = widget.operationType == OperationType.update
        ? 'Update'
        : 'Uninstall';
    return PopScope(
      canPop: !_executing,
      child: Scaffold(
        appBar: AppBar(title: Text('$operationName preview')),
        body: FutureBuilder<OperationPreview>(
          future: _preview,
          builder: (context, snapshot) {
            if (snapshot.hasError) {
              return _InventoryLoadError(
                title: 'Could not prepare preview',
                message: snapshot.error.toString(),
                onRetry: () async {
                  final next = widget.loadPreview(
                    widget.installationId,
                    widget.operationType,
                  );
                  setState(() => _preview = next);
                  await next;
                },
              );
            }
            if (!snapshot.hasData) {
              return const Center(child: CircularProgressIndicator());
            }
            final preview = _currentPreview ?? snapshot.data!;
            final supportsExecution =
                preview.target.source == InstallationSource.flatpak ||
                preview.target.source == InstallationSource.snap;
            final canExecute =
                supportsExecution &&
                preview.previewStatus != PreviewStatus.unsupported &&
                preview.state == OperationState.awaitingConfirmation &&
                preview.confirmationStatus == ConfirmationStatus.pending &&
                preview.authorizationRequirement !=
                    AuthorizationRequirement.polkitUnavailable;
            return ListView(
              padding: const EdgeInsets.all(16),
              children: [
                Card(
                  child: ListTile(
                    leading: Icon(
                      supportsExecution
                          ? Icons.warning_amber_outlined
                          : Icons.visibility_outlined,
                    ),
                    title: Text(
                      preview.target.source == InstallationSource.snap
                          ? 'Snap operations are available after confirmation.'
                          : preview.target.source == InstallationSource.flatpak
                          ? 'Flatpak operations are available after confirmation.'
                          : 'Preview only — this backend cannot change packages.',
                    ),
                    subtitle: Text(
                      supportsExecution
                          ? 'No changes occur until you confirm this exact operation.'
                          : 'RPM and AppImage transactions are not enabled.',
                    ),
                  ),
                ),
                Card(
                  child: ListTile(
                    title: Text(
                      preview.target.displayName ?? 'Selected application',
                    ),
                    subtitle: Text(
                      [
                        if (preview.target.source != null)
                          _sourceName(preview.target.source!),
                        if (preview.target.source == null) 'Source unknown',
                        preview.target.source == InstallationSource.snap
                            ? 'snapd managed'
                            : preview.target.scope?.name ?? 'Scope unknown',
                        'Preview ${preview.previewStatus.name}',
                        'Operation ${preview.state.name}',
                      ].join(' · '),
                    ),
                  ),
                ),
                if (preview.error != null)
                  _PreviewMessageCard(
                    icon: Icons.error_outline,
                    title: preview.error!.code.name,
                    message: preview.error!.message,
                  ),
                if (preview.progress != null)
                  Card(
                    child: ListTile(
                      leading: _executing
                          ? const SizedBox(
                              width: 20,
                              height: 20,
                              child: CircularProgressIndicator(strokeWidth: 2),
                            )
                          : const Icon(Icons.info_outline),
                      title: Text(preview.state.name),
                      subtitle: Text(preview.progress!.message),
                    ),
                  ),
                if (_cancellationMessage != null)
                  _PreviewMessageCard(
                    icon: Icons.info_outline,
                    title: 'Snap cancellation',
                    message: _cancellationMessage!,
                  ),
                if (preview.result != null)
                  _PreviewMessageCard(
                    icon: preview.result!.outcome == OperationOutcome.succeeded
                        ? Icons.check_circle_outline
                        : Icons.error_outline,
                    title: preview.result!.outcome.name,
                    message: preview.result!.message ?? 'Operation finished.',
                  ),
                if (preview.warnings.isNotEmpty)
                  for (final warning in preview.warnings)
                    _PreviewMessageCard(
                      icon: Icons.warning_amber_outlined,
                      title: warning.code.name,
                      message: warning.message,
                    ),
                if (preview.affectedPackages.isNotEmpty)
                  Card(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        const ListTile(title: Text('Affected packages')),
                        for (final package in preview.affectedPackages)
                          ListTile(
                            title: Text(package.packageName),
                            subtitle: Text(
                              [
                                package.architecture,
                                if (package.installedVersion != null)
                                  'Installed ${package.installedVersion}',
                                if (package.proposedVersion != null)
                                  'Proposed ${package.proposedVersion}',
                                package.change.name,
                              ].whereType<String>().join(' · '),
                            ),
                            trailing: package.isTarget
                                ? const Text('Target')
                                : null,
                          ),
                      ],
                    ),
                  ),
                if (preview.dependenciesAdded.isNotEmpty ||
                    preview.dependenciesRemoved.isNotEmpty)
                  Card(
                    child: ListTile(
                      title: const Text('Dependency changes'),
                      subtitle: Text(
                        '${preview.dependenciesAdded.length} added · '
                        '${preview.dependenciesRemoved.length} removed'
                        '${preview.dependencyEffectsComplete ? '' : ' · incomplete'}',
                      ),
                    ),
                  ),
                if (preview.previewText != null)
                  Card(
                    child: Padding(
                      padding: const EdgeInsets.all(16),
                      child: SelectableText(preview.previewText!),
                    ),
                  ),
                if (preview.state == OperationState.awaitingConfirmation &&
                    !_discarded)
                  Wrap(
                    spacing: 8,
                    children: [
                      if (canExecute)
                        FilledButton(
                          onPressed: _executing
                              ? null
                              : () => _confirmAndExecute(preview),
                          child: Text(
                            widget.operationType == OperationType.update
                                ? 'Confirm and update'
                                : 'Confirm and uninstall',
                          ),
                        ),
                      OutlinedButton(
                        onPressed: _discarding || _executing
                            ? null
                            : () => _discard(preview),
                        child: Text(
                          _discarding ? 'Discarding…' : 'Discard preview',
                        ),
                      ),
                    ],
                  ),
                if (_executing &&
                    preview.target.source == InstallationSource.snap &&
                    preview.state == OperationState.running)
                  OutlinedButton(
                    onPressed: _cancelling
                        ? null
                        : () => _cancelSnapChange(preview),
                    child: Text(
                      _cancelling ? 'Requesting abort…' : 'Request abort',
                    ),
                  ),
                if (_executionError != null)
                  _PreviewMessageCard(
                    icon: Icons.error_outline,
                    title: 'Operation failed',
                    message: _executionError!,
                  ),
                if (_discarded)
                  const Text(
                    'Preview discarded. No package changes were made.',
                  ),
                if (_discardError != null)
                  Text(
                    _discardError!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
              ],
            );
          },
        ),
      ),
    );
  }
}

class _PreviewMessageCard extends StatelessWidget {
  const _PreviewMessageCard({
    required this.icon,
    required this.title,
    required this.message,
  });

  final IconData icon;
  final String title;
  final String message;

  @override
  Widget build(BuildContext context) => Card(
    child: ListTile(
      leading: Icon(icon),
      title: Text(title),
      subtitle: SelectableText(message),
    ),
  );
}

class _EmptyInventory extends StatelessWidget {
  const _EmptyInventory({required this.sources});

  final List<InventorySourceStatus> sources;

  @override
  Widget build(BuildContext context) {
    final anyQueryableSource = sources.any(
      (source) =>
          source.state == BackendState.available ||
          source.state == BackendState.partial,
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 40),
      child: Center(
        child: Text(
          anyQueryableSource
              ? 'No installed applications were found in available sources.'
              : 'No applications could be loaded. Check source status above.',
          textAlign: TextAlign.center,
        ),
      ),
    );
  }
}

class _InventoryLoadError extends StatelessWidget {
  const _InventoryLoadError({
    required this.message,
    required this.onRetry,
    this.title = 'Could not load installed applications',
  });

  final String message;
  final Future<void> Function() onRetry;
  final String title;

  @override
  Widget build(BuildContext context) {
    return Center(
      child: Padding(
        padding: const EdgeInsets.all(24),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const Icon(Icons.error_outline, size: 40),
            const SizedBox(height: 12),
            Text(title),
            const SizedBox(height: 8),
            SelectableText(message),
            const SizedBox(height: 12),
            FilledButton.icon(
              onPressed: onRetry,
              icon: const Icon(Icons.refresh),
              label: const Text('Retry'),
            ),
          ],
        ),
      ),
    );
  }
}

String _sourceName(InstallationSource source) => switch (source) {
  InstallationSource.rpm => 'RPM / DNF',
  InstallationSource.flatpak => 'Flatpak',
  InstallationSource.snap => 'Snap',
  InstallationSource.appImage => 'AppImage',
};

String _scopeName(InstallationSource source, InstallationScope scope) =>
    source == InstallationSource.snap
    ? 'snapd-managed'
    : switch (scope) {
        InstallationScope.user => 'User',
        InstallationScope.system => 'System',
        InstallationScope.unknown => 'Scope unknown',
      };

bool _isTerminalOperationState(OperationState state) => switch (state) {
  OperationState.completed ||
  OperationState.failed ||
  OperationState.cancelled ||
  OperationState.partiallyCompleted => true,
  _ => false,
};

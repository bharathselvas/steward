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
      home: const InstalledApplicationsScreen(
        loadInventory: installedApplications,
      ),
    );
  }
}

class InstalledApplicationsScreen extends StatefulWidget {
  const InstalledApplicationsScreen({
    super.key,
    required this.loadInventory,
    this.loadUpdates = checkForUpdates,
    this.loadOperationPreview = _loadOperationPreview,
    this.discardOperationPreview = _discardOperationPreview,
  });

  final Future<InventorySnapshot> Function() loadInventory;
  final Future<UpdateSnapshot> Function() loadUpdates;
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

  @override
  void initState() {
    super.initState();
    _inventory = widget.loadInventory();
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
            tooltip: 'Check for updates',
            onPressed: () => Navigator.of(context).push(
              MaterialPageRoute<void>(
                builder: (context) => UpdatesScreen(
                  loadUpdates: widget.loadUpdates,
                  loadOperationPreview: widget.loadOperationPreview,
                  discardOperationPreview: widget.discardOperationPreview,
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
      body: FutureBuilder<InventorySnapshot>(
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
    );
  }
}

class UpdatesScreen extends StatefulWidget {
  const UpdatesScreen({
    super.key,
    required this.loadUpdates,
    this.loadOperationPreview = _loadOperationPreview,
    this.discardOperationPreview = _discardOperationPreview,
  });

  final Future<UpdateSnapshot> Function() loadUpdates;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  State<UpdatesScreen> createState() => _UpdatesScreenState();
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
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final UpdateSnapshot snapshot;
  final Future<void> Function() onRefresh;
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
    final scope = switch (source.scope) {
      InstallationScope.user => 'user',
      InstallationScope.system => 'system',
      InstallationScope.unknown => 'scope unknown',
    };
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
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final UpdateRecord result;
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
    final scope = switch (result.scope) {
      InstallationScope.user => 'User',
      InstallationScope.system => 'System',
      InstallationScope.unknown => 'Scope unknown',
    };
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
    final scope = switch (source.scope) {
      InstallationScope.user => 'user',
      InstallationScope.system => 'system',
      InstallationScope.unknown => 'scope unknown',
    };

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
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final InstalledApplication application;
  final Future<OperationPreview> Function(String, OperationType)
  loadOperationPreview;
  final Future<OperationCommandResult> Function(String) discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final details = <String>[
      _sourceName(application.source),
      switch (application.scope) {
        InstallationScope.user => 'User',
        InstallationScope.system => 'System',
        InstallationScope.unknown => 'Scope unknown',
      },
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
) => Navigator.of(context).push(
  MaterialPageRoute<void>(
    builder: (context) => OperationPreviewScreen(
      installationId: installationId,
      operationType: operationType,
      loadPreview: loadPreview,
      discardPreview: discardPreview,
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
  });

  final String installationId;
  final OperationType operationType;
  final Future<OperationPreview> Function(String, OperationType) loadPreview;
  final Future<OperationCommandResult> Function(String) discardPreview;

  @override
  State<OperationPreviewScreen> createState() => _OperationPreviewScreenState();
}

class _OperationPreviewScreenState extends State<OperationPreviewScreen> {
  late Future<OperationPreview> _preview;
  bool _discarded = false;
  bool _discarding = false;
  String? _discardError;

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

  @override
  Widget build(BuildContext context) {
    final operationName = widget.operationType == OperationType.update
        ? 'Update'
        : 'Uninstall';
    return Scaffold(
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
          final preview = snapshot.data!;
          return ListView(
            padding: const EdgeInsets.all(16),
            children: [
              const Card(
                child: ListTile(
                  leading: Icon(Icons.visibility_outlined),
                  title: Text('Preview only — no packages have been changed.'),
                  subtitle: Text(
                    'This milestone does not execute updates or uninstallations.',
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
                      preview.target.scope?.name ?? 'Scope unknown',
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
                Align(
                  alignment: Alignment.centerLeft,
                  child: OutlinedButton(
                    onPressed: _discarding ? null : () => _discard(preview),
                    child: Text(
                      _discarding ? 'Discarding…' : 'Discard preview',
                    ),
                  ),
                ),
              if (_discarded)
                const Text('Preview discarded. No package changes were made.'),
              if (_discardError != null)
                Text(
                  _discardError!,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
            ],
          );
        },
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

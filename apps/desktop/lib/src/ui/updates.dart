import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/inventory/updates.dart';
import 'package:steward/src/rust/operations/model.dart';
import 'package:steward/src/ui/bridge.dart';
import 'package:steward/src/ui/format.dart';
import 'package:steward/src/ui/operation_preview.dart';
import 'package:steward/src/ui/theme.dart';
import 'package:steward/src/ui/widgets.dart';

/// Longer lists of failed checks are collapsed; the banner explains why.
const _collapseProblemsAbove = 4;

class UpdatesScreen extends StatefulWidget {
  const UpdatesScreen({
    super.key,
    required this.loadUpdates,
    this.loadOperationPreview = defaultLoadOperationPreview,
    this.discardOperationPreview = defaultDiscardOperationPreview,
    this.refreshInventory = noopRefresh,
    this.loadUpdateAllPreview = defaultLoadUpdateAllPreview,
    this.loadUpdateAllStatus = defaultLoadUpdateAllStatus,
    this.confirmUpdateAll = defaultConfirmUpdateAll,
    this.executeUpdateAll = defaultExecuteUpdateAll,
    this.cancelUpdateAll = defaultCancelUpdateAll,
    this.iconFor = noIcon,
    this.onAvailableCountChanged,
  });

  final LoadUpdates loadUpdates;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;
  final ReloadCallback refreshInventory;
  final LoadUpdateAllPreview loadUpdateAllPreview;
  final LoadUpdateAll loadUpdateAllStatus;
  final UpdateAllCommand confirmUpdateAll;
  final LoadUpdateAll executeUpdateAll;
  final UpdateAllCommand cancelUpdateAll;
  final IconLookup iconFor;

  /// Called with the number of available updates after each check.
  final ValueChanged<int>? onAvailableCountChanged;

  @override
  State<UpdatesScreen> createState() => _UpdatesScreenState();
}

class _UpdatesScreenState extends State<UpdatesScreen> {
  late Future<UpdateSnapshot> _updates;

  @override
  void initState() {
    super.initState();
    _updates = _check();
  }

  Future<UpdateSnapshot> _check() {
    final updates = widget.loadUpdates();
    updates.then((snapshot) {
      widget.onAvailableCountChanged?.call(
        snapshot.results
            .where((result) => result.status == UpdateAvailability.available)
            .length,
      );
    }, onError: (_) => null);
    return updates;
  }

  Future<void> _refresh() async {
    final next = _check();
    setState(() {
      _updates = next;
    });
    await next;
  }

  Future<void> _afterChange() async {
    await widget.refreshInventory();
    await _refresh();
  }

  Future<void> _openUpdateAll() async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (context) => UpdateAllScreen(
          loadPreview: widget.loadUpdateAllPreview,
          loadStatus: widget.loadUpdateAllStatus,
          confirm: widget.confirmUpdateAll,
          execute: widget.executeUpdateAll,
          cancel: widget.cancelUpdateAll,
          refreshInventory: widget.refreshInventory,
          iconFor: widget.iconFor,
        ),
      ),
    );
    if (mounted) unawaited(_refresh());
  }

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(
      title: const Text('Updates'),
      actions: [
        IconButton(
          tooltip: 'Refresh update checks',
          onPressed: _refresh,
          icon: const Icon(Icons.refresh),
        ),
        const SizedBox(width: Space.sm),
      ],
    ),
    body: FutureBuilder<UpdateSnapshot>(
      future: _updates,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return ErrorState(
            title: 'Could not check for updates',
            message: snapshot.error.toString(),
            onRetry: _refresh,
          );
        }
        if (!snapshot.hasData) {
          return const LoadingState(
            message:
                'Checking every source for updates. This can take a moment…',
          );
        }
        return _UpdatesBody(
          snapshot: snapshot.data!,
          onRefresh: _refresh,
          onUpdateAll: _openUpdateAll,
          onChanged: _afterChange,
          loadOperationPreview: widget.loadOperationPreview,
          discardOperationPreview: widget.discardOperationPreview,
          iconFor: widget.iconFor,
        );
      },
    ),
  );
}

class _UpdatesBody extends StatelessWidget {
  const _UpdatesBody({
    required this.snapshot,
    required this.onRefresh,
    required this.onUpdateAll,
    required this.onChanged,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
    required this.iconFor,
  });

  final UpdateSnapshot snapshot;
  final ReloadCallback onRefresh;
  final VoidCallback onUpdateAll;
  final ReloadCallback onChanged;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;
  final IconLookup iconFor;

  @override
  Widget build(BuildContext context) {
    List<UpdateRecord> withStatus(Set<UpdateAvailability> statuses) =>
        snapshot.results
            .where((result) => statuses.contains(result.status))
            .toList()
          ..sort(
            (left, right) => left.displayName.toLowerCase().compareTo(
              right.displayName.toLowerCase(),
            ),
          );
    final available = withStatus({UpdateAvailability.available});
    final problems = withStatus({
      UpdateAvailability.checkFailed,
      UpdateAvailability.backendUnavailable,
      UpdateAvailability.unknown,
    });
    final unsupported = withStatus({UpdateAvailability.unsupported});
    final upToDate = withStatus({UpdateAvailability.upToDate});
    final failedSources = snapshot.sources
        .where(
          (source) =>
              source.status == UpdateCheckStatus.partial ||
              source.status == UpdateCheckStatus.failed ||
              source.status == UpdateCheckStatus.unavailable,
        )
        .toList();

    Widget rowsCard(List<UpdateRecord> records) => Card(
      child: Column(
        children: [
          for (var index = 0; index < records.length; index++) ...[
            if (index > 0) const Divider(indent: 72),
            _UpdateRow(
              record: records[index],
              iconPath: iconFor(records[index].installationId),
              onUpdate: records[index].status == UpdateAvailability.available
                  ? () => openOperationPreview(
                      context,
                      installationId: records[index].installationId,
                      operationType: OperationType.update,
                      loadPreview: loadOperationPreview,
                      discardPreview: discardOperationPreview,
                      refreshInventory: onChanged,
                      displayName: records[index].displayName,
                      iconPath: iconFor(records[index].installationId),
                    )
                  : null,
            ),
          ],
        ],
      ),
    );

    return RefreshIndicator(
      onRefresh: onRefresh,
      child: ListView(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.fromLTRB(
          Space.xl,
          Space.sm,
          Space.xl,
          Space.xl,
        ),
        children: [
          ContentFrame(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                _UpdatesHero(
                  availableCount: available.length,
                  incomplete: failedSources.isNotEmpty || problems.isNotEmpty,
                  checkedAt: fromEpochMs(snapshot.checkedAtEpochMs),
                  onUpdateAll: onUpdateAll,
                ),
                if (failedSources.isNotEmpty) ...[
                  const SizedBox(height: Space.lg),
                  NoticeBanner(
                    tone: Tone.warning,
                    title: 'Some sources could not be fully checked',
                    message: 'Failed checks are not treated as up to date, so updates may be missing below.',
                    children: [
                      for (final source in failedSources)
                        Padding(
                          padding: const EdgeInsets.only(top: Space.sm),
                          child: Text(
                            [
                              '${sourceScopeLabel(source.source, source.scope)}: '
                                  '${updateCheckStatusLabel(source.status)}',
                              ?source.message,
                              ?source.error?.message,
                            ].join(' — '),
                          ),
                        ),
                    ],
                  ),
                ],
                if (available.isNotEmpty) ...[
                  SectionTitle(
                    'Available',
                    subtitle: plural(available.length, 'update'),
                  ),
                  rowsCard(available),
                ],
                if (problems.length > _collapseProblemsAbove) ...[
                  const SizedBox(height: Space.lg),
                  Card(
                    child: ExpansionTile(
                      shape: const Border(),
                      collapsedShape: const Border(),
                      leading: Icon(
                        Icons.help_outline,
                        color: context.statusColors.warning,
                      ),
                      title: Text('Could not check · ${problems.length} apps'),
                      subtitle: const Text(
                        'These apps may still have updates.',
                      ),
                      children: [
                        for (final record in problems)
                          _UpdateRow(
                            record: record,
                            iconPath: iconFor(record.installationId),
                          ),
                      ],
                    ),
                  ),
                ] else if (problems.isNotEmpty) ...[
                  SectionTitle(
                    'Could not check',
                    subtitle: 'These apps may still have updates.',
                  ),
                  rowsCard(problems),
                ],
                if (unsupported.isNotEmpty) ...[
                  SectionTitle(
                    'Not supported',
                    subtitle: 'Steward cannot check these apps for updates.',
                  ),
                  rowsCard(unsupported),
                ],
                if (upToDate.isNotEmpty) ...[
                  const SizedBox(height: Space.lg),
                  Card(
                    child: ExpansionTile(
                      shape: const Border(),
                      collapsedShape: const Border(),
                      leading: Icon(
                        Icons.check_circle_outline,
                        color: context.statusColors.success,
                      ),
                      title: Text('Up to date · ${upToDate.length}'),
                      children: [
                        for (final record in upToDate)
                          _UpdateRow(
                            record: record,
                            iconPath: iconFor(record.installationId),
                          ),
                      ],
                    ),
                  ),
                ],
                if (snapshot.results.isEmpty) ...[
                  const SizedBox(height: Space.xl),
                  _EmptyUpdates(sources: snapshot.sources),
                ],
                if (snapshot.sources.isNotEmpty) ...[
                  const SectionTitle('Sources'),
                  Card(
                    child: Column(
                      children: [
                        for (
                          var index = 0;
                          index < snapshot.sources.length;
                          index++
                        ) ...[
                          if (index > 0) const Divider(indent: Space.lg),
                          _UpdateSourceRow(source: snapshot.sources[index]),
                        ],
                      ],
                    ),
                  ),
                ],
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _UpdatesHero extends StatelessWidget {
  const _UpdatesHero({
    required this.availableCount,
    required this.incomplete,
    required this.checkedAt,
    required this.onUpdateAll,
  });

  final int availableCount;
  final bool incomplete;
  final DateTime? checkedAt;
  final VoidCallback onUpdateAll;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    final status = context.statusColors;
    final hasUpdates = availableCount > 0;
    final title = hasUpdates
        ? '${plural(availableCount, 'update')} available'
        : 'No updates found';
    final subtitle = [
      if (hasUpdates) 'You review every change before anything is installed.',
      if (!hasUpdates && incomplete)
        'Some apps could not be checked; see below.',
      if (checkedAt != null) 'Checked ${relativeTime(checkedAt!)}.',
      if (!hasUpdates && !incomplete)
        'Repository information can be some hours old.',
    ].join(' ');

    return Card(
      color: hasUpdates ? scheme.primaryContainer : null,
      child: Padding(
        padding: const EdgeInsets.all(Space.xl),
        child: Row(
          children: [
            Container(
              width: 56,
              height: 56,
              decoration: BoxDecoration(
                color: hasUpdates
                    ? scheme.primary
                    : incomplete
                    ? status.warningContainer
                    : status.successContainer,
                shape: BoxShape.circle,
              ),
              child: Icon(
                hasUpdates
                    ? Icons.system_update_alt
                    : incomplete
                    ? Icons.help_outline
                    : Icons.check,
                color: hasUpdates
                    ? scheme.onPrimary
                    : incomplete
                    ? status.onWarningContainer
                    : status.onSuccessContainer,
                size: 28,
              ),
            ),
            const SizedBox(width: Space.lg),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    style: textTheme.titleLarge?.copyWith(
                      fontWeight: FontWeight.w600,
                      color: hasUpdates ? scheme.onPrimaryContainer : null,
                    ),
                  ),
                  if (subtitle.isNotEmpty)
                    Text(
                      subtitle,
                      style: textTheme.bodyMedium?.copyWith(
                        color: hasUpdates
                            ? scheme.onPrimaryContainer
                            : scheme.onSurfaceVariant,
                      ),
                    ),
                ],
              ),
            ),
            if (hasUpdates) ...[
              const SizedBox(width: Space.lg),
              FilledButton.icon(
                onPressed: onUpdateAll,
                icon: const Icon(Icons.done_all),
                label: const Text('Review Update All'),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

class _UpdateRow extends StatelessWidget {
  const _UpdateRow({
    required this.record,
    required this.iconPath,
    this.onUpdate,
  });

  final UpdateRecord record;
  final String? iconPath;
  final VoidCallback? onUpdate;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    final isAvailable = record.status == UpdateAvailability.available;
    final details = <String>[
      if (isAvailable)
        record.availableVersion == null
            ? '${record.installedVersion ?? 'Unknown'} → newer version (not reported)'
            : '${record.installedVersion ?? 'Unknown'} → ${record.availableVersion}'
      else
        'Installed version ${record.installedVersion ?? 'unknown'}',
      if (!isAvailable && record.status != UpdateAvailability.upToDate)
        updateAvailabilityLabel(record.status),
      if (record.availableOrigin case final origin?) 'from $origin',
    ];

    return Padding(
      padding: const EdgeInsets.symmetric(
        horizontal: Space.lg,
        vertical: Space.md,
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          AppIcon(
            name: record.displayName,
            iconPath: iconPath,
            source: record.source,
          ),
          const SizedBox(width: Space.lg),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  record.displayName,
                  style: textTheme.titleSmall?.copyWith(
                    fontWeight: FontWeight.w600,
                  ),
                ),
                Text(
                  details.join(' · '),
                  style: textTheme.bodySmall?.copyWith(
                    color: scheme.onSurfaceVariant,
                  ),
                ),
                if (record.error case final error?)
                  Padding(
                    padding: const EdgeInsets.only(top: 2),
                    child: Text(
                      error.message,
                      style: textTheme.bodySmall?.copyWith(color: scheme.error),
                    ),
                  ),
              ],
            ),
          ),
          const SizedBox(width: Space.md),
          SourceBadge(
            source: record.source,
            detail: record.source == InstallationSource.snap
                ? null
                : scopeName(record.source, record.scope),
          ),
          if (onUpdate != null) ...[
            const SizedBox(width: Space.md),
            FilledButton.tonal(
              onPressed: onUpdate,
              child: const Text('Update…'),
            ),
          ],
        ],
      ),
    );
  }
}

class _UpdateSourceRow extends StatelessWidget {
  const _UpdateSourceRow({required this.source});

  final UpdateSourceStatus source;

  @override
  Widget build(BuildContext context) {
    final tone = switch (source.status) {
      UpdateCheckStatus.checked => Tone.success,
      UpdateCheckStatus.partial => Tone.warning,
      UpdateCheckStatus.unavailable => Tone.warning,
      UpdateCheckStatus.failed => Tone.error,
      UpdateCheckStatus.unsupported => Tone.neutral,
    };
    final checkedAt = fromEpochMs(source.checkedAtEpochMs);
    final style = SourceStyle.of(source.source);
    final muted = Theme.of(context).colorScheme.onSurfaceVariant;
    return ListTile(
      leading: Icon(style.icon, color: style.color),
      title: Text(sourceScopeLabel(source.source, source.scope)),
      subtitle: Text(
        [
          ?source.message,
          ?source.error?.message,
          if (checkedAt != null) 'Checked ${formatDateTime(checkedAt)}',
        ].join('\n'),
        style: TextStyle(color: muted),
      ),
      trailing: StatusPill(
        label: updateCheckStatusLabel(source.status),
        tone: tone,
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
    return Text(
      anyQueryableSource
          ? 'No installed application results were returned.'
          : 'No update results are available. Review source status below.',
      textAlign: TextAlign.center,
    );
  }
}

/// Reviews and runs every validated update in one sequential batch.
class UpdateAllScreen extends StatefulWidget {
  const UpdateAllScreen({
    super.key,
    required this.loadPreview,
    required this.loadStatus,
    required this.confirm,
    required this.execute,
    required this.cancel,
    required this.refreshInventory,
    this.iconFor = noIcon,
  });

  final LoadUpdateAllPreview loadPreview;
  final LoadUpdateAll loadStatus;
  final UpdateAllCommand confirm;
  final LoadUpdateAll execute;
  final UpdateAllCommand cancel;
  final ReloadCallback refreshInventory;
  final IconLookup iconFor;

  @override
  State<UpdateAllScreen> createState() => _UpdateAllScreenState();
}

class _UpdateAllScreenState extends State<UpdateAllScreen> {
  late Future<UpdateAllPreview> _preview;
  UpdateAllPreview? _loaded;
  UpdateAllPreview? _current;
  bool _isExecuting = false;
  bool _executionStarted = false;
  bool _cancelRequested = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  void _load() {
    _preview = widget.loadPreview();
    _preview.then<void>((batch) {
      _loaded = batch;
    }, onError: (_) {});
  }

  @override
  void dispose() {
    // Leaving before confirming releases the reserved child previews so they
    // do not block individual updates or a later Update All.
    final batch = _current ?? _loaded;
    if (batch != null &&
        !_executionStarted &&
        batch.state == UpdateAllState.awaitingConfirmation) {
      unawaited(releaseQuietly(widget.cancel, batch.operationId.value));
    }
    super.dispose();
  }

  Future<void> _execute(UpdateAllPreview batch) async {
    final ready = batch.items
        .where((item) => item.state == UpdateAllItemState.ready)
        .length;
    final approved = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        icon: const Icon(Icons.done_all),
        title: const Text('Confirm Update All'),
        content: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 480),
          child: Text(
            'Run ${plural(ready, 'validated update')} sequentially? Each source may ask for your password. '
            'If one update fails, it is reported and the remaining updates continue. '
            'Stopping early does not roll back updates that already finished.',
          ),
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Review later'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Confirm updates'),
          ),
        ],
      ),
    );
    if (approved != true || !mounted) return;

    late final UpdateAllCommandResult confirmation;
    try {
      confirmation = await widget.confirm(batch.operationId.value);
    } catch (error) {
      _showMessage('Could not confirm Update All: $error');
      return;
    }
    if (confirmation.error != null) {
      _showMessage(confirmation.error!.message);
      return;
    }

    setState(() {
      _isExecuting = true;
      _executionStarted = true;
      _current = batch;
    });
    final execution = widget.execute(batch.operationId.value);
    try {
      while (mounted) {
        await Future<void>.delayed(const Duration(milliseconds: 700));
        final status = await widget.loadStatus(batch.operationId.value);
        if (!mounted) return;
        setState(() => _current = status);
        if (status.state != UpdateAllState.running) break;
      }
      final result = await execution;
      if (!mounted) return;
      setState(() {
        _current = result;
        _isExecuting = false;
      });
      try {
        await widget.refreshInventory();
      } catch (error) {
        _showMessage(
          'Updated applications, but inventory refresh failed: $error',
        );
      }
    } catch (error) {
      if (!mounted) return;
      setState(() => _isExecuting = false);
      _showMessage('Update All did not finish cleanly: $error');
    }
  }

  Future<void> _stop() async {
    final batch = _current;
    if (batch == null) return;
    setState(() => _cancelRequested = true);
    try {
      final result = await widget.cancel(batch.operationId.value);
      if (result.error != null) _showMessage(result.error!.message);
      final status = await widget.loadStatus(batch.operationId.value);
      if (mounted) setState(() => _current = status);
    } catch (error) {
      _showMessage('Could not request cancellation: $error');
    }
  }

  Future<void> _cancelBeforeStart(UpdateAllPreview batch) async {
    try {
      await widget.cancel(batch.operationId.value);
    } catch (_) {
      // Reported by the next Update All preview if it still matters.
    }
    _loaded = null;
    _current = null;
    if (mounted) Navigator.of(context).maybePop();
  }

  void _showMessage(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(message)));
  }

  @override
  Widget build(BuildContext context) => PopScope(
    canPop: !_isExecuting,
    child: Scaffold(
      appBar: AppBar(title: const Text('Update All')),
      body: FutureBuilder<UpdateAllPreview>(
        future: _preview,
        builder: (context, snapshot) {
          if (snapshot.hasError) {
            return ErrorState(
              title: 'Could not prepare Update All',
              message: snapshot.error.toString(),
              onRetry: () async {
                setState(_load);
                await _preview;
              },
            );
          }
          if (!snapshot.hasData) {
            return const LoadingState(
              message: 'Preparing a preview of every update. Nothing is installed yet…',
            );
          }
          return UpdateAllContents(
            batch: _current ?? snapshot.data!,
            iconFor: widget.iconFor,
            isStarting: _isExecuting,
          );
        },
      ),
      bottomNavigationBar: FutureBuilder<UpdateAllPreview>(
        future: _preview,
        builder: (context, snapshot) {
          if (!snapshot.hasData) return const SizedBox.shrink();
          final batch = _current ?? snapshot.data!;
          final ready = batch.items
              .where((item) => item.state == UpdateAllItemState.ready)
              .length;
          final buttons = <Widget>[
            if (_isExecuting && batch.state != UpdateAllState.running)
              const FilledButton(
                onPressed: null,
                child: Text('Starting updates…'),
              )
            else if (batch.state == UpdateAllState.awaitingConfirmation) ...[
              OutlinedButton(
                onPressed: () => _cancelBeforeStart(batch),
                child: const Text('Cancel'),
              ),
              FilledButton.icon(
                onPressed: ready == 0 ? null : () => _execute(batch),
                icon: const Icon(Icons.system_update_alt),
                label: Text('Update ${plural(ready, 'application')}'),
              ),
            ] else if (batch.state == UpdateAllState.running)
              OutlinedButton.icon(
                onPressed: _cancelRequested || batch.cancellationRequested
                    ? null
                    : _stop,
                icon: const Icon(Icons.stop_circle_outlined),
                label: Text(
                  _cancelRequested || batch.cancellationRequested
                      ? 'Stopping after the current update…'
                      : 'Stop after the current update',
                ),
              )
            else if (!_isExecuting)
              FilledButton.tonal(
                onPressed: () => Navigator.of(context).maybePop(),
                child: const Text('Done'),
              ),
          ];
          if (buttons.isEmpty) return const SizedBox.shrink();
          final scheme = Theme.of(context).colorScheme;
          return Material(
            color: scheme.surfaceContainerLow,
            child: SafeArea(
              top: false,
              child: Container(
                decoration: BoxDecoration(
                  border: Border(top: BorderSide(color: scheme.outlineVariant)),
                ),
                padding: const EdgeInsets.symmetric(
                  horizontal: Space.xl,
                  vertical: Space.md,
                ),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    for (var index = 0; index < buttons.length; index++) ...[
                      if (index > 0) const SizedBox(width: Space.md),
                      buttons[index],
                    ],
                  ],
                ),
              ),
            ),
          );
        },
      ),
    ),
  );
}

/// Read-only rendering of an Update All batch, used live and in history.
class UpdateAllContents extends StatelessWidget {
  const UpdateAllContents({
    super.key,
    required this.batch,
    this.iconFor = noIcon,
    this.isStarting = false,
  });

  final UpdateAllPreview batch;
  final IconLookup iconFor;

  /// The batch was confirmed but the backend has not reported progress yet.
  final bool isStarting;

  int _count(Set<UpdateAllItemState> states) =>
      batch.items.where((item) => states.contains(item.state)).length;

  @override
  Widget build(BuildContext context) {
    final ready = _count({UpdateAllItemState.ready});
    final succeeded = _count({UpdateAllItemState.succeeded});
    final failed = _count({
      UpdateAllItemState.failed,
      UpdateAllItemState.checkFailed,
    });
    final skipped = _count({
      UpdateAllItemState.skipped,
      UpdateAllItemState.unsupported,
      UpdateAllItemState.cancelled,
    });
    final grouped = <InstallationSource, List<UpdateAllItem>>{};
    for (final item in batch.items) {
      grouped.putIfAbsent(item.update.source, () => []).add(item);
    }

    final (headline, tone) = switch (batch.state) {
      UpdateAllState.preparing => ('Preparing updates', Tone.info),
      UpdateAllState.awaitingConfirmation => (
        'Review ${plural(ready, 'update')}',
        Tone.info,
      ),
      UpdateAllState.approved => ('Starting updates', Tone.info),
      UpdateAllState.running => ('Updating applications…', Tone.info),
      UpdateAllState.completed => ('All updates installed', Tone.success),
      UpdateAllState.partiallyCompleted => (
        'Some updates need attention',
        Tone.warning,
      ),
      UpdateAllState.failed => ('Updates failed', Tone.error),
      UpdateAllState.cancelled => ('Update All was cancelled', Tone.neutral),
    };
    final progress = batch.progress;
    final textTheme = Theme.of(context).textTheme;

    return ListView(
      padding: const EdgeInsets.all(Space.xl),
      children: [
        ContentFrame(
          maxWidth: 820,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(Space.xl),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Expanded(
                            child: Text(
                              headline,
                              style: textTheme.titleLarge?.copyWith(
                                fontWeight: FontWeight.w600,
                              ),
                            ),
                          ),
                          StatusPill(
                            label: updateAllStateLabel(batch.state),
                            tone: tone,
                          ),
                        ],
                      ),
                      const SizedBox(height: Space.md),
                      Wrap(
                        spacing: Space.sm,
                        runSpacing: Space.sm,
                        children: [
                          if (ready > 0)
                            StatusPill(label: '$ready ready', tone: Tone.info),
                          if (succeeded > 0 ||
                              batch.state !=
                                  UpdateAllState.awaitingConfirmation)
                            StatusPill(
                              label: '$succeeded succeeded',
                              tone: Tone.success,
                            ),
                          if (failed > 0)
                            StatusPill(
                              label: '$failed failed or unchecked',
                              tone: Tone.error,
                            ),
                          if (skipped > 0)
                            StatusPill(
                              label: '$skipped skipped or unsupported',
                              tone: Tone.neutral,
                            ),
                        ],
                      ),
                      if (progress == null &&
                          (isStarting ||
                              batch.state == UpdateAllState.running)) ...[
                        const SizedBox(height: Space.lg),
                        const LinearProgressIndicator(minHeight: 8),
                      ],
                      if (progress != null) ...[
                        const SizedBox(height: Space.lg),
                        ClipRRect(
                          borderRadius: BorderRadius.circular(4),
                          child: LinearProgressIndicator(
                            minHeight: 8,
                            value: progress.percent == null
                                ? null
                                : progress.percent! / 100,
                          ),
                        ),
                        const SizedBox(height: Space.sm),
                        Text(
                          '${progress.message} '
                          '(${progress.completed ?? 0} of ${progress.total ?? 0})',
                        ),
                      ],
                      if (batch.items.any((item) => item.remainingPending) &&
                          batch.state !=
                              UpdateAllState.awaitingConfirmation) ...[
                        const SizedBox(height: Space.sm),
                        const Text(
                          'Some updates are still pending after this run.',
                        ),
                      ],
                    ],
                  ),
                ),
              ),
              if (batch.state == UpdateAllState.awaitingConfirmation) ...[
                const SizedBox(height: Space.md),
                const NoticeBanner(
                  tone: Tone.info,
                  icon: Icons.verified_user_outlined,
                  title: 'Nothing is installed until you confirm',
                  message: 'Updates run one at a time. Expand an app to see its exact package changes.',
                ),
              ],
              if (batch.error != null) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.warning,
                  title: 'Update All reported a problem',
                  message: batch.error!.message,
                ),
              ],
              for (final group in grouped.entries) ...[
                SectionTitle('${sourceName(group.key)} updates'),
                Card(
                  child: Column(
                    children: [
                      for (
                        var index = 0;
                        index < group.value.length;
                        index++
                      ) ...[
                        if (index > 0) const Divider(indent: 72),
                        _UpdateAllItemTile(
                          item: group.value[index],
                          iconPath: iconFor(
                            group.value[index].update.installationId,
                          ),
                          isActive:
                              batch.activeOperationId != null &&
                              group.value[index].operationId ==
                                  batch.activeOperationId,
                        ),
                      ],
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}

class _UpdateAllItemTile extends StatelessWidget {
  const _UpdateAllItemTile({
    required this.item,
    required this.iconPath,
    required this.isActive,
  });

  final UpdateAllItem item;
  final String? iconPath;
  final bool isActive;

  @override
  Widget build(BuildContext context) {
    final operation = item.operation;
    final update = item.update;
    final tone = switch (item.state) {
      UpdateAllItemState.succeeded ||
      UpdateAllItemState.upToDate => Tone.success,
      UpdateAllItemState.failed || UpdateAllItemState.checkFailed => Tone.error,
      UpdateAllItemState.ready || UpdateAllItemState.preparing => Tone.info,
      _ => Tone.neutral,
    };
    final muted = Theme.of(context).colorScheme.onSurfaceVariant;
    final details = [
      '${update.installedVersion ?? 'unknown'}'
          '${update.availableVersion == null ? '' : ' → ${update.availableVersion}'}',
      scopeName(update.source, update.scope),
      if (item.remainingPending && item.state != UpdateAllItemState.ready)
        'Still pending after execution',
    ];
    final messages = [
      if (item.error != null) item.error!.message,
      if (update.error != null) update.error!.message,
    ];
    final hasDetails =
        operation != null &&
        (operation.affectedPackages.isNotEmpty ||
            operation.warnings.isNotEmpty ||
            operation.previewStatus != PreviewStatus.complete);

    final header = Row(
      children: [
        AppIcon(
          name: update.displayName,
          iconPath: iconPath,
          source: update.source,
        ),
        const SizedBox(width: Space.lg),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                update.displayName,
                style: Theme.of(context).textTheme.titleSmall
                    ?.copyWith(fontWeight: FontWeight.w600),
              ),
              Text(
                details.join(' · '),
                style: Theme.of(context).textTheme.bodySmall
                    ?.copyWith(color: muted),
              ),
              for (final message in messages)
                Text(
                  message,
                  style: Theme.of(context).textTheme.bodySmall
                      ?.copyWith(color: Theme.of(context).colorScheme.error),
                ),
            ],
          ),
        ),
        if (isActive)
          const Padding(
            padding: EdgeInsets.only(right: Space.sm),
            child: SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
          ),
        StatusPill(label: updateAllItemStateLabel(item.state), tone: tone),
      ],
    );

    if (!hasDetails) {
      return Padding(
        padding: const EdgeInsets.symmetric(
          horizontal: Space.lg,
          vertical: Space.md,
        ),
        child: header,
      );
    }
    return ExpansionTile(
      shape: const Border(),
      collapsedShape: const Border(),
      tilePadding: const EdgeInsets.symmetric(
        horizontal: Space.lg,
        vertical: Space.xs,
      ),
      title: header,
      childrenPadding: const EdgeInsets.fromLTRB(72, 0, Space.lg, Space.md),
      expandedCrossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (final package in operation.affectedPackages)
          _DetailLine(
            icon: Icons.inventory_2_outlined,
            text:
                '${package.packageName}: ${packageChangeLabel(package.change)} '
                '${package.installedVersion ?? 'unknown'} → ${package.proposedVersion ?? 'unknown'}',
          ),
        for (final warning in operation.warnings)
          _DetailLine(icon: Icons.warning_amber_rounded, text: warning.message),
        if (operation.previewStatus != PreviewStatus.complete)
          const _DetailLine(
            icon: Icons.help_outline,
            text: 'This source cannot provide a complete transaction plan.',
          ),
      ],
    );
  }
}

class _DetailLine extends StatelessWidget {
  const _DetailLine({required this.icon, required this.text});

  final IconData icon;
  final String text;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(vertical: 3),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(
          icon,
          size: 16,
          color: Theme.of(context).colorScheme.onSurfaceVariant,
        ),
        const SizedBox(width: Space.sm),
        Expanded(child: Text(text)),
      ],
    ),
  );
}

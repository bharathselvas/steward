import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/operations/model.dart';
import 'package:steward/src/ui/bridge.dart';
import 'package:steward/src/ui/format.dart';
import 'package:steward/src/ui/theme.dart';
import 'package:steward/src/ui/updates.dart';
import 'package:steward/src/ui/widgets.dart';

/// Timeline of every operation Steward has previewed or run.
class OperationHistoryScreen extends StatefulWidget {
  const OperationHistoryScreen({
    super.key,
    this.loadHistory = defaultLoadOperationHistory,
    this.loadOperationStatus = defaultLoadOperationStatus,
    this.loadUpdateAllStatus = defaultLoadUpdateAllStatus,
  });

  final LoadHistory loadHistory;
  final LoadOperation loadOperationStatus;
  final LoadUpdateAll loadUpdateAllStatus;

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
    final next = widget.loadHistory();
    setState(() {
      _history = next;
    });
    await next;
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
        const SizedBox(width: Space.sm),
      ],
    ),
    body: FutureBuilder<OperationHistorySnapshot>(
      future: _history,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return ErrorState(
            title: 'Could not load operation history',
            message: snapshot.error.toString(),
            onRetry: _refresh,
          );
        }
        if (!snapshot.hasData) {
          return const LoadingState(message: 'Loading history…');
        }
        final history = snapshot.data!;
        if (history.error != null) {
          return ErrorState(
            title: 'Could not load operation history',
            message: history.error!.message,
            onRetry: _refresh,
          );
        }
        if (history.entries.isEmpty && history.updateAll.isEmpty) {
          return const MessageState(
            icon: Icons.history,
            title: 'No operations recorded.',
            message:
                'Updates and uninstalls you run from Steward will appear here.',
          );
        }
        return _timeline(context, history);
      },
    ),
  );

  Widget _timeline(BuildContext context, OperationHistorySnapshot history) {
    // Newest first, with Update All batches and single operations interleaved.
    final items = <(DateTime?, Widget)>[
      for (final batch in history.updateAll)
        (fromEpochMs(batch.startedAtEpochMs), _batchTile(context, batch)),
      for (final entry in history.entries)
        (fromEpochMs(entry.startedAtEpochMs), _entryTile(context, entry)),
    ];
    final epoch = DateTime.fromMillisecondsSinceEpoch(0);
    items.sort(
      (left, right) => (right.$1 ?? epoch).compareTo(left.$1 ?? epoch),
    );

    final groups = <String, List<Widget>>{};
    for (final (time, tile) in items) {
      final label = time == null ? 'Date unknown' : dayLabel(time);
      groups.putIfAbsent(label, () => []).add(tile);
    }

    return ListView(
      padding: const EdgeInsets.fromLTRB(Space.xl, 0, Space.xl, Space.xl),
      children: [
        for (final group in groups.entries)
          ContentFrame(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                SectionTitle(group.key),
                Card(
                  child: Column(
                    children: [
                      for (
                        var index = 0;
                        index < group.value.length;
                        index++
                      ) ...[
                        if (index > 0) const Divider(indent: 72),
                        group.value[index],
                      ],
                    ],
                  ),
                ),
              ],
            ),
          ),
      ],
    );
  }

  Widget _batchTile(BuildContext context, UpdateAllPreview batch) {
    int count(Set<UpdateAllItemState> states) =>
        batch.items.where((item) => states.contains(item.state)).length;
    final tone = switch (batch.state) {
      UpdateAllState.completed => Tone.success,
      UpdateAllState.partiallyCompleted => Tone.warning,
      UpdateAllState.failed => Tone.error,
      _ => Tone.neutral,
    };
    final started = fromEpochMs(batch.startedAtEpochMs);
    final details = [
      if (started != null) formatTime(started),
      '${count({UpdateAllItemState.succeeded})} succeeded',
      '${count({UpdateAllItemState.failed, UpdateAllItemState.checkFailed})} failed or unchecked',
      '${count({UpdateAllItemState.unsupported, UpdateAllItemState.skipped})} skipped or unsupported',
    ];
    return _HistoryTile(
      icon: Icons.done_all,
      tone: tone,
      title: 'Update All',
      details: details.join(' · '),
      error: batch.error?.message,
      status: updateAllStateLabel(batch.state),
      onTap: () => Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (context) => UpdateAllHistoryDetailsScreen(
            operationId: batch.operationId.value,
            loadStatus: widget.loadUpdateAllStatus,
          ),
        ),
      ),
    );
  }

  Widget _entryTile(BuildContext context, OperationHistoryEntry entry) {
    final tone = switch (entry.outcome) {
      OperationOutcome.succeeded => Tone.success,
      OperationOutcome.failed => Tone.error,
      OperationOutcome.partial => Tone.warning,
      OperationOutcome.cancelled => Tone.neutral,
      null => entry.error != null ? Tone.error : Tone.info,
    };
    final started = fromEpochMs(entry.startedAtEpochMs);
    return _HistoryTile(
      icon: entry.operationType == OperationType.update
          ? Icons.upgrade
          : Icons.delete_outline,
      tone: tone,
      title:
          '${operationTypeLabel(entry.operationType)} · '
          '${entry.targetDisplayName ?? entry.targetInstallation.value}',
      details: [
        if (started != null) formatTime(started),
        if (entry.source != null) sourceName(entry.source!),
      ].join(' · '),
      error: entry.error?.message,
      status: entry.outcome != null
          ? operationOutcomeLabel(entry.outcome!)
          : operationStateLabel(entry.state),
      onTap: () => Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (context) => OperationHistoryDetailsScreen(
            operationId: entry.operationId.value,
            loadStatus: widget.loadOperationStatus,
          ),
        ),
      ),
    );
  }
}

class _HistoryTile extends StatelessWidget {
  const _HistoryTile({
    required this.icon,
    required this.tone,
    required this.title,
    required this.details,
    required this.status,
    required this.onTap,
    this.error,
  });

  final IconData icon;
  final Tone tone;
  final String title;
  final String details;
  final String? error;
  final String status;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final colors = toneColors(context, tone);
    final scheme = Theme.of(context).colorScheme;
    return ListTile(
      contentPadding: const EdgeInsets.symmetric(
        horizontal: Space.lg,
        vertical: Space.xs,
      ),
      leading: CircleAvatar(
        backgroundColor: colors.background,
        foregroundColor: colors.foreground,
        child: Icon(icon, size: 20),
      ),
      title: Text(title, style: const TextStyle(fontWeight: FontWeight.w600)),
      subtitle: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: details,
              style: TextStyle(color: scheme.onSurfaceVariant),
            ),
            if (error != null)
              TextSpan(
                text: '\n$error',
                style: TextStyle(color: scheme.error),
              ),
          ],
        ),
        maxLines: 3,
        overflow: TextOverflow.ellipsis,
      ),
      trailing: StatusPill(label: status, tone: tone),
      onTap: onTap,
    );
  }
}

class OperationHistoryDetailsScreen extends StatefulWidget {
  const OperationHistoryDetailsScreen({
    super.key,
    required this.operationId,
    required this.loadStatus,
  });

  final String operationId;
  final LoadOperation loadStatus;

  @override
  State<OperationHistoryDetailsScreen> createState() =>
      _OperationHistoryDetailsScreenState();
}

class _OperationHistoryDetailsScreenState
    extends State<OperationHistoryDetailsScreen> {
  late final Future<OperationPreview> _operation = widget.loadStatus(
    widget.operationId,
  );

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: const Text('Operation details')),
    body: FutureBuilder<OperationPreview>(
      future: _operation,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return MessageState(
            icon: Icons.error_outline,
            tone: Tone.error,
            title: 'Could not load operation',
            message: '${snapshot.error}',
          );
        }
        if (!snapshot.hasData) {
          return const LoadingState(message: 'Loading operation…');
        }
        final operation = snapshot.data!;
        final target = operation.target;
        final error = operation.error ?? operation.result?.error;
        final started = fromEpochMs(operation.startedAtEpochMs);
        final completed = fromEpochMs(operation.completedAtEpochMs);
        return ListView(
          padding: const EdgeInsets.all(Space.xl),
          children: [
            ContentFrame(
              maxWidth: 820,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (error != null) ...[
                    NoticeBanner(
                      tone: Tone.error,
                      title: 'Error',
                      message: error.message,
                    ),
                    const SizedBox(height: Space.lg),
                  ],
                  InfoCard(
                    title: 'Operation',
                    children: [
                      InfoRow('Application', target.displayName ?? 'Unknown'),
                      InfoRow(
                        'Operation',
                        operationTypeLabel(operation.operationType),
                      ),
                      InfoRow('State', operationStateLabel(operation.state)),
                      if (operation.result != null)
                        InfoRow(
                          'Outcome',
                          operationOutcomeLabel(operation.result!.outcome),
                        ),
                      if (operation.result?.message != null)
                        InfoRow('Result', operation.result!.message!),
                      if (target.source != null)
                        InfoRow('Source', sourceName(target.source!)),
                      if (target.scope != null)
                        InfoRow(
                          'Scope',
                          scopeName(
                            target.source ?? InstallationSource.appImage,
                            target.scope!,
                          ),
                        ),
                      if (started != null)
                        InfoRow('Started', formatDateTime(started)),
                      if (completed != null)
                        InfoRow('Completed', formatDateTime(completed)),
                    ],
                  ),
                  if (operation.affectedPackages.isNotEmpty) ...[
                    const SizedBox(height: Space.lg),
                    InfoCard(
                      title: 'Packages',
                      children: [
                        for (final package in operation.affectedPackages)
                          InfoRow(
                            package.packageName,
                            '${packageChangeLabel(package.change)} · '
                            '${package.installedVersion ?? 'unknown'} → '
                            '${package.proposedVersion ?? 'unknown'}',
                          ),
                      ],
                    ),
                  ],
                  if (operation.warnings.isNotEmpty) ...[
                    const SizedBox(height: Space.lg),
                    InfoCard(
                      title: 'Warnings shown before confirmation',
                      children: [
                        for (final warning in operation.warnings)
                          InfoRow(
                            warning.code ==
                                    OperationWarningCode.alsoRemovesApplications
                                ? 'Also removes'
                                : 'Warning',
                            warning.message,
                          ),
                      ],
                    ),
                  ],
                  const SizedBox(height: Space.lg),
                  InfoCard(
                    title: 'Technical',
                    children: [
                      InfoRow('Operation ID', operation.operationId.value),
                      InfoRow('Preview', operation.previewStatus.name),
                      if (operation.progress != null)
                        InfoRow('Last progress', operation.progress!.message),
                      if (operation.snapChangeId != null)
                        InfoRow('snapd change', operation.snapChangeId!),
                      if (operation.packagekitTransactionId != null)
                        InfoRow(
                          'PackageKit transaction',
                          operation.packagekitTransactionId!,
                        ),
                    ],
                  ),
                ],
              ),
            ),
          ],
        );
      },
    ),
  );
}

class UpdateAllHistoryDetailsScreen extends StatefulWidget {
  const UpdateAllHistoryDetailsScreen({
    super.key,
    required this.operationId,
    required this.loadStatus,
  });

  final String operationId;
  final LoadUpdateAll loadStatus;

  @override
  State<UpdateAllHistoryDetailsScreen> createState() =>
      _UpdateAllHistoryDetailsScreenState();
}

class _UpdateAllHistoryDetailsScreenState
    extends State<UpdateAllHistoryDetailsScreen> {
  late final Future<UpdateAllPreview> _batch = widget.loadStatus(
    widget.operationId,
  );

  @override
  Widget build(BuildContext context) => Scaffold(
    appBar: AppBar(title: const Text('Update All details')),
    body: FutureBuilder<UpdateAllPreview>(
      future: _batch,
      builder: (context, snapshot) {
        if (snapshot.hasError) {
          return MessageState(
            icon: Icons.error_outline,
            tone: Tone.error,
            title: 'Could not load Update All',
            message: '${snapshot.error}',
          );
        }
        if (!snapshot.hasData) {
          return const LoadingState(message: 'Loading Update All…');
        }
        return UpdateAllContents(batch: snapshot.data!);
      },
    ),
  );
}

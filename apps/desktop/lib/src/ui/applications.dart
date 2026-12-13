import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/operations/model.dart';
import 'package:steward/src/ui/bridge.dart';
import 'package:steward/src/ui/format.dart';
import 'package:steward/src/ui/operation_preview.dart';
import 'package:steward/src/ui/theme.dart';
import 'package:steward/src/ui/widgets.dart';

enum _SortOrder { name, size, source }

/// Searchable, filterable list of every installed application.
class ApplicationsPage extends StatefulWidget {
  const ApplicationsPage({
    super.key,
    required this.snapshot,
    required this.onRefresh,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
    this.isRefreshing = false,
  });

  final InventorySnapshot snapshot;
  final ReloadCallback onRefresh;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;
  final bool isRefreshing;

  @override
  State<ApplicationsPage> createState() => _ApplicationsPageState();
}

class _ApplicationsPageState extends State<ApplicationsPage> {
  final TextEditingController _searchController = TextEditingController();
  final FocusNode _searchFocus = FocusNode();
  InstallationSource? _sourceFilter;
  _SortOrder _sortOrder = _SortOrder.name;

  @override
  void dispose() {
    _searchController.dispose();
    _searchFocus.dispose();
    super.dispose();
  }

  List<InstalledApplication> _visibleApplications() {
    final search = _searchController.text.trim().toLowerCase();
    final applications = widget.snapshot.applications.where((application) {
      final matchesSource =
          _sourceFilter == null || application.source == _sourceFilter;
      final matchesSearch =
          search.isEmpty ||
          application.displayName.toLowerCase().contains(search) ||
          (application.applicationIdentifier?.toLowerCase().contains(search) ??
              false) ||
          (application.packageName?.toLowerCase().contains(search) ?? false) ||
          (application.publisher?.toLowerCase().contains(search) ?? false);
      return matchesSource && matchesSearch;
    }).toList();
    int byName(InstalledApplication left, InstalledApplication right) => left
        .displayName
        .toLowerCase()
        .compareTo(right.displayName.toLowerCase());
    switch (_sortOrder) {
      case _SortOrder.name:
        applications.sort(byName);
      case _SortOrder.size:
        applications.sort((left, right) {
          final leftSize = displaySize(left) ?? BigInt.from(-1);
          final rightSize = displaySize(right) ?? BigInt.from(-1);
          final compared = rightSize.compareTo(leftSize);
          return compared != 0 ? compared : byName(left, right);
        });
      case _SortOrder.source:
        applications.sort((left, right) {
          final compared = left.source.index.compareTo(right.source.index);
          return compared != 0 ? compared : byName(left, right);
        });
    }
    return applications;
  }

  @override
  Widget build(BuildContext context) {
    final snapshot = widget.snapshot;
    final applications = _visibleApplications();
    final problems = snapshot.sources
        .where((source) => source.state != BackendState.available)
        .toList();
    final counts = <InstallationSource, int>{};
    for (final application in snapshot.applications) {
      counts.update(
        application.source,
        (count) => count + 1,
        ifAbsent: () => 1,
      );
    }
    final presentSources = InstallationSource.values.where(
      (source) =>
          counts.containsKey(source) ||
          snapshot.sources.any((status) => status.source == source),
    );
    final textTheme = Theme.of(context).textTheme;

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.keyF, control: true): () =>
            _searchFocus.requestFocus(),
        const SingleActivator(LogicalKeyboardKey.f5): widget.onRefresh,
      },
      child: Focus(
        autofocus: true,
        child: RefreshIndicator(
          onRefresh: widget.onRefresh,
          child: CustomScrollView(
            physics: const AlwaysScrollableScrollPhysics(),
            slivers: [
              SliverToBoxAdapter(
                child: ContentFrame(
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(
                      Space.xl,
                      Space.xl,
                      Space.xl,
                      0,
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Row(
                          children: [
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(
                                    'Installed applications',
                                    style: textTheme.headlineSmall?.copyWith(
                                      fontWeight: FontWeight.w600,
                                    ),
                                  ),
                                  const SizedBox(height: 2),
                                  Text(
                                    '${plural(snapshot.applications.length, 'app')} from '
                                    '${plural(counts.length, 'source')}',
                                    style: textTheme.bodyMedium?.copyWith(
                                      color: Theme.of(context)
                                          .colorScheme
                                          .onSurfaceVariant,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                            if (widget.isRefreshing)
                              const Padding(
                                padding: EdgeInsets.only(right: Space.sm),
                                child: SizedBox(
                                  width: 18,
                                  height: 18,
                                  child: CircularProgressIndicator(
                                    strokeWidth: 2,
                                  ),
                                ),
                              ),
                            IconButton.filledTonal(
                              tooltip: 'Refresh applications',
                              onPressed: widget.onRefresh,
                              icon: const Icon(Icons.refresh),
                            ),
                          ],
                        ),
                        const SizedBox(height: Space.lg),
                        Row(
                          children: [
                            Expanded(
                              child: TextField(
                                controller: _searchController,
                                focusNode: _searchFocus,
                                decoration: InputDecoration(
                                  prefixIcon: const Icon(Icons.search),
                                  hintText: 'Search applications  (Ctrl+F)',
                                  suffixIcon: _searchController.text.isEmpty
                                      ? null
                                      : IconButton(
                                          tooltip: 'Clear search',
                                          icon: const Icon(Icons.close),
                                          onPressed: () =>
                                              setState(_searchController.clear),
                                        ),
                                ),
                                onChanged: (_) => setState(() {}),
                              ),
                            ),
                            const SizedBox(width: Space.sm),
                            PopupMenuButton<_SortOrder>(
                              tooltip: 'Sort applications',
                              initialValue: _sortOrder,
                              onSelected: (order) =>
                                  setState(() => _sortOrder = order),
                              itemBuilder: (context) => const [
                                PopupMenuItem(
                                  value: _SortOrder.name,
                                  child: Text('Sort by name'),
                                ),
                                PopupMenuItem(
                                  value: _SortOrder.size,
                                  child: Text('Sort by size'),
                                ),
                                PopupMenuItem(
                                  value: _SortOrder.source,
                                  child: Text('Sort by source'),
                                ),
                              ],
                              child: Container(
                                height: 52,
                                padding: const EdgeInsets.symmetric(
                                  horizontal: Space.md,
                                ),
                                decoration: BoxDecoration(
                                  borderRadius: BorderRadius.circular(12),
                                  border: Border.all(
                                    color: Theme.of(context)
                                        .colorScheme
                                        .outlineVariant,
                                  ),
                                ),
                                child: Row(
                                  children: [
                                    const Icon(Icons.sort, size: 20),
                                    const SizedBox(width: Space.sm),
                                    Text(switch (_sortOrder) {
                                      _SortOrder.name => 'Name',
                                      _SortOrder.size => 'Size',
                                      _SortOrder.source => 'Source',
                                    }),
                                  ],
                                ),
                              ),
                            ),
                          ],
                        ),
                        const SizedBox(height: Space.md),
                        Wrap(
                          spacing: Space.sm,
                          runSpacing: Space.sm,
                          children: [
                            FilterChip(
                              label: Text(
                                'All · ${snapshot.applications.length}',
                              ),
                              selected: _sourceFilter == null,
                              showCheckmark: false,
                              onSelected: (_) =>
                                  setState(() => _sourceFilter = null),
                            ),
                            for (final source in presentSources)
                              FilterChip(
                                avatar: Icon(
                                  SourceStyle.of(source).icon,
                                  size: 18,
                                  color: SourceStyle.of(source).color,
                                ),
                                label: Text(
                                  '${sourceName(source)} · ${counts[source] ?? 0}',
                                ),
                                selected: _sourceFilter == source,
                                showCheckmark: false,
                                onSelected: (selected) => setState(
                                  () =>
                                      _sourceFilter = selected ? source : null,
                                ),
                              ),
                          ],
                        ),
                        if (problems.isNotEmpty) ...[
                          const SizedBox(height: Space.lg),
                          _SourceProblems(problems: problems),
                        ],
                        const SizedBox(height: Space.lg),
                      ],
                    ),
                  ),
                ),
              ),
              if (snapshot.applications.isEmpty)
                SliverFillRemaining(
                  hasScrollBody: false,
                  child: _EmptyInventory(sources: snapshot.sources),
                )
              else if (applications.isEmpty)
                SliverFillRemaining(
                  hasScrollBody: false,
                  child: MessageState(
                    icon: Icons.search_off,
                    title: 'No applications match these filters.',
                    message: 'Try a different search or choose another source.',
                    action: TextButton(
                      onPressed: () => setState(() {
                        _searchController.clear();
                        _sourceFilter = null;
                      }),
                      child: const Text('Clear filters'),
                    ),
                  ),
                )
              else
                SliverPadding(
                  padding: const EdgeInsets.fromLTRB(
                    Space.xl,
                    0,
                    Space.xl,
                    Space.xl,
                  ),
                  sliver: SliverList.builder(
                    itemCount: applications.length,
                    itemBuilder: (context, index) => ContentFrame(
                      child: _ApplicationRow(
                        application: applications[index],
                        isFirst: index == 0,
                        isLast: index == applications.length - 1,
                        refreshInventory: widget.onRefresh,
                        loadOperationPreview: widget.loadOperationPreview,
                        discardOperationPreview: widget.discardOperationPreview,
                      ),
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _SourceProblems extends StatelessWidget {
  const _SourceProblems({required this.problems});

  final List<InventorySourceStatus> problems;

  @override
  Widget build(BuildContext context) => NoticeBanner(
    tone: Tone.warning,
    title: 'Some sources could not be fully read',
    children: [
      for (final source in problems)
        Padding(
          padding: const EdgeInsets.only(top: Space.sm),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                sourceScopeLabel(source.source, source.scope),
                style: const TextStyle(fontWeight: FontWeight.w600),
              ),
              Text(
                [backendStateLabel(source.state), ?source.message].join(' — '),
              ),
            ],
          ),
        ),
    ],
  );
}

class _ApplicationRow extends StatelessWidget {
  const _ApplicationRow({
    required this.application,
    required this.isFirst,
    required this.isLast,
    required this.refreshInventory,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final InstalledApplication application;
  final bool isFirst;
  final bool isLast;
  final ReloadCallback refreshInventory;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    final size = displaySize(application);
    final secondary = [
      if (application.version != null) application.version!,
      ?application.publisher,
    ].join(' · ');
    const radius = Radius.circular(14);
    final borderRadius = BorderRadius.vertical(
      top: isFirst ? radius : Radius.zero,
      bottom: isLast ? radius : Radius.zero,
    );
    final canUninstall = _canUninstall(application);

    return Material(
      color: Theme.of(context).cardTheme.color,
      shape: RoundedRectangleBorder(borderRadius: borderRadius),
      clipBehavior: Clip.antiAlias,
      child: InkWell(
        onTap: () => Navigator.of(context).push(
          MaterialPageRoute<void>(
            builder: (context) => ApplicationDetailsScreen(
              application: application,
              refreshInventory: refreshInventory,
              loadOperationPreview: loadOperationPreview,
              discardOperationPreview: discardOperationPreview,
            ),
          ),
        ),
        child: Container(
          decoration: BoxDecoration(
            borderRadius: borderRadius,
            border: Border(
              left: BorderSide(
                color: scheme.outlineVariant.withValues(alpha: 0.7),
              ),
              right: BorderSide(
                color: scheme.outlineVariant.withValues(alpha: 0.7),
              ),
              top: isFirst
                  ? BorderSide(
                      color: scheme.outlineVariant.withValues(alpha: 0.7),
                    )
                  : BorderSide.none,
              bottom: BorderSide(
                color: scheme.outlineVariant.withValues(alpha: 0.7),
              ),
            ),
          ),
          padding: const EdgeInsets.symmetric(
            horizontal: Space.lg,
            vertical: Space.md,
          ),
          child: Row(
            children: [
              AppIcon(
                name: application.displayName,
                iconPath: application.iconPath,
                source: application.source,
              ),
              const SizedBox(width: Space.lg),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      application.displayName,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.titleSmall?.copyWith(
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    if (secondary.isNotEmpty)
                      Text(
                        secondary,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                  ],
                ),
              ),
              const SizedBox(width: Space.md),
              SourceBadge(
                source: application.source,
                detail: application.source == InstallationSource.snap
                    ? null
                    : scopeName(application.source, application.scope),
              ),
              SizedBox(
                width: 84,
                child: Text(
                  size == null ? '' : formatBytes(size),
                  textAlign: TextAlign.right,
                  style: textTheme.bodySmall?.copyWith(
                    color: scheme.onSurfaceVariant,
                  ),
                ),
              ),
              PopupMenuButton<String>(
                tooltip: 'More actions',
                icon: const Icon(Icons.more_vert),
                itemBuilder: (context) => [
                  const PopupMenuItem(
                    value: 'details',
                    child: ListTile(
                      leading: Icon(Icons.info_outline),
                      title: Text('Details'),
                      contentPadding: EdgeInsets.zero,
                    ),
                  ),
                  PopupMenuItem(
                    value: 'uninstall',
                    enabled: canUninstall,
                    child: ListTile(
                      leading: Icon(
                        Icons.delete_outline,
                        color: canUninstall ? scheme.error : null,
                      ),
                      title: const Text('Uninstall…'),
                      subtitle: canUninstall
                          ? null
                          : const Text('Not managed by Steward'),
                      contentPadding: EdgeInsets.zero,
                    ),
                  ),
                ],
                onSelected: (value) {
                  if (value == 'details') {
                    Navigator.of(context).push(
                      MaterialPageRoute<void>(
                        builder: (context) => ApplicationDetailsScreen(
                          application: application,
                          refreshInventory: refreshInventory,
                          loadOperationPreview: loadOperationPreview,
                          discardOperationPreview: discardOperationPreview,
                        ),
                      ),
                    );
                  } else {
                    openOperationPreview(
                      context,
                      installationId: application.installationId,
                      operationType: OperationType.uninstall,
                      loadPreview: loadOperationPreview,
                      discardPreview: discardOperationPreview,
                      refreshInventory: refreshInventory,
                      displayName: application.displayName,
                      iconPath: application.iconPath,
                    );
                  }
                },
              ),
            ],
          ),
        ),
      ),
    );
  }
}

bool _canUninstall(InstalledApplication application) =>
    application.source != InstallationSource.appImage ||
    application.management.canUninstall;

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
    return MessageState(
      icon: anyQueryableSource ? Icons.apps_outlined : Icons.cloud_off_outlined,
      tone: anyQueryableSource ? Tone.neutral : Tone.warning,
      title: anyQueryableSource
          ? 'No installed applications were found in available sources.'
          : 'No applications could be loaded. Check source status above.',
    );
  }
}

/// Everything Steward knows about one installed application.
class ApplicationDetailsScreen extends StatelessWidget {
  const ApplicationDetailsScreen({
    super.key,
    required this.application,
    required this.refreshInventory,
    required this.loadOperationPreview,
    required this.discardOperationPreview,
  });

  final InstalledApplication application;
  final ReloadCallback refreshInventory;
  final LoadOperationPreview loadOperationPreview;
  final OperationCommand discardOperationPreview;

  @override
  Widget build(BuildContext context) {
    final textTheme = Theme.of(context).textTheme;
    final scheme = Theme.of(context).colorScheme;
    final canUninstall = _canUninstall(application);

    return Scaffold(
      appBar: AppBar(title: Text(application.displayName)),
      body: ListView(
        padding: const EdgeInsets.all(Space.xl),
        children: [
          ContentFrame(
            maxWidth: 820,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    AppIcon(
                      name: application.displayName,
                      iconPath: application.iconPath,
                      source: application.source,
                      size: 80,
                    ),
                    const SizedBox(width: Space.xl),
                    Expanded(
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            application.displayName,
                            style: textTheme.headlineSmall?.copyWith(
                              fontWeight: FontWeight.w600,
                            ),
                          ),
                          if (application.publisher != null)
                            Text(
                              application.publisher!,
                              style: textTheme.bodyMedium?.copyWith(
                                color: scheme.onSurfaceVariant,
                              ),
                            ),
                          const SizedBox(height: Space.sm),
                          Wrap(
                            spacing: Space.sm,
                            runSpacing: Space.xs,
                            children: [
                              SourceBadge(
                                source: application.source,
                                detail: scopeName(
                                  application.source,
                                  application.scope,
                                ),
                              ),
                              if (application.version != null)
                                StatusPill(
                                  label: 'Version ${application.version}',
                                  tone: Tone.neutral,
                                ),
                            ],
                          ),
                          const SizedBox(height: Space.lg),
                          Wrap(
                            spacing: Space.sm,
                            runSpacing: Space.sm,
                            children: [
                              if (canUninstall)
                                OutlinedButton.icon(
                                  style: OutlinedButton.styleFrom(
                                    foregroundColor: scheme.error,
                                    side: BorderSide(
                                      color: scheme.error.withValues(
                                        alpha: 0.5,
                                      ),
                                    ),
                                  ),
                                  onPressed: () => openOperationPreview(
                                    context,
                                    installationId: application.installationId,
                                    operationType: OperationType.uninstall,
                                    loadPreview: loadOperationPreview,
                                    discardPreview: discardOperationPreview,
                                    refreshInventory: refreshInventory,
                                    displayName: application.displayName,
                                    iconPath: application.iconPath,
                                  ),
                                  icon: const Icon(Icons.delete_outline),
                                  label: const Text('Uninstall…'),
                                ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ],
                ),
                if (!canUninstall) ...[
                  const SizedBox(height: Space.xl),
                  const NoticeBanner(
                    tone: Tone.neutral,
                    title: 'Uninstall is disabled',
                    message: 'Steward only removes an AppImage that is inside your home folder and has its own menu entry, with neither file a link.',
                  ),
                ],
                if (application.source == InstallationSource.appImage) ...[
                  const SizedBox(height: Space.md),
                  const NoticeBanner(
                    tone: Tone.info,
                    title: 'No automatic updates',
                    message: 'Automatic AppImage updates are unsupported unless a verified update mechanism is available.',
                  ),
                ],
                const SectionTitle('Storage'),
                _StorageCard(storage: application.storage),
                const SectionTitle('About'),
                InfoCard(
                  children: [
                    InfoRow(
                      'Installation source',
                      sourceName(application.source),
                    ),
                    InfoRow(
                      'Installation scope',
                      scopeName(application.source, application.scope),
                    ),
                    InfoRow(
                      'Installed version',
                      application.version ?? 'Unknown',
                    ),
                    if (application.revision != null)
                      InfoRow('Revision', application.revision!),
                    InfoRow(
                      'Application identifier',
                      application.applicationIdentifier ?? 'Unknown',
                    ),
                    if (application.packageName != null)
                      InfoRow('Package', application.packageName!),
                    if (application.architecture != null)
                      InfoRow('Architecture', application.architecture!),
                    if (application.branch != null)
                      InfoRow('Branch or channel', application.branch!),
                    if (application.origin != null)
                      InfoRow('Origin', application.origin!),
                    if (application.installationLocation != null)
                      InfoRow(
                        'Installation location',
                        application.installationLocation!,
                      ),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }
}

class _StorageCard extends StatelessWidget {
  const _StorageCard({required this.storage});

  final StorageBreakdown storage;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final entries = <(String, StorageValue, Color)>[
      ('Application files', storage.applicationOwned, const Color(0xFF3C6EB4)),
      ('Package files', storage.packageOwned, const Color(0xFF4A86CF)),
      (
        'Shared runtimes & dependencies',
        storage.sharedDependencies,
        const Color(0xFF8A5CC2),
      ),
      ('Cached downloads', storage.cachedDownloads, const Color(0xFFD9622B)),
      ('User data', storage.userData, const Color(0xFF1B9E77)),
    ];
    final known = entries
        .where(
          (entry) => entry.$2.bytes != null && entry.$2.bytes! > BigInt.zero,
        )
        .toList();
    final knownTotal = known.fold<double>(
      0,
      (sum, entry) => sum + entry.$2.bytes!.toDouble(),
    );
    final textTheme = Theme.of(context).textTheme;

    return Card(
      child: Padding(
        padding: const EdgeInsets.all(Space.lg),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              crossAxisAlignment: CrossAxisAlignment.baseline,
              textBaseline: TextBaseline.alphabetic,
              children: [
                Text(
                  storage.total.bytes != null
                      ? storageValueLabel(storage.total)
                      : knownTotal > 0
                      ? '≥ ${formatBytes(BigInt.from(knownTotal))}'
                      : 'Size unknown',
                  style: textTheme.headlineSmall?.copyWith(
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(width: Space.sm),
                Expanded(
                  child: Text(
                    storage.total.bytes != null
                        ? 'total'
                        : knownTotal > 0
                        ? 'measured so far; some parts could not be measured'
                        : '',
                    style: textTheme.bodySmall?.copyWith(
                      color: scheme.onSurfaceVariant,
                    ),
                  ),
                ),
              ],
            ),
            if (knownTotal > 0) ...[
              const SizedBox(height: Space.md),
              ClipRRect(
                borderRadius: BorderRadius.circular(6),
                child: SizedBox(
                  height: 10,
                  child: Row(
                    children: [
                      for (final entry in known)
                        Expanded(
                          flex:
                              ((entry.$2.bytes!.toDouble() / knownTotal) * 1000)
                                  .round()
                                  .clamp(1, 1000),
                          child: Container(color: entry.$3),
                        ),
                    ],
                  ),
                ),
              ),
            ],
            const SizedBox(height: Space.md),
            for (final entry in entries)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: Space.xs),
                child: Row(
                  children: [
                    Container(
                      width: 10,
                      height: 10,
                      decoration: BoxDecoration(
                        color: entry.$2.bytes == null
                            ? scheme.outlineVariant
                            : entry.$3,
                        shape: BoxShape.circle,
                      ),
                    ),
                    const SizedBox(width: Space.sm),
                    Expanded(child: Text(entry.$1)),
                    if (entry.$2.explanation != null)
                      Tooltip(
                        message: entry.$2.explanation!,
                        child: Icon(
                          Icons.info_outline,
                          size: 16,
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                    const SizedBox(width: Space.sm),
                    SizedBox(
                      width: 110,
                      child: Text(
                        storageValueLabel(entry.$2),
                        textAlign: TextAlign.right,
                        style: TextStyle(
                          color: entry.$2.bytes == null
                              ? scheme.onSurfaceVariant
                              : null,
                          fontFeatures: const [FontFeature.tabularFigures()],
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            const SizedBox(height: Space.xs),
            Text(
              '≈ means estimated. Steward never guesses: unknown sizes stay unknown.',
              style: textTheme.bodySmall?.copyWith(
                color: scheme.onSurfaceVariant,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

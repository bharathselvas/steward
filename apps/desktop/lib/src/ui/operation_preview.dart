import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/operations/model.dart';
import 'package:steward/src/ui/bridge.dart';
import 'package:steward/src/ui/format.dart';
import 'package:steward/src/ui/theme.dart';
import 'package:steward/src/ui/widgets.dart';

/// Opens the review screen for updating or uninstalling one application.
Future<void> openOperationPreview(
  BuildContext context, {
  required String installationId,
  required OperationType operationType,
  required LoadOperationPreview loadPreview,
  required OperationCommand discardPreview,
  required ReloadCallback refreshInventory,
  String? displayName,
  String? iconPath,
}) => Navigator.of(context).push(
  MaterialPageRoute<void>(
    builder: (context) => OperationPreviewScreen(
      installationId: installationId,
      operationType: operationType,
      loadPreview: loadPreview,
      discardPreview: discardPreview,
      refreshInventory: refreshInventory,
      displayName: displayName,
      iconPath: iconPath,
    ),
  ),
);

class OperationPreviewScreen extends StatefulWidget {
  const OperationPreviewScreen({
    super.key,
    required this.installationId,
    required this.operationType,
    this.loadPreview = defaultLoadOperationPreview,
    this.discardPreview = defaultDiscardOperationPreview,
    this.confirm = defaultConfirmOperation,
    this.execute = defaultExecuteOperation,
    this.loadStatus = defaultLoadOperationStatus,
    this.refreshInventory = noopRefresh,
    this.displayName,
    this.iconPath,
  });

  final String installationId;
  final OperationType operationType;
  final LoadOperationPreview loadPreview;
  final OperationCommand discardPreview;
  final OperationCommand confirm;
  final LoadOperation execute;
  final LoadOperation loadStatus;
  final ReloadCallback refreshInventory;
  final String? displayName;
  final String? iconPath;

  @override
  State<OperationPreviewScreen> createState() => _OperationPreviewScreenState();
}

class _OperationPreviewScreenState extends State<OperationPreviewScreen> {
  late Future<OperationPreview> _preview;
  OperationPreview? _loaded;
  OperationPreview? _currentPreview;
  bool _discarded = false;
  bool _discarding = false;
  String? _discardError;
  bool _executing = false;
  bool _executionStarted = false;
  String? _executionError;
  String? _cancellationMessage;
  bool _cancelling = false;

  bool get _isUpdate => widget.operationType == OperationType.update;

  @override
  void initState() {
    super.initState();
    _load();
  }

  void _load() {
    _preview = widget.loadPreview(widget.installationId, widget.operationType);
    _preview.then<void>((preview) {
      _loaded = preview;
    }, onError: (_) {});
  }

  @override
  void dispose() {
    // Leaving without confirming releases the reserved preview so it does not
    // block a later operation on the same application.
    final preview = _currentPreview ?? _loaded;
    if (preview != null &&
        !_discarded &&
        !_executionStarted &&
        preview.state == OperationState.awaitingConfirmation) {
      unawaited(
        releaseQuietly(widget.discardPreview, preview.operationId.value),
      );
    }
    super.dispose();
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
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) =>
          _ConfirmOperationDialog(preview: preview, isUpdate: _isUpdate),
    );
    if (confirmed != true || !mounted) return;

    setState(() {
      _executing = true;
      _executionStarted = true;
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
          _executionStarted = false;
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
          if (mounted) setState(() => _executionError = error.toString());
          break;
        }
        if (!mounted) return;
        setState(() => _currentPreview = status);
        if (_isTerminal(status.state)) break;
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

  Future<void> _requestCancellation(OperationPreview preview) async {
    setState(() {
      _cancelling = true;
      _cancellationMessage = null;
    });
    try {
      final result = await widget.discardPreview(preview.operationId.value);
      if (!mounted) return;
      setState(() {
        _cancelling = false;
        _cancellationMessage = result.error?.message ?? 'Cancellation requested. This is not a rollback; Steward will verify the final state.';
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
    return PopScope(
      canPop: !_executing,
      child: Scaffold(
        appBar: AppBar(
          title: Text(_isUpdate ? 'Review update' : 'Review uninstall'),
        ),
        body: FutureBuilder<OperationPreview>(
          future: _preview,
          builder: (context, snapshot) {
            if (snapshot.hasError) {
              return ErrorState(
                title: 'Could not prepare the preview',
                message: snapshot.error.toString(),
                onRetry: () async {
                  setState(_load);
                  await _preview;
                },
              );
            }
            if (!snapshot.hasData) {
              return LoadingState(
                message: _isUpdate
                    ? 'Working out exactly what the update will change…'
                    : 'Working out exactly what will be removed…',
              );
            }
            final preview = _currentPreview ?? snapshot.data!;
            return _buildPreview(context, preview);
          },
        ),
        bottomNavigationBar: FutureBuilder<OperationPreview>(
          future: _preview,
          builder: (context, snapshot) {
            if (!snapshot.hasData) return const SizedBox.shrink();
            return _buildActionBar(context, _currentPreview ?? snapshot.data!);
          },
        ),
      ),
    );
  }

  _Capabilities _capabilities(OperationPreview preview) {
    final source = preview.target.source;
    final supportsExecution =
        source == InstallationSource.flatpak ||
        source == InstallationSource.snap ||
        source == InstallationSource.rpm ||
        (source == InstallationSource.appImage && !_isUpdate);
    final rpmPreviewIncomplete =
        source == InstallationSource.rpm &&
        preview.previewStatus != PreviewStatus.complete;
    final executionUnavailable =
        preview.previewStatus == PreviewStatus.unsupported ||
        preview.authorizationRequirement ==
            AuthorizationRequirement.polkitUnavailable ||
        preview.state == OperationState.failed ||
        rpmPreviewIncomplete;
    final canExecute =
        supportsExecution &&
        !executionUnavailable &&
        preview.state == OperationState.awaitingConfirmation &&
        preview.confirmationStatus == ConfirmationStatus.pending;
    return _Capabilities(
      supportsExecution: supportsExecution,
      executionUnavailable: executionUnavailable,
      rpmPreviewIncomplete: rpmPreviewIncomplete,
      canExecute: canExecute,
    );
  }

  Widget _buildPreview(BuildContext context, OperationPreview preview) {
    final capabilities = _capabilities(preview);
    final target = preview.target;
    final name =
        target.displayName ?? widget.displayName ?? 'Selected application';
    final textTheme = Theme.of(context).textTheme;
    final muted = Theme.of(context).colorScheme.onSurfaceVariant;

    final versionLine = _isUpdate
        ? '${target.installedVersion ?? 'Current version unknown'}  →  '
              '${target.proposedVersion ?? (target.proposedRevision != null ? 'revision ${target.proposedRevision}' : 'new version')}'
        : 'Version ${target.installedVersion ?? 'unknown'}';

    return ListView(
      padding: const EdgeInsets.all(Space.xl),
      children: [
        ContentFrame(
          maxWidth: 820,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  AppIcon(
                    name: name,
                    iconPath: widget.iconPath,
                    source: target.source,
                    size: 64,
                  ),
                  const SizedBox(width: Space.lg),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          name,
                          style: textTheme.headlineSmall?.copyWith(
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        const SizedBox(height: Space.xs),
                        Wrap(
                          spacing: Space.sm,
                          runSpacing: Space.xs,
                          crossAxisAlignment: WrapCrossAlignment.center,
                          children: [
                            if (target.source != null)
                              SourceBadge(
                                source: target.source!,
                                detail: target.scope == null
                                    ? null
                                    : scopeName(target.source!, target.scope!),
                              ),
                            Text(
                              versionLine,
                              style: textTheme.bodyMedium?.copyWith(
                                color: muted,
                              ),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ],
              ),
              const SizedBox(height: Space.xl),
              _statusBanner(preview, capabilities),
              if (_otherApplications(preview) case final names?) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.error,
                  icon: Icons.warning_amber_rounded,
                  title: 'This also removes: $names',
                  message:
                      'Removing ${preview.target.displayName ?? 'this application'} leaves them unused.',
                ),
              ],
              if (_cancellationMessage != null) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.info,
                  title: 'Transaction cancellation',
                  message: _cancellationMessage,
                ),
              ],
              if (_executionError != null) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.error,
                  title: 'Operation failed',
                  message: _executionError,
                ),
              ],
              if (_discardError != null) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.error,
                  title: 'Could not cancel the preview',
                  message: _discardError,
                ),
              ],
              if (preview.error != null &&
                  !capabilities.executionUnavailable &&
                  preview.result == null) ...[
                const SizedBox(height: Space.md),
                NoticeBanner(
                  tone: Tone.error,
                  title: 'Problem reported',
                  message: preview.error!.message,
                ),
              ],
              SectionTitle(
                capabilities.executionUnavailable
                    ? 'What this would have changed'
                    : 'What will happen',
              ),
              Card(
                child: Padding(
                  padding: const EdgeInsets.symmetric(vertical: Space.sm),
                  child: Column(
                    children: [
                      for (final effect in _effects(
                        preview,
                        name,
                        blocked: capabilities.executionUnavailable,
                      ))
                        _EffectRow(effect: effect),
                    ],
                  ),
                ),
              ),
              if (preview.warnings.any(_isGeneralWarning)) ...[
                const SectionTitle('Things to know'),
                for (final warning in preview.warnings.where(
                  _isGeneralWarning,
                )) ...[
                  NoticeBanner(
                    tone: warning.severity == WarningSeverity.critical
                        ? Tone.error
                        : warning.severity == WarningSeverity.caution
                        ? Tone.warning
                        : Tone.info,
                    title: _warningTitle(warning.code),
                    message: warning.message,
                  ),
                  const SizedBox(height: Space.sm),
                ],
              ],
              if (preview.affectedPackages.isNotEmpty ||
                  preview.dependenciesAdded.isNotEmpty ||
                  preview.dependenciesRemoved.isNotEmpty) ...[
                SectionTitle(
                  'Package changes',
                  subtitle: preview.dependencyEffectsComplete
                      ? null
                      : 'Dependency effects could not be fully listed.',
                ),
                _PackageChanges(preview: preview),
              ],
              const SizedBox(height: Space.lg),
              _TechnicalDetails(preview: preview),
              const SizedBox(height: Space.xl),
            ],
          ),
        ),
      ],
    );
  }

  Widget _statusBanner(OperationPreview preview, _Capabilities capabilities) {
    final result = preview.result;
    final name = preview.target.displayName ?? 'The application';
    if (_discarded) {
      return const NoticeBanner(
        tone: Tone.success,
        icon: Icons.undo,
        title: 'Preview discarded. No package changes were made.',
      );
    }
    if (result != null && !_wasRefused(preview)) {
      final tone = switch (result.outcome) {
        OperationOutcome.succeeded => Tone.success,
        OperationOutcome.cancelled => Tone.neutral,
        OperationOutcome.partial => Tone.warning,
        OperationOutcome.failed => Tone.error,
      };
      final title = switch (result.outcome) {
        OperationOutcome.succeeded =>
          _isUpdate ? '$name was updated' : '$name was uninstalled',
        OperationOutcome.cancelled => 'The operation was cancelled',
        OperationOutcome.partial => 'Only part of the operation completed',
        OperationOutcome.failed =>
          _isUpdate ? 'The update failed' : 'The uninstall failed',
      };
      return NoticeBanner(
        tone: tone,
        title: title,
        message: {
          result.message ?? 'Operation finished.',
          if (result.error != null) result.error!.message,
        }.join('\n'),
      );
    }
    if (_executing || preview.state == OperationState.running) {
      final progress = preview.progress;
      return Card(
        child: Padding(
          padding: const EdgeInsets.all(Space.lg),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Row(
                children: [
                  const SizedBox(
                    width: 20,
                    height: 20,
                    child: CircularProgressIndicator(strokeWidth: 2.5),
                  ),
                  const SizedBox(width: Space.md),
                  Expanded(
                    child: Text(
                      operationStateLabel(
                        preview.state,
                        cancelling: _cancelling,
                      ),
                      style: Theme.of(context).textTheme.titleSmall
                          ?.copyWith(fontWeight: FontWeight.w600),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: Space.md),
              ClipRRect(
                borderRadius: BorderRadius.circular(4),
                child: LinearProgressIndicator(
                  minHeight: 6,
                  value: progress?.percent == null
                      ? null
                      : progress!.percent! / 100,
                ),
              ),
              if (progress != null) ...[
                const SizedBox(height: Space.sm),
                Text(progress.message),
              ],
              const SizedBox(height: Space.sm),
              Text(
                'You may be asked for your password. Keep Steward open until this finishes.',
                style: Theme.of(context).textTheme.bodySmall,
              ),
            ],
          ),
        ),
      );
    }
    if (!capabilities.supportsExecution) {
      return NoticeBanner(
        tone: Tone.neutral,
        icon: Icons.visibility_outlined,
        title: 'Preview only',
        message: preview.target.source == InstallationSource.appImage
            ? 'AppImages have no verified updater, so Steward can only show what it knows.'
            : 'Steward cannot change packages from this source.',
      );
    }
    if (capabilities.executionUnavailable) {
      return NoticeBanner(
        tone: Tone.warning,
        icon: Icons.block,
        title: _isUpdate
            ? 'Steward won\'t run this update'
            : 'Steward won\'t run this uninstall',
        message:
            preview.error?.message ??
            (capabilities.rpmPreviewIncomplete
                ? 'The PackageKit transaction plan is incomplete.'
                : 'The preview or required authorization service is unavailable.'),
      );
    }
    if (preview.state == OperationState.cancelled) {
      return const NoticeBanner(
        tone: Tone.neutral,
        title: 'This preview is no longer active',
        message: 'It was cancelled or replaced by a newer preview. Nothing was changed.',
      );
    }
    return NoticeBanner(
      tone: Tone.info,
      icon: Icons.verified_user_outlined,
      title: 'Nothing changes until you confirm',
      message: 'Review the details below. ${_authorizationNote(preview)}',
    );
  }

  String _authorizationNote(OperationPreview preview) =>
      switch (preview.target.source) {
        InstallationSource.snap => 'snapd may ask for your password.',
        InstallationSource.flatpak =>
          preview.target.scope == InstallationScope.user
              ? 'User installations usually do not need a password.'
              : 'Flatpak may ask for your password.',
        InstallationSource.rpm =>
          'PackageKit will ask for your password if needed.',
        _ => 'No password is needed.',
      };

  List<_Effect> _effects(
    OperationPreview preview,
    String name, {
    required bool blocked,
  }) {
    final target = preview.target;
    final source = target.source;
    final effects = <_Effect>[];
    if (_isUpdate) {
      final from = target.installedVersion;
      final to = target.proposedVersion;
      effects.add(
        _Effect(
          Icons.upgrade,
          to == null
              ? '$name will be updated to the newest available version.'
              : '$name will be updated${from == null ? '' : ' from $from'} to $to.',
        ),
      );
      if (source == InstallationSource.snap) {
        effects.add(
          _Effect(
            Icons.alt_route,
            'Snap revision ${target.installedRevision ?? 'unknown'} → '
            '${target.proposedRevision ?? 'latest'} on channel ${target.branch ?? 'unknown'}.',
          ),
        );
      }
      if (source == InstallationSource.flatpak &&
          preview.previewStatus == PreviewStatus.incomplete) {
        effects.add(
          const _Effect(
            Icons.help_outline,
            'Runtime/dependency changes can only be listed by Flatpak while it updates.',
          ),
        );
      }
    } else {
      effects.add(
        _Effect(
          Icons.delete_outline,
          '$name will be removed from this computer.',
        ),
      );
      effects.add(switch (source) {
        InstallationSource.flatpak => const _Effect(
          Icons.folder_shared_outlined,
          'Your app data is kept. Shared runtimes stay installed.',
        ),
        InstallationSource.snap => const _Effect(
          Icons.backup_outlined,
          'snapd may save a restorable snapshot of the app data before removing it.',
        ),
        InstallationSource.rpm => const _Effect(
          Icons.folder_shared_outlined,
          'Your personal files are not touched.',
        ),
        InstallationSource.appImage => const _Effect(
          Icons.folder_shared_outlined,
          'Only the AppImage file and its launcher are deleted. Your data stays.',
        ),
        null => const _Effect(
          Icons.help_outline,
          'The source of this application is unknown.',
        ),
      });
    }

    final extras = _extraPackages(preview);
    final removed = extras
        .where((package) => package.change == PackageChangeKind.remove)
        .length;
    final added = extras
        .where((package) => package.change == PackageChangeKind.install)
        .length;
    final changed = extras.length - removed - added;
    if (removed > 0) {
      effects.add(
        _Effect(
          Icons.remove_circle_outline,
          _isUpdate
              ? '${plural(removed, 'other package')} will be removed.'
              : '${plural(removed, 'other package')} will also be removed.',
        ),
      );
    }
    if (added > 0) {
      effects.add(
        _Effect(
          Icons.add_circle_outline,
          '${plural(added, 'dependency', 'dependencies')} will be installed.',
        ),
      );
    }
    if (changed > 0) {
      effects.add(
        _Effect(
          Icons.inventory_2_outlined,
          '${plural(changed, 'other package')} will also change.',
        ),
      );
    }
    final disk = preview.diskSpaceImpact;
    if (disk?.downloadBytes != null && disk!.downloadBytes! > 0) {
      effects.add(
        _Effect(
          Icons.download_outlined,
          'About ${formatBytes(BigInt.from(disk.downloadBytes!))} will be downloaded.',
        ),
      );
    }
    if (disk?.installedDeltaBytes != null && disk!.installedDeltaBytes! != 0) {
      final delta = disk.installedDeltaBytes!;
      effects.add(
        _Effect(
          Icons.storage_outlined,
          delta > 0
              ? 'Uses about ${formatBytes(BigInt.from(delta))} more disk space.'
              : 'Frees about ${formatBytes(BigInt.from(-delta))} of disk space.',
        ),
      );
    }
    if (!blocked &&
        preview.authorizationRequirement ==
            AuthorizationRequirement.polkitRequired) {
      effects.add(
        const _Effect(
          Icons.lock_outline,
          'You will be asked for your password to authorize it.',
        ),
      );
    }
    return effects;
  }

  Widget _buildActionBar(BuildContext context, OperationPreview preview) {
    final capabilities = _capabilities(preview);
    final scheme = Theme.of(context).colorScheme;
    final buttons = <Widget>[];

    if (preview.state == OperationState.awaitingConfirmation &&
        !_discarded &&
        !_executing) {
      buttons.add(
        OutlinedButton(
          onPressed: _discarding ? null : () => _discard(preview),
          child: Text(_discarding ? 'Discarding…' : 'Discard preview'),
        ),
      );
      if (capabilities.canExecute) {
        buttons.add(
          FilledButton.icon(
            style: _isUpdate
                ? null
                : FilledButton.styleFrom(
                    backgroundColor: scheme.error,
                    foregroundColor: scheme.onError,
                  ),
            onPressed: () => _confirmAndExecute(preview),
            icon: Icon(_isUpdate ? Icons.upgrade : Icons.delete_outline),
            label: Text(
              _isUpdate ? 'Confirm and update' : 'Confirm and uninstall',
            ),
          ),
        );
      }
    } else if (_executing &&
        preview.state == OperationState.running &&
        (preview.target.source == InstallationSource.snap ||
            preview.target.source == InstallationSource.rpm)) {
      buttons.add(
        OutlinedButton(
          onPressed: _cancelling ? null : () => _requestCancellation(preview),
          child: Text(
            _cancelling
                ? 'Requesting cancellation…'
                : preview.target.source == InstallationSource.snap
                ? 'Request abort'
                : 'Request cancellation',
          ),
        ),
      );
    } else if (!_executing) {
      buttons.add(
        FilledButton.tonal(
          onPressed: () => Navigator.of(context).maybePop(),
          child: const Text('Done'),
        ),
      );
    }

    if (buttons.isEmpty) return const SizedBox.shrink();
    return Material(
      color: Theme.of(context).colorScheme.surfaceContainerLow,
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
  }
}

/// Names of other visible applications this removal takes with it, if any.
String? _otherApplications(OperationPreview preview) {
  for (final warning in preview.warnings) {
    if (warning.code == OperationWarningCode.alsoRemovesApplications) {
      return warning.message;
    }
  }
  return null;
}

bool _isGeneralWarning(OperationWarning warning) =>
    warning.code != OperationWarningCode.alsoRemovesApplications;

/// The preview was rejected before anything was confirmed or run.
bool _wasRefused(OperationPreview preview) =>
    preview.confirmationStatus != ConfirmationStatus.confirmed &&
    preview.previewStatus != PreviewStatus.complete &&
    preview.state == OperationState.failed;

/// Every package in the plan except the selected one, listed once each.
/// Backends may repeat dependencies inside `affectedPackages`.
List<AffectedPackage> _extraPackages(OperationPreview preview) {
  final seen = <String>{};
  return [
    for (final package in [
      ...preview.affectedPackages,
      ...preview.dependenciesAdded,
      ...preview.dependenciesRemoved,
    ])
      if (!package.isTarget &&
          seen.add('${package.packageName}.${package.architecture}'))
        package,
  ];
}

class _Capabilities {
  const _Capabilities({
    required this.supportsExecution,
    required this.executionUnavailable,
    required this.rpmPreviewIncomplete,
    required this.canExecute,
  });

  final bool supportsExecution;
  final bool executionUnavailable;
  final bool rpmPreviewIncomplete;
  final bool canExecute;
}

class _Effect {
  const _Effect(this.icon, this.text);

  final IconData icon;
  final String text;
}

class _EffectRow extends StatelessWidget {
  const _EffectRow({required this.effect});

  final _Effect effect;

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.symmetric(
      horizontal: Space.lg,
      vertical: Space.sm,
    ),
    child: Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Icon(
          effect.icon,
          size: 20,
          color: Theme.of(context).colorScheme.primary,
        ),
        const SizedBox(width: Space.md),
        Expanded(child: Text(effect.text)),
      ],
    ),
  );
}

String _warningTitle(OperationWarningCode code) => switch (code) {
  OperationWarningCode.incompletePreview => 'The preview is incomplete',
  OperationWarningCode.metadataMayBeStale =>
    'Package information may be out of date',
  OperationWarningCode.dependenciesNotResolved =>
    'Dependencies not fully resolved',
  OperationWarningCode.userDataRetention => 'About your data',
  OperationWarningCode.sharedFileRisk => 'Also affected',
  OperationWarningCode.alsoRemovesApplications => 'This also removes',
  OperationWarningCode.humanReadablePreview => 'Backend summary',
  OperationWarningCode.authorizationUnavailable => 'Authorization unavailable',
};

class _PackageChanges extends StatelessWidget {
  const _PackageChanges({required this.preview});

  final OperationPreview preview;

  @override
  Widget build(BuildContext context) {
    final rows = <Widget>[
      for (final package in preview.affectedPackages)
        if (package.isTarget) _PackageRow(package: package),
      for (final package in _extraPackages(preview))
        _PackageRow(package: package),
    ];
    return Card(
      child: Column(
        children: [
          for (var index = 0; index < rows.length; index++) ...[
            if (index > 0) const Divider(indent: Space.lg, endIndent: Space.lg),
            rows[index],
          ],
        ],
      ),
    );
  }
}

class _PackageRow extends StatelessWidget {
  const _PackageRow({required this.package});

  final AffectedPackage package;

  @override
  Widget build(BuildContext context) {
    final muted = Theme.of(context).colorScheme.onSurfaceVariant;
    final versions = [
      if (package.installedVersion != null) package.installedVersion!,
      if (package.proposedVersion != null) package.proposedVersion!,
    ].join('  →  ');
    return ListTile(
      title: Text(package.packageName),
      subtitle: Text(
        [if (versions.isNotEmpty) versions, ?package.architecture].join(' · '),
        style: TextStyle(color: muted),
      ),
      trailing: Wrap(
        spacing: Space.sm,
        children: [
          if (package.isTarget)
            const StatusPill(label: 'Target', tone: Tone.info),
          StatusPill(
            label: packageChangeLabel(package.change),
            tone:
                package.change == PackageChangeKind.remove ||
                    package.change == PackageChangeKind.downgrade
                ? Tone.warning
                : Tone.neutral,
          ),
        ],
      ),
    );
  }
}

class _TechnicalDetails extends StatelessWidget {
  const _TechnicalDetails({required this.preview});

  final OperationPreview preview;

  @override
  Widget build(BuildContext context) {
    final target = preview.target;
    return Card(
      child: ExpansionTile(
        shape: const Border(),
        collapsedShape: const Border(),
        leading: const Icon(Icons.code),
        title: const Text('Technical details'),
        subtitle: Text(
          'Operation ${operationStateLabel(preview.state)} · '
          'Preview ${preview.previewStatus.name}',
        ),
        childrenPadding: const EdgeInsets.only(bottom: Space.sm),
        children: [
          InfoRow('Operation ID', preview.operationId.value),
          InfoRow('Installation', target.installation.value),
          if (target.applicationIdentifier != null)
            InfoRow('Application ID', target.applicationIdentifier!),
          if (target.backendIdentity != null)
            InfoRow('Backend identity', target.backendIdentity!),
          if (target.architecture != null)
            InfoRow('Architecture', target.architecture!),
          if (target.branch != null)
            InfoRow('Branch or channel', target.branch!),
          if (target.origin != null) InfoRow('Origin', target.origin!),
          if (target.installedCommit != null)
            InfoRow('Installed commit', target.installedCommit!),
          if (target.proposedCommit != null)
            InfoRow('Candidate commit', target.proposedCommit!),
          if (preview.snapChangeId != null)
            InfoRow('snapd change', preview.snapChangeId!),
          if (preview.packagekitTransactionId != null)
            InfoRow('PackageKit transaction', preview.packagekitTransactionId!),
          if (preview.previewText != null)
            Padding(
              padding: const EdgeInsets.all(Space.lg),
              child: Container(
                width: double.infinity,
                padding: const EdgeInsets.all(Space.md),
                decoration: BoxDecoration(
                  color: Theme.of(context).colorScheme.surfaceContainerHighest,
                  borderRadius: BorderRadius.circular(10),
                ),
                child: SelectableText(
                  preview.previewText!,
                  style: const TextStyle(fontFamily: 'monospace', fontSize: 13),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// Second, explicit confirmation listing the exact identity of the change.
class _ConfirmOperationDialog extends StatefulWidget {
  const _ConfirmOperationDialog({
    required this.preview,
    required this.isUpdate,
  });

  final OperationPreview preview;
  final bool isUpdate;

  @override
  State<_ConfirmOperationDialog> createState() =>
      _ConfirmOperationDialogState();
}

class _ConfirmOperationDialogState extends State<_ConfirmOperationDialog> {
  bool _acceptsOtherApplications = false;

  @override
  Widget build(BuildContext context) {
    final preview = widget.preview;
    final isUpdate = widget.isUpdate;
    final otherApplications = _otherApplications(preview);
    final source = preview.target.source;
    final isSnap = source == InstallationSource.snap;
    final isFlatpak = source == InstallationSource.flatpak;
    final isRpm = source == InstallationSource.rpm;
    final isAppImage = source == InstallationSource.appImage;
    final target = preview.target;
    final scheme = Theme.of(context).colorScheme;

    final title = isSnap
        ? (isUpdate ? 'Confirm Snap refresh' : 'Confirm Snap removal')
        : isFlatpak
        ? (isUpdate ? 'Confirm Flatpak update' : 'Confirm Flatpak uninstall')
        : isAppImage
        ? 'Confirm AppImage removal'
        : (isUpdate ? 'Confirm RPM update' : 'Confirm RPM uninstall');

    final facts = <(String, String)>[
      ('Application', target.displayName ?? 'Unknown'),
      ('ID', target.applicationIdentifier ?? 'Unknown'),
      if (isSnap) ('Snap', target.installation.value.replaceFirst('snap:', '')),
      if (isFlatpak) ('Installation', target.scope?.name ?? 'Unknown'),
      if (isRpm)
        (
          'RPM package',
          '${target.backendIdentity?.split(';').first ?? 'Unknown'} '
              '(${target.architecture ?? 'architecture unknown'})',
        ),
      if (isAppImage && target.installationLocation != null)
        ('File', target.installationLocation!),
      if (isUpdate)
        (
          'Current version',
          '${target.installedVersion ?? 'Unknown'} → '
              '${target.proposedVersion ?? 'version not reported'}',
        ),
      if (isSnap) ('Current revision', target.installedRevision ?? 'Unknown'),
      if (isSnap) ('Tracking channel', target.branch ?? 'Unknown'),
      if (isUpdate && isFlatpak)
        ('Candidate commit', target.proposedCommit ?? 'Unknown'),
    ];

    final extras = isUpdate
        ? const <AffectedPackage>[]
        : _extraPackages(preview);
    final total = extras.length + 1;

    final notes = <String>[
      if (!isUpdate && isSnap) 'Purge is not requested. snapd may create a restorable data snapshot; the original data is not left in place and snapshot behavior depends on snapd configuration.',
      if (!isUpdate && isFlatpak) 'Application data will be preserved. Related refs and unused runtimes will remain installed.',
      if (!isUpdate && isRpm) 'RPM may remove package-owned files or configuration and execute package scriptlets; Steward does not manually delete user data.',
      if (isUpdate && isRpm) 'Only this package ID is requested. Any additional package changes reported by PackageKit are listed in the preview.',
      if (preview.previewStatus == PreviewStatus.incomplete)
        isRpm
            ? 'The PackageKit transaction plan could not be fully resolved; this operation cannot be executed.'
            : 'The preview is incomplete: runtime/dependency transaction effects cannot be fully enumerated.',
      isSnap
          ? 'snapd may request authorization through Polkit.'
          : isFlatpak
          ? 'Flatpak may request authorization through the system Polkit agent.'
          : isAppImage
          ? 'The files are removed directly; no authorization is needed.'
          : 'PackageKit will request native authorization through Polkit when required.',
    ];

    return AlertDialog(
      icon: Icon(
        isUpdate ? Icons.upgrade : Icons.delete_outline,
        color: isUpdate ? scheme.primary : scheme.error,
      ),
      title: Text(title),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 520),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Container(
                padding: const EdgeInsets.all(Space.md),
                decoration: BoxDecoration(
                  color: scheme.surfaceContainerHighest,
                  borderRadius: BorderRadius.circular(12),
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    for (final (label, value) in facts)
                      Padding(
                        padding: const EdgeInsets.symmetric(vertical: 2),
                        child: SelectableText('$label: $value'),
                      ),
                  ],
                ),
              ),
              if (extras.isNotEmpty) ...[
                const SizedBox(height: Space.md),
                Text(
                  'These ${plural(extras.length, 'package')} will be removed too (add-ons of this app, or nothing else needs them):',
                  style: Theme.of(context).textTheme.titleSmall,
                ),
                const SizedBox(height: Space.xs),
                SelectableText(
                  extras.map((package) => package.packageName).join(', '),
                ),
              ],
              if (otherApplications != null) ...[
                const SizedBox(height: Space.md),
                CheckboxListTile(
                  value: _acceptsOtherApplications,
                  onChanged: (value) => setState(
                    () => _acceptsOtherApplications = value ?? false,
                  ),
                  controlAffinity: ListTileControlAffinity.leading,
                  contentPadding: EdgeInsets.zero,
                  title: Text('Also remove $otherApplications'),
                ),
              ],
              for (final note in notes) ...[
                const SizedBox(height: Space.md),
                Text(note),
              ],
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context, false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          style: isUpdate
              ? null
              : FilledButton.styleFrom(
                  backgroundColor: scheme.error,
                  foregroundColor: scheme.onError,
                ),
          onPressed: otherApplications != null && !_acceptsOtherApplications
              ? null
              : () => Navigator.pop(context, true),
          child: Text(
            isUpdate
                ? 'Confirm update'
                : extras.isEmpty
                ? 'Confirm uninstall'
                : 'Remove $total packages',
          ),
        ),
      ],
    );
  }
}

bool _isTerminal(OperationState state) => switch (state) {
  OperationState.completed ||
  OperationState.failed ||
  OperationState.cancelled ||
  OperationState.partiallyCompleted => true,
  _ => false,
};

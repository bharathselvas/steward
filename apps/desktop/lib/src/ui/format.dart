// Human-readable labels and formatting shared by the screens.

import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/inventory/updates.dart';
import 'package:steward/src/rust/operations/model.dart';

String sourceName(InstallationSource source) => switch (source) {
  InstallationSource.rpm => 'RPM / DNF',
  InstallationSource.flatpak => 'Flatpak',
  InstallationSource.snap => 'Snap',
  InstallationSource.appImage => 'AppImage',
};

String scopeName(InstallationSource source, InstallationScope scope) =>
    source == InstallationSource.snap
    ? 'snapd-managed'
    : switch (scope) {
        InstallationScope.user => 'User',
        InstallationScope.system => 'System',
        InstallationScope.unknown => 'Scope unknown',
      };

/// "Flatpak · User", the label used for a source/scope pair.
String sourceScopeLabel(InstallationSource source, InstallationScope scope) =>
    '${sourceName(source)} · ${scopeName(source, scope)}';

String operationStateLabel(OperationState state, {bool cancelling = false}) =>
    switch (state) {
      OperationState.preparing => 'Preparing',
      OperationState.validatingTarget => 'Checking the application',
      OperationState.previewReady => 'Preview ready',
      OperationState.awaitingConfirmation => 'Awaiting confirmation',
      OperationState.awaitingAuthorization => 'Waiting for authorization',
      OperationState.approved => 'Approved',
      OperationState.running => cancelling ? 'Cancelling' : 'In progress',
      OperationState.verifyingResult => 'Verifying the result',
      OperationState.completed => 'Succeeded',
      OperationState.failed => 'Failed',
      OperationState.cancelled => 'Cancelled',
      OperationState.partiallyCompleted => 'Partially completed',
    };

String operationTypeLabel(OperationType type) => switch (type) {
  OperationType.update => 'Update',
  OperationType.uninstall => 'Uninstall',
};

String operationOutcomeLabel(OperationOutcome outcome) => switch (outcome) {
  OperationOutcome.succeeded => 'Succeeded',
  OperationOutcome.failed => 'Failed',
  OperationOutcome.cancelled => 'Cancelled',
  OperationOutcome.partial => 'Partially completed',
};

String updateAllStateLabel(UpdateAllState state) => switch (state) {
  UpdateAllState.preparing => 'Preparing',
  UpdateAllState.awaitingConfirmation => 'Ready to review',
  UpdateAllState.approved => 'Approved',
  UpdateAllState.running => 'Updating',
  UpdateAllState.completed => 'Succeeded',
  UpdateAllState.partiallyCompleted => 'Partially completed',
  UpdateAllState.failed => 'Failed',
  UpdateAllState.cancelled => 'Cancelled',
};

String updateAllItemStateLabel(UpdateAllItemState state) => switch (state) {
  UpdateAllItemState.preparing => 'Pending',
  UpdateAllItemState.ready => 'Ready',
  UpdateAllItemState.upToDate => 'Up to date',
  UpdateAllItemState.unsupported => 'Unsupported',
  UpdateAllItemState.checkFailed => 'Check failed',
  UpdateAllItemState.succeeded => 'Updated',
  UpdateAllItemState.failed => 'Failed',
  UpdateAllItemState.cancelled => 'Cancelled',
  UpdateAllItemState.skipped => 'Skipped',
};

String updateAvailabilityLabel(UpdateAvailability status) => switch (status) {
  UpdateAvailability.available => 'Update available',
  UpdateAvailability.upToDate => 'Up to date',
  UpdateAvailability.unknown => 'Status unknown',
  UpdateAvailability.unsupported => 'Update check unsupported',
  UpdateAvailability.backendUnavailable => 'Source unavailable',
  UpdateAvailability.checkFailed => 'Check failed',
};

String updateCheckStatusLabel(UpdateCheckStatus status) => switch (status) {
  UpdateCheckStatus.checked => 'Checked',
  UpdateCheckStatus.partial => 'Partially checked',
  UpdateCheckStatus.unavailable => 'Unavailable',
  UpdateCheckStatus.failed => 'Check failed',
  UpdateCheckStatus.unsupported => 'Unsupported',
};

String backendStateLabel(BackendState state) => switch (state) {
  BackendState.available => 'Available',
  BackendState.partial => 'Partial results',
  BackendState.unavailable => 'Unavailable',
  BackendState.failed => 'Failed',
};

String packageChangeLabel(PackageChangeKind change) => switch (change) {
  PackageChangeKind.install => 'Install',
  PackageChangeKind.update => 'Update',
  PackageChangeKind.downgrade => 'Downgrade',
  PackageChangeKind.remove => 'Remove',
  PackageChangeKind.reinstall => 'Reinstall',
  PackageChangeKind.unknown => 'Change',
};

String formatBytes(BigInt bytes) {
  var amount = bytes.toDouble();
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  var unit = 0;
  while (amount >= 1024 && unit < units.length - 1) {
    amount /= 1024;
    unit++;
  }
  if (unit == 0) return '${amount.toStringAsFixed(0)} ${units[unit]}';
  return '${amount.toStringAsFixed(amount >= 100 ? 0 : 1)} ${units[unit]}';
}

String storageValueLabel(StorageValue value) {
  if (value.bytes == null) return 'Unknown';
  final amount = formatBytes(value.bytes!);
  return value.status == StorageMeasurementStatus.estimated
      ? '≈ $amount'
      : amount;
}

/// The most meaningful size to show for an application in a list, or null.
BigInt? displaySize(InstalledApplication application) {
  final storage = application.storage;
  for (final value in [
    storage.total,
    storage.applicationOwned,
    storage.packageOwned,
  ]) {
    if (value.bytes != null && value.bytes! > BigInt.zero) return value.bytes;
  }
  return null;
}

DateTime? fromEpochMs(BigInt? epochMs) => epochMs == null
    ? null
    : DateTime.fromMillisecondsSinceEpoch(epochMs.toInt()).toLocal();

String _two(int value) => value.toString().padLeft(2, '0');

String formatTime(DateTime time) => '${_two(time.hour)}:${_two(time.minute)}';

const _months = [
  'Jan',
  'Feb',
  'Mar',
  'Apr',
  'May',
  'Jun',
  'Jul',
  'Aug',
  'Sep',
  'Oct',
  'Nov',
  'Dec',
];

String formatDate(DateTime time) =>
    '${time.day} ${_months[time.month - 1]} ${time.year}';

String formatDateTime(DateTime time) =>
    '${formatDate(time)}, ${formatTime(time)}';

/// "Today", "Yesterday" or a date, for grouping history entries.
String dayLabel(DateTime time, {DateTime? now}) {
  final today = now ?? DateTime.now();
  final day = DateTime(time.year, time.month, time.day);
  final difference = DateTime(
    today.year,
    today.month,
    today.day,
  ).difference(day).inDays;
  if (difference == 0) return 'Today';
  if (difference == 1) return 'Yesterday';
  return formatDate(time);
}

/// "just now", "5 min ago", "3 h ago" or a date.
String relativeTime(DateTime time, {DateTime? now}) {
  final difference = (now ?? DateTime.now()).difference(time);
  if (difference.inSeconds < 45) return 'just now';
  if (difference.inMinutes < 60) return '${difference.inMinutes} min ago';
  if (difference.inHours < 24) return '${difference.inHours} h ago';
  return formatDate(time);
}

String plural(int count, String singular, [String? pluralForm]) =>
    '$count ${count == 1 ? singular : (pluralForm ?? '${singular}s')}';

// Default bindings from UI callbacks to the Rust bridge. Screens accept these
// as constructor parameters so widget tests can substitute fakes.

import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/rust/inventory/updates.dart';
import 'package:steward/src/rust/operations/model.dart';

typedef LoadInventory = Future<InventorySnapshot> Function();
typedef LoadUpdates = Future<UpdateSnapshot> Function();
typedef LoadHistory = Future<OperationHistorySnapshot> Function();
typedef LoadOperationPreview = Future<OperationPreview> Function(
  String installationId,
  OperationType type,
);
typedef OperationCommand = Future<OperationCommandResult> Function(
  String operationId,
);
typedef LoadOperation = Future<OperationPreview> Function(String operationId);
typedef LoadUpdateAllPreview = Future<UpdateAllPreview> Function();
typedef LoadUpdateAll = Future<UpdateAllPreview> Function(String operationId);
typedef UpdateAllCommand = Future<UpdateAllCommandResult> Function(
  String operationId,
);
typedef ReloadCallback = Future<void> Function();

/// Looks up a resolved icon path for an installation, if one is known.
typedef IconLookup = String? Function(String installationId);

Future<OperationPreview> defaultLoadOperationPreview(
  String installationId,
  OperationType operationType,
) => previewOperation(
  installationId: installationId,
  operationType: operationType,
);

Future<OperationCommandResult> defaultDiscardOperationPreview(
  String operationId,
) => cancelOperation(operationId: operationId);

Future<OperationCommandResult> defaultConfirmOperation(String operationId) =>
    confirmOperation(operationId: operationId);

Future<OperationPreview> defaultExecuteOperation(String operationId) =>
    executeOperation(operationId: operationId);

Future<OperationPreview> defaultLoadOperationStatus(String operationId) =>
    operationStatus(operationId: operationId);

Future<OperationHistorySnapshot> defaultLoadOperationHistory() =>
    operationHistory();

Future<UpdateAllPreview> defaultLoadUpdateAllPreview() => previewUpdateAll();

Future<UpdateAllPreview> defaultLoadUpdateAllStatus(String operationId) =>
    updateAllStatus(operationId: operationId);

Future<UpdateAllCommandResult> defaultConfirmUpdateAll(String operationId) =>
    confirmUpdateAll(operationId: operationId);

Future<UpdateAllPreview> defaultExecuteUpdateAll(String operationId) =>
    executeUpdateAll(operationId: operationId);

Future<UpdateAllCommandResult> defaultCancelUpdateAll(String operationId) =>
    cancelUpdateAll(operationId: operationId);

Future<void> noopRefresh() async {}

String? noIcon(String installationId) => null;

/// Releases a reserved preview when its screen closes. Failures are ignored:
/// Steward also supersedes unconfirmed previews and reconciles them at start.
Future<void> releaseQuietly(
  Future<Object?> Function(String operationId) cancel,
  String operationId,
) async {
  try {
    await cancel(operationId);
  } catch (_) {}
}

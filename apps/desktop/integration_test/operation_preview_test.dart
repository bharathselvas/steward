import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/rust/operations/model.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('DNF uninstall preview reports real planned package changes', (
    tester,
  ) async {
    await RustLib.init();
    final inventory = await installedApplications();
    final targets = inventory.applications
        .where((application) => application.packageName == 'bleachbit')
        .toList();
    expect(targets, isNotEmpty, reason: 'BleachBit is installed on this host');

    final target = targets.first;
    final preview = await previewOperation(
      installationId: target.installationId,
      operationType: OperationType.uninstall,
    );

    expect(preview.target.installation.value, target.installationId);
    expect(preview.previewStatus, PreviewStatus.incomplete);
    expect(preview.state, OperationState.awaitingConfirmation);
    expect(preview.previewText, contains('Operation aborted by the user.'));
    expect(
      preview.affectedPackages.any(
        (package) =>
            package.packageName == target.packageName && package.isTarget,
      ),
      isTrue,
    );
    expect(
      preview.affectedPackages.any(
        (package) => package.packageName == 'python3-chardet',
      ),
      isTrue,
    );
    expect(preview.diskSpaceImpact?.installedDeltaBytes, -27 * 1024 * 1024);
    debugPrint('READ-ONLY DNF PREVIEW:\n${preview.previewText}');
  });
}

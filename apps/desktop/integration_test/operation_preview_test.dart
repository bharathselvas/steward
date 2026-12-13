import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/rust/operations/model.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('RPM uninstall requires a safe exact PackageKit plan', (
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
    expect(
      preview.authorizationRequirement,
      AuthorizationRequirement.polkitRequired,
    );
    expect(preview.affectedPackages, isNotEmpty);
    expect(
      preview.affectedPackages.any(
        (package) =>
            package.isTarget && package.packageName == target.packageName,
      ),
      isTrue,
    );
    expect(preview.previewText, isNull);
    expect(preview.diskSpaceImpact, isNull);
    if (preview.previewStatus == PreviewStatus.complete) {
      expect(preview.state, OperationState.awaitingConfirmation);
      expect(preview.confirmationStatus, ConfirmationStatus.pending);
      // Unused dependencies may be removed along with the application, but a
      // plan never installs or updates anything.
      expect(
        preview.affectedPackages,
        everyElement(
          predicate<AffectedPackage>(
            (package) => package.change == PackageChangeKind.remove,
          ),
        ),
      );
    } else {
      expect(preview.previewStatus, PreviewStatus.unsupported);
      expect(preview.state, OperationState.failed);
      expect(
        preview.error?.code,
        OperationErrorCode.dependencyResolutionFailed,
      );
    }
  });
}

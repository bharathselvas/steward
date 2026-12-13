import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/main.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/rust/inventory/model.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('shows inventory returned by the live Rust backends', (
    tester,
  ) async {
    await RustLib.init();
    final inventory = await installedApplications();

    expect(inventory.sources, hasLength(5));
    expect(inventory.applications, isNotEmpty);
    expect(
      inventory.applications
          .map((application) => application.installationId)
          .toSet(),
      hasLength(inventory.applications.length),
    );
    expect(
      inventory.applications.every(
        (application) =>
            !application.management.canUpdate &&
            // Only user-owned AppImages are marked removable at discovery.
            (!application.management.canUninstall ||
                application.source == InstallationSource.appImage),
      ),
      isTrue,
    );

    for (final source in inventory.sources) {
      debugPrint(
        'INVENTORY ${source.source.name}/${source.scope.name}: '
        '${source.state.name} (${source.applicationCount}) '
        '${source.message ?? ""}',
      );
    }
    for (final application in inventory.applications) {
      debugPrint(
        'APPLICATION ${application.source.name}/${application.scope.name}: '
        '${application.displayName} ${application.version ?? "(version unknown)"}',
      );
    }

    await tester.pumpWidget(
      MaterialApp(
        home: InstalledApplicationsScreen(loadInventory: () async => inventory),
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text('Installed applications'), findsOneWidget);
    expect(find.text(inventory.applications.first.displayName), findsWidgets);
    expect(find.textContaining('RPM / DNF'), findsWidgets);
  });
}

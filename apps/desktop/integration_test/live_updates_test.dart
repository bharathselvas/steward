import 'package:flutter_test/flutter_test.dart';
import 'package:integration_test/integration_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/main.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/rust/inventory/updates.dart';

void main() {
  IntegrationTestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('renders update data returned by Rust over FRB', (tester) async {
    await RustLib.init();
    final updateSnapshot = await checkForUpdates();

    expect(updateSnapshot.sources, hasLength(5));
    expect(
      updateSnapshot.sources.any(
        (source) =>
            source.source.name == 'appImage' &&
            source.status == UpdateCheckStatus.unsupported,
      ),
      isTrue,
    );

    await tester.pumpWidget(
      MaterialApp(home: UpdatesScreen(loadUpdates: () async => updateSnapshot)),
    );
    await tester.pumpAndSettle();

    expect(find.text('Updates'), findsOneWidget);
    expect(find.text('RPM / DNF · system'), findsOneWidget);
    expect(find.text('AppImage · scope unknown'), findsOneWidget);
    expect(
      find.textContaining('This screen does not install or change packages'),
      findsOneWidget,
    );
    final applications = find.byType(ListView);
    if (updateSnapshot.results.isNotEmpty) {
      final displayName = updateSnapshot.results.first.displayName;
      for (
        var attempt = 0;
        attempt < 10 && find.text(displayName).evaluate().isEmpty;
        attempt++
      ) {
        await tester.drag(applications, const Offset(0, -500));
        await tester.pumpAndSettle();
      }
      expect(find.text(displayName), findsWidgets);
    }
  });
}

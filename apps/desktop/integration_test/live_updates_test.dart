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
    expect(find.text('RPM / DNF · System'), findsOneWidget);
    expect(find.text('AppImage · Scope unknown'), findsOneWidget);
    // Update All is only offered when there is something to update.
    final hasUpdates = updateSnapshot.results.any(
      (result) => result.status == UpdateAvailability.available,
    );
    expect(
      find.text('Review Update All'),
      hasUpdates ? findsOneWidget : findsNothing,
    );
    if (updateSnapshot.results.isNotEmpty) {
      // Long "could not check" and "up to date" lists start collapsed, so
      // open them before looking for an application by name.
      for (final title in ['Could not check · ', 'Up to date · ']) {
        final section = find.textContaining(title);
        if (section.evaluate().isEmpty) continue;
        await tester.ensureVisible(section);
        await tester.pumpAndSettle();
        await tester.tap(section);
        await tester.pumpAndSettle();
      }
      final displayName = updateSnapshot.results.first.displayName;
      expect(find.text(displayName, skipOffstage: false), findsWidgets);
    }
  });
}

import 'dart:io';

import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/api.dart';
import 'package:steward/src/rust/frb_generated.dart';
import 'package:steward/src/ui/shell.dart';
import 'package:steward/src/ui/theme.dart';

export 'package:steward/src/ui/applications.dart' show ApplicationDetailsScreen;
export 'package:steward/src/ui/history.dart';
export 'package:steward/src/ui/operation_preview.dart'
    show OperationPreviewScreen;
export 'package:steward/src/ui/shell.dart' show InstalledApplicationsScreen;
export 'package:steward/src/ui/updates.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  await RustLib.init(externalLibrary: _bundledLibrary());
  runApp(const StewardApp());
}

/// The Rust library shipped next to the executable, if there is one. Without
/// this the bridge first looks relative to the current working directory, so a
/// file planted there could be loaded instead.
ExternalLibrary? _bundledLibrary() {
  final directory = File(Platform.resolvedExecutable).parent.path;
  final library = '$directory/lib/librust_lib_steward.so';
  return File(library).existsSync() ? ExternalLibrary.open(library) : null;
}

class StewardApp extends StatelessWidget {
  const StewardApp({super.key});

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Steward',
    debugShowCheckedModeBanner: false,
    theme: buildStewardTheme(Brightness.light),
    darkTheme: buildStewardTheme(Brightness.dark),
    home: const InstalledApplicationsScreen(
      loadInventory: installedApplications,
      recoverOperations: recoverInterruptedOperations,
    ),
  );
}

import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';

/// Brand colours taken from the Steward logo.
const stewardNavy = Color(0xFF26345C);
const stewardMint = Color(0xFF6ED6B3);

/// Spacing scale used across the app (4 pt grid).
abstract final class Space {
  static const double xs = 4;
  static const double sm = 8;
  static const double md = 12;
  static const double lg = 16;
  static const double xl = 24;
  static const double xxl = 32;
}

/// Maximum width of reading content on wide desktop windows.
const double contentMaxWidth = 960;

/// Semantic status colours that Material's scheme does not provide.
@immutable
class StatusColors extends ThemeExtension<StatusColors> {
  const StatusColors({
    required this.success,
    required this.successContainer,
    required this.onSuccessContainer,
    required this.warning,
    required this.warningContainer,
    required this.onWarningContainer,
  });

  final Color success;
  final Color successContainer;
  final Color onSuccessContainer;
  final Color warning;
  final Color warningContainer;
  final Color onWarningContainer;

  static const light = StatusColors(
    success: Color(0xFF1B7F5A),
    successContainer: Color(0xFFD3F5E6),
    onSuccessContainer: Color(0xFF07402C),
    warning: Color(0xFF9A6200),
    warningContainer: Color(0xFFFFE8C2),
    onWarningContainer: Color(0xFF4A2E00),
  );

  static const dark = StatusColors(
    success: Color(0xFF6ED6B3),
    successContainer: Color(0xFF0F4D38),
    onSuccessContainer: Color(0xFFC9F7E5),
    warning: Color(0xFFFFC266),
    warningContainer: Color(0xFF5A3B00),
    onWarningContainer: Color(0xFFFFE3B8),
  );

  @override
  StatusColors copyWith({
    Color? success,
    Color? successContainer,
    Color? onSuccessContainer,
    Color? warning,
    Color? warningContainer,
    Color? onWarningContainer,
  }) => StatusColors(
    success: success ?? this.success,
    successContainer: successContainer ?? this.successContainer,
    onSuccessContainer: onSuccessContainer ?? this.onSuccessContainer,
    warning: warning ?? this.warning,
    warningContainer: warningContainer ?? this.warningContainer,
    onWarningContainer: onWarningContainer ?? this.onWarningContainer,
  );

  @override
  StatusColors lerp(StatusColors? other, double t) {
    if (other == null) return this;
    return StatusColors(
      success: Color.lerp(success, other.success, t)!,
      successContainer: Color.lerp(
        successContainer,
        other.successContainer,
        t,
      )!,
      onSuccessContainer: Color.lerp(
        onSuccessContainer,
        other.onSuccessContainer,
        t,
      )!,
      warning: Color.lerp(warning, other.warning, t)!,
      warningContainer: Color.lerp(
        warningContainer,
        other.warningContainer,
        t,
      )!,
      onWarningContainer: Color.lerp(
        onWarningContainer,
        other.onWarningContainer,
        t,
      )!,
    );
  }
}

extension StatusColorsContext on BuildContext {
  StatusColors get statusColors =>
      Theme.of(this).extension<StatusColors>() ?? StatusColors.light;
}

ThemeData buildStewardTheme(Brightness brightness) {
  final isDark = brightness == Brightness.dark;
  final scheme = ColorScheme.fromSeed(
    seedColor: stewardNavy,
    brightness: brightness,
    tertiary: isDark ? stewardMint : const Color(0xFF1B7F5A),
  );
  final radius = BorderRadius.circular(14);
  return ThemeData(
    useMaterial3: true,
    colorScheme: scheme,
    brightness: brightness,
    visualDensity: VisualDensity.standard,
    scaffoldBackgroundColor: isDark
        ? scheme.surface
        : scheme.surfaceContainerLowest,
    extensions: [isDark ? StatusColors.dark : StatusColors.light],
    appBarTheme: AppBarTheme(
      backgroundColor: Colors.transparent,
      surfaceTintColor: Colors.transparent,
      scrolledUnderElevation: 0,
      centerTitle: false,
      titleTextStyle: TextStyle(
        fontSize: 22,
        fontWeight: FontWeight.w600,
        color: scheme.onSurface,
      ),
    ),
    cardTheme: CardThemeData(
      elevation: 0,
      margin: EdgeInsets.zero,
      color: isDark ? scheme.surfaceContainer : scheme.surface,
      shape: RoundedRectangleBorder(
        borderRadius: radius,
        side: BorderSide(color: scheme.outlineVariant.withValues(alpha: 0.7)),
      ),
      clipBehavior: Clip.antiAlias,
    ),
    listTileTheme: ListTileThemeData(
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
    ),
    inputDecorationTheme: InputDecorationTheme(
      filled: true,
      fillColor: isDark ? scheme.surfaceContainerHigh : scheme.surface,
      border: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: scheme.outlineVariant),
      ),
      enabledBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: scheme.outlineVariant),
      ),
      focusedBorder: OutlineInputBorder(
        borderRadius: BorderRadius.circular(12),
        borderSide: BorderSide(color: scheme.primary, width: 2),
      ),
      contentPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 14),
    ),
    chipTheme: ChipThemeData(
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
      side: BorderSide(color: scheme.outlineVariant),
    ),
    filledButtonTheme: FilledButtonThemeData(
      style: FilledButton.styleFrom(
        minimumSize: const Size(0, 44),
        padding: const EdgeInsets.symmetric(horizontal: 20),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
      ),
    ),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        minimumSize: const Size(0, 44),
        padding: const EdgeInsets.symmetric(horizontal: 20),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
      ),
    ),
    textButtonTheme: TextButtonThemeData(
      style: TextButton.styleFrom(
        minimumSize: const Size(0, 40),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(10)),
      ),
    ),
    dialogTheme: DialogThemeData(
      shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(20)),
    ),
    snackBarTheme: const SnackBarThemeData(behavior: SnackBarBehavior.floating),
    navigationRailTheme: NavigationRailThemeData(
      backgroundColor: isDark ? scheme.surfaceContainerLow : scheme.surface,
      indicatorColor: scheme.secondaryContainer,
    ),
    dividerTheme: DividerThemeData(
      color: scheme.outlineVariant.withValues(alpha: 0.6),
      space: 1,
    ),
    tooltipTheme: const TooltipThemeData(
      waitDuration: Duration(milliseconds: 400),
    ),
  );
}

/// Visual identity of an installation source.
class SourceStyle {
  const SourceStyle(this.label, this.shortLabel, this.icon, this.color);

  final String label;
  final String shortLabel;
  final IconData icon;
  final Color color;

  static SourceStyle of(InstallationSource source) => switch (source) {
    InstallationSource.rpm => const SourceStyle(
      'RPM / DNF',
      'RPM',
      Icons.inventory_2_outlined,
      Color(0xFF3C6EB4),
    ),
    InstallationSource.flatpak => const SourceStyle(
      'Flatpak',
      'Flatpak',
      Icons.layers_outlined,
      Color(0xFF4A86CF),
    ),
    InstallationSource.snap => const SourceStyle(
      'Snap',
      'Snap',
      Icons.bolt_outlined,
      Color(0xFFD9622B),
    ),
    InstallationSource.appImage => const SourceStyle(
      'AppImage',
      'AppImage',
      Icons.description_outlined,
      Color(0xFF8A5CC2),
    ),
  };
}

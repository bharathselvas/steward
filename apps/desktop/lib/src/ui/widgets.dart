// Small reusable building blocks for Steward's screens.

import 'dart:io';

import 'package:flutter_svg/flutter_svg.dart';
import 'package:material_ui/material_ui.dart';
import 'package:steward/src/rust/inventory/model.dart';
import 'package:steward/src/ui/theme.dart';

/// Centres page content and limits its width on wide windows.
class ContentFrame extends StatelessWidget {
  const ContentFrame({
    super.key,
    required this.child,
    this.maxWidth = contentMaxWidth,
  });

  final Widget child;
  final double maxWidth;

  @override
  Widget build(BuildContext context) => Align(
    alignment: Alignment.topCenter,
    child: ConstrainedBox(
      constraints: BoxConstraints(maxWidth: maxWidth),
      child: child,
    ),
  );
}

/// The application's real icon when Steward found one, otherwise a tinted
/// tile with the first letter of its name.
class AppIcon extends StatelessWidget {
  const AppIcon({
    super.key,
    required this.name,
    this.iconPath,
    this.source,
    this.size = 40,
  });

  final String name;
  final String? iconPath;
  final InstallationSource? source;
  final double size;

  @override
  Widget build(BuildContext context) {
    final path = iconPath;
    final fallback = _LetterIcon(name: name, source: source, size: size);
    if (path == null || path.isEmpty) return fallback;
    final file = File(path);
    final image = path.toLowerCase().endsWith('.svg')
        ? SvgPicture.file(
            file,
            width: size,
            height: size,
            fit: BoxFit.contain,
            errorBuilder: (context, error, stackTrace) => fallback,
          )
        : Image.file(
            file,
            width: size,
            height: size,
            fit: BoxFit.contain,
            filterQuality: FilterQuality.medium,
            cacheWidth: (size * 2).round(),
            errorBuilder: (context, error, stackTrace) => fallback,
          );
    return SizedBox.square(
      dimension: size,
      child: ExcludeSemantics(child: image),
    );
  }
}

class _LetterIcon extends StatelessWidget {
  const _LetterIcon({
    required this.name,
    required this.source,
    required this.size,
  });

  final String name;
  final InstallationSource? source;
  final double size;

  @override
  Widget build(BuildContext context) {
    final color = source == null
        ? Theme.of(context).colorScheme.primary
        : SourceStyle.of(source!).color;
    final letter = name.trim().isEmpty ? '?' : name.trim()[0].toUpperCase();
    return Container(
      width: size,
      height: size,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        color: color.withValues(alpha: 0.16),
        borderRadius: BorderRadius.circular(size * 0.26),
      ),
      child: Text(
        letter,
        style: TextStyle(
          color: color,
          fontWeight: FontWeight.w700,
          fontSize: size * 0.45,
        ),
      ),
    );
  }
}

/// A compact coloured label naming an installation source.
class SourceBadge extends StatelessWidget {
  const SourceBadge({super.key, required this.source, this.detail});

  final InstallationSource source;

  /// Optional suffix such as the installation scope.
  final String? detail;

  @override
  Widget build(BuildContext context) {
    final style = SourceStyle.of(source);
    final text = detail == null
        ? style.shortLabel
        : '${style.shortLabel} · $detail';
    return Tooltip(
      message: style.label,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
        decoration: BoxDecoration(
          color: style.color.withValues(alpha: 0.12),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Icon(style.icon, size: 14, color: style.color),
            const SizedBox(width: 4),
            Text(
              text,
              style: Theme.of(context).textTheme.labelMedium
                  ?.copyWith(color: style.color, fontWeight: FontWeight.w600),
            ),
          ],
        ),
      ),
    );
  }
}

enum Tone { neutral, info, success, warning, error }

({Color background, Color foreground}) toneColors(
  BuildContext context,
  Tone tone,
) {
  final scheme = Theme.of(context).colorScheme;
  final status = context.statusColors;
  return switch (tone) {
    Tone.neutral => (
      background: scheme.surfaceContainerHighest,
      foreground: scheme.onSurfaceVariant,
    ),
    Tone.info => (
      background: scheme.primaryContainer,
      foreground: scheme.onPrimaryContainer,
    ),
    Tone.success => (
      background: status.successContainer,
      foreground: status.onSuccessContainer,
    ),
    Tone.warning => (
      background: status.warningContainer,
      foreground: status.onWarningContainer,
    ),
    Tone.error => (
      background: scheme.errorContainer,
      foreground: scheme.onErrorContainer,
    ),
  };
}

IconData toneIcon(Tone tone) => switch (tone) {
  Tone.neutral => Icons.info_outline,
  Tone.info => Icons.info_outline,
  Tone.success => Icons.check_circle_outline,
  Tone.warning => Icons.warning_amber_rounded,
  Tone.error => Icons.error_outline,
};

/// A rounded status label, for example "Succeeded" or "Failed".
class StatusPill extends StatelessWidget {
  const StatusPill({
    super.key,
    required this.label,
    required this.tone,
    this.icon,
  });

  final String label;
  final Tone tone;
  final IconData? icon;

  @override
  Widget build(BuildContext context) {
    final colors = toneColors(context, tone);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: colors.background,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (icon != null) ...[
            Icon(icon, size: 14, color: colors.foreground),
            const SizedBox(width: 4),
          ],
          Text(
            label,
            style: Theme.of(context).textTheme.labelMedium?.copyWith(
              color: colors.foreground,
              fontWeight: FontWeight.w600,
            ),
          ),
        ],
      ),
    );
  }
}

/// A full-width message box for important information on a page.
class NoticeBanner extends StatelessWidget {
  const NoticeBanner({
    super.key,
    required this.tone,
    required this.title,
    this.message,
    this.children = const [],
    this.action,
    this.icon,
  });

  final Tone tone;
  final String title;
  final String? message;
  final List<Widget> children;
  final Widget? action;
  final IconData? icon;

  @override
  Widget build(BuildContext context) {
    final colors = toneColors(context, tone);
    final textTheme = Theme.of(context).textTheme;
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(Space.lg),
      decoration: BoxDecoration(
        color: colors.background,
        borderRadius: BorderRadius.circular(14),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon ?? toneIcon(tone), color: colors.foreground),
          const SizedBox(width: Space.md),
          Expanded(
            child: DefaultTextStyle.merge(
              style: TextStyle(color: colors.foreground),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    style: textTheme.titleSmall?.copyWith(
                      color: colors.foreground,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  if (message != null) ...[
                    const SizedBox(height: Space.xs),
                    SelectableText(
                      message!,
                      style: textTheme.bodyMedium?.copyWith(
                        color: colors.foreground,
                      ),
                    ),
                  ],
                  ...children,
                ],
              ),
            ),
          ),
          if (action != null) ...[const SizedBox(width: Space.md), action!],
        ],
      ),
    );
  }
}

/// A section heading with an optional trailing widget.
class SectionTitle extends StatelessWidget {
  const SectionTitle(this.title, {super.key, this.trailing, this.subtitle});

  final String title;
  final String? subtitle;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    final textTheme = Theme.of(context).textTheme;
    return Padding(
      padding: const EdgeInsets.only(top: Space.lg, bottom: Space.sm),
      child: Row(
        children: [
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  title,
                  style: textTheme.titleMedium?.copyWith(
                    fontWeight: FontWeight.w600,
                  ),
                ),
                if (subtitle != null)
                  Text(
                    subtitle!,
                    style: textTheme.bodySmall?.copyWith(
                      color: Theme.of(context).colorScheme.onSurfaceVariant,
                    ),
                  ),
              ],
            ),
          ),
          ?trailing,
        ],
      ),
    );
  }
}

/// Centered illustration-style message for empty or error pages.
class MessageState extends StatelessWidget {
  const MessageState({
    super.key,
    required this.icon,
    required this.title,
    this.message,
    this.action,
    this.tone = Tone.neutral,
  });

  final IconData icon;
  final String title;
  final String? message;
  final Widget? action;
  final Tone tone;

  @override
  Widget build(BuildContext context) {
    final colors = toneColors(context, tone);
    final textTheme = Theme.of(context).textTheme;
    return Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(Space.xxl),
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 480),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Container(
                width: 72,
                height: 72,
                decoration: BoxDecoration(
                  color: colors.background,
                  shape: BoxShape.circle,
                ),
                child: Icon(icon, size: 36, color: colors.foreground),
              ),
              const SizedBox(height: Space.lg),
              Text(
                title,
                textAlign: TextAlign.center,
                style: textTheme.titleLarge?.copyWith(
                  fontWeight: FontWeight.w600,
                ),
              ),
              if (message != null) ...[
                const SizedBox(height: Space.sm),
                SelectableText(
                  message!,
                  textAlign: TextAlign.center,
                  style: textTheme.bodyMedium?.copyWith(
                    color: Theme.of(context).colorScheme.onSurfaceVariant,
                  ),
                ),
              ],
              if (action != null) ...[
                const SizedBox(height: Space.xl),
                action!,
              ],
            ],
          ),
        ),
      ),
    );
  }
}

/// Error page with a retry button.
class ErrorState extends StatelessWidget {
  const ErrorState({
    super.key,
    required this.title,
    required this.message,
    required this.onRetry,
  });

  final String title;
  final String message;
  final Future<void> Function() onRetry;

  @override
  Widget build(BuildContext context) => MessageState(
    icon: Icons.error_outline,
    tone: Tone.error,
    title: title,
    message: message,
    action: FilledButton.icon(
      onPressed: onRetry,
      icon: const Icon(Icons.refresh),
      label: const Text('Retry'),
    ),
  );
}

/// Loading indicator with an explanation of what is happening.
class LoadingState extends StatelessWidget {
  const LoadingState({super.key, required this.message});

  final String message;

  @override
  Widget build(BuildContext context) => Center(
    child: Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        const CircularProgressIndicator(),
        const SizedBox(height: Space.lg),
        Text(
          message,
          style: Theme.of(context).textTheme.bodyMedium
              ?.copyWith(color: Theme.of(context).colorScheme.onSurfaceVariant),
        ),
      ],
    ),
  );
}

/// A labelled value inside an [InfoCard]. Values can be selected and copied.
class InfoRow extends StatelessWidget {
  const InfoRow(this.label, this.value, {super.key, this.trailing});

  final String label;
  final String value;
  final Widget? trailing;

  @override
  Widget build(BuildContext context) {
    final textTheme = Theme.of(context).textTheme;
    final muted = Theme.of(context).colorScheme.onSurfaceVariant;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: Space.lg, vertical: 10),
      child: LayoutBuilder(
        builder: (context, constraints) {
          final labelWidget = Text(
            label,
            style: textTheme.bodyMedium?.copyWith(color: muted),
          );
          final valueWidget = SelectableText(
            value,
            style: textTheme.bodyMedium,
          );
          if (constraints.maxWidth < 420) {
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [labelWidget, const SizedBox(height: 2), valueWidget],
            );
          }
          return Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              SizedBox(width: 190, child: labelWidget),
              Expanded(child: valueWidget),
              ?trailing,
            ],
          );
        },
      ),
    );
  }
}

/// A titled card holding [InfoRow]s separated by dividers.
class InfoCard extends StatelessWidget {
  const InfoCard({super.key, this.title, required this.children});

  final String? title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) => Card(
    child: Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (title != null)
          Padding(
            padding: const EdgeInsets.fromLTRB(
              Space.lg,
              Space.lg,
              Space.lg,
              Space.xs,
            ),
            child: Text(
              title!,
              style: Theme.of(context).textTheme.titleSmall
                  ?.copyWith(fontWeight: FontWeight.w600),
            ),
          ),
        for (var index = 0; index < children.length; index++) ...[
          if (index > 0) const Divider(indent: Space.lg, endIndent: Space.lg),
          children[index],
        ],
        const SizedBox(height: Space.xs),
      ],
    ),
  );
}

/// The Steward logo.
class StewardLogo extends StatelessWidget {
  const StewardLogo({super.key, this.size = 32});

  final double size;

  @override
  Widget build(BuildContext context) => SvgPicture.asset(
    'assets/steward.svg',
    width: size,
    height: size,
    semanticsLabel: 'Steward',
  );
}

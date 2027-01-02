import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import 'rust/api/editor.dart';
import 'rust/api/source.dart';

/// Small equirectangular crop with the current rectilinear footprint drawn on top.
class MinimapView extends StatelessWidget {
  const MinimapView({
    super.key,
    required this.image,
    required this.summary,
    required this.footprint,
    this.onSeek,
  });

  final ui.Image image;
  final SourceSummary summary;
  final List<FootprintPoint> footprint;

  /// Receives a position normalised to [0, 1] inside the source crop.
  final ValueChanged<Offset>? onSeek;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return LayoutBuilder(
      builder: (context, constraints) {
        final aspect = summary.cropH > 0 ? summary.cropW / summary.cropH : 2.0;
        var width = constraints.maxWidth;
        var height = width / aspect;
        const maxHeight = 190.0;
        if (height > maxHeight) {
          height = maxHeight;
          width = height * aspect;
        }
        final size = Size(width, height);
        final onSeek = this.onSeek;
        Widget map = ClipRRect(
          borderRadius: BorderRadius.circular(14),
          child: Container(
            width: width,
            height: height,
            decoration: BoxDecoration(
              color: Colors.black,
              border: Border.all(
                color: scheme.outlineVariant.withValues(alpha: 0.35),
              ),
            ),
            child: CustomPaint(
              size: size,
              painter: _MinimapPainter(
                image: image,
                summary: summary,
                footprint: footprint,
                accent: scheme.primary,
              ),
            ),
          ),
        );
        if (onSeek != null) {
          map = GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapUp: (details) => _seek(onSeek, details.localPosition, size),
            // Direction-specific drag recognizers use the same touch slop as
            // the enclosing scrollable. A pan recognizer waits for a larger
            // 2x slop and can therefore lose a vertical drag to the panel
            // ListView, leaving only taps effective on the minimap.
            onVerticalDragStart: (details) =>
                _seek(onSeek, details.localPosition, size),
            onVerticalDragUpdate: (details) =>
                _seek(onSeek, details.localPosition, size),
            onHorizontalDragStart: (details) =>
                _seek(onSeek, details.localPosition, size),
            onHorizontalDragUpdate: (details) =>
                _seek(onSeek, details.localPosition, size),
            child: map,
          );
        }
        return Align(alignment: Alignment.center, child: map);
      },
    );
  }

  void _seek(ValueChanged<Offset> onSeek, Offset position, Size size) {
    if (size.width <= 0 || size.height <= 0) return;
    onSeek(
      Offset(
        (position.dx / size.width).clamp(0.0, 1.0).toDouble(),
        (position.dy / size.height).clamp(0.0, 1.0).toDouble(),
      ),
    );
  }
}

class _MinimapPainter extends CustomPainter {
  _MinimapPainter({
    required this.image,
    required this.summary,
    required this.footprint,
    required this.accent,
  });

  final ui.Image image;
  final SourceSummary summary;
  final List<FootprintPoint> footprint;
  final Color accent;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final sourceRect = ui.Rect.fromLTWH(
      0,
      0,
      image.width.toDouble(),
      image.height.toDouble(),
    );
    final destination = Offset.zero & size;
    canvas.drawImageRect(
      image,
      sourceRect,
      destination,
      ui.Paint()..filterQuality = ui.FilterQuality.medium,
    );

    if (footprint.length < 3 || summary.cropW <= 0 || summary.cropH <= 0) {
      return;
    }
    final scaleX = size.width / summary.cropW;
    final scaleY = size.height / summary.cropH;
    final path = _buildPath(footprint, scaleX, scaleY);
    final fillPaint = ui.Paint()
      ..style = ui.PaintingStyle.fill
      ..color = accent.withValues(alpha: 0.16);
    final strokePaint = ui.Paint()
      ..style = ui.PaintingStyle.stroke
      ..strokeWidth = 2.0
      ..strokeJoin = ui.StrokeJoin.round
      ..color = accent;
    canvas.save();
    canvas.clipRect(destination);
    for (final shift in [-summary.cropW, 0.0, summary.cropW]) {
      final shifted = path.shift(Offset(shift * scaleX, 0));
      canvas.drawPath(shifted, fillPaint);
      canvas.drawPath(shifted, strokePaint);
    }
    canvas.restore();
  }

  Path _buildPath(List<FootprintPoint> points, double scaleX, double scaleY) {
    final path = ui.Path();
    final first = points.first;
    var previousX = first.x;
    path.moveTo(first.x * scaleX, first.y * scaleY);
    for (var index = 1; index < points.length; index++) {
      var x = points[index].x;
      while (x - previousX > summary.cropW / 2) {
        x -= summary.cropW;
      }
      while (previousX - x > summary.cropW / 2) {
        x += summary.cropW;
      }
      previousX = x;
      path.lineTo(x * scaleX, points[index].y * scaleY);
    }
    path.close();
    return path;
  }

  @override
  bool shouldRepaint(covariant _MinimapPainter oldDelegate) {
    return oldDelegate.image != image ||
        oldDelegate.summary != summary ||
        oldDelegate.footprint != footprint ||
        oldDelegate.accent != accent;
  }
}

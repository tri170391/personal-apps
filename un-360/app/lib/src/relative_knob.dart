import 'dart:math' as math;

import 'package:material_ui/material_ui.dart';

/// A compact relative rotary control.
///
/// Dragging horizontally or vertically changes the value relative to the
/// value at drag start; tapping never jumps to an absolute position. Drags
/// use vertical/horizontal recognizers (not pan) so they also work inside
/// the editor's scrollable control panel.
class RelativeKnob extends StatefulWidget {
  const RelativeKnob({
    super.key,
    required this.value,
    required this.minimum,
    required this.maximum,
    this.onChanged,
    this.size = 56,
    this.centerText,
    this.stickyZero = false,
    this.semanticLabel,
    this.semanticValue,
  });

  final double value;
  final double minimum;
  final double maximum;
  final ValueChanged<double>? onChanged;
  final double size;

  /// Optional compact readout drawn inside the knob.
  final String? centerText;

  /// Snaps values within 2% of the range to zero and resists leaving zero.
  final bool stickyZero;
  final String? semanticLabel;
  final String? semanticValue;

  @override
  State<RelativeKnob> createState() => _RelativeKnobState();
}

class _RelativeKnobState extends State<RelativeKnob> {
  static const double _dragTravel = 200.0;

  Offset? _dragStart;
  double _dragStartValue = 0;
  bool _dragging = false;

  bool get _enabled =>
      widget.onChanged != null &&
      widget.minimum.isFinite &&
      widget.maximum.isFinite &&
      widget.maximum > widget.minimum;

  double get _fraction {
    final range = widget.maximum - widget.minimum;
    if (!range.isFinite || range <= 0 || !widget.value.isFinite) {
      return 0.5;
    }
    return ((widget.value - widget.minimum) / range)
        .clamp(0.0, 1.0)
        .toDouble();
  }

  void _startDrag(DragStartDetails details) {
    if (!_enabled) return;
    _dragStart = details.localPosition;
    _dragStartValue = widget.value;
    setState(() {
      _dragging = true;
    });
  }

  void _updateDrag(DragUpdateDetails details) {
    final start = _dragStart;
    if (!_enabled || start == null) return;
    final delta = details.localPosition - start;
    final travel = (delta.dx - delta.dy) / _dragTravel;
    final range = widget.maximum - widget.minimum;
    var next = _dragStartValue + travel * range;
    if (widget.stickyZero && next.abs() <= range * 0.02) {
      next = 0;
    }
    next = next.clamp(widget.minimum, widget.maximum).toDouble();
    if (next != widget.value) {
      widget.onChanged?.call(next);
    }
  }

  void _endDrag([DragEndDetails? _]) {
    if (!_dragging && _dragStart == null) return;
    setState(() {
      _dragging = false;
      _dragStart = null;
    });
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final centerText = widget.centerText;
    return Semantics(
      slider: true,
      enabled: _enabled,
      label: widget.semanticLabel,
      value: widget.semanticValue,
      child: MouseRegion(
        cursor: _enabled ? SystemMouseCursors.grab : SystemMouseCursors.basic,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          excludeFromSemantics: true,
          onVerticalDragStart: _enabled ? _startDrag : null,
          onVerticalDragUpdate: _enabled ? _updateDrag : null,
          onVerticalDragEnd: _enabled ? _endDrag : null,
          onVerticalDragCancel: _enabled ? _endDrag : null,
          onHorizontalDragStart: _enabled ? _startDrag : null,
          onHorizontalDragUpdate: _enabled ? _updateDrag : null,
          onHorizontalDragEnd: _enabled ? _endDrag : null,
          onHorizontalDragCancel: _enabled ? _endDrag : null,
          child: AnimatedScale(
            scale: _dragging ? 1.06 : 1.0,
            duration: const Duration(milliseconds: 90),
            child: Stack(
              alignment: Alignment.center,
              children: [
                CustomPaint(
                  size: Size.square(widget.size),
                  painter: _KnobPainter(
                    fraction: _fraction,
                    trackColor: scheme.outlineVariant.withValues(alpha: 0.55),
                    progressColor: _enabled ? scheme.primary : scheme.outline,
                    pointerColor: _enabled ? scheme.primary : scheme.outline,
                    coreColor: scheme.surfaceContainerHighest,
                    borderColor: scheme.outlineVariant.withValues(alpha: 0.8),
                  ),
                ),
                if (centerText != null && centerText.isNotEmpty)
                  ExcludeSemantics(
                    child: SizedBox(
                      width: widget.size * 0.56,
                      child: FittedBox(
                        fit: BoxFit.scaleDown,
                        child: Text(
                          centerText,
                          maxLines: 1,
                          style: TextStyle(
                            color: _enabled
                                ? scheme.onSurface
                                : scheme.onSurfaceVariant,
                            fontSize: widget.size * 0.23,
                            fontWeight: FontWeight.w600,
                            height: 1.0,
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _KnobPainter extends CustomPainter {
  const _KnobPainter({
    required this.fraction,
    required this.trackColor,
    required this.progressColor,
    required this.pointerColor,
    required this.coreColor,
    required this.borderColor,
  });

  final double fraction;
  final Color trackColor;
  final Color progressColor;
  final Color pointerColor;
  final Color coreColor;
  final Color borderColor;

  @override
  void paint(Canvas canvas, Size size) {
    final center = size.center(Offset.zero);
    final radius = math.min(size.width, size.height) / 2 - 2;
    const startAngle = math.pi * 0.75;
    const sweep = math.pi * 1.5;
    final arcRect = Rect.fromCircle(center: center, radius: radius);
    final trackPaint = Paint()
      ..color = trackColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = 4
      ..strokeCap = StrokeCap.round;
    canvas.drawArc(arcRect, startAngle, sweep, false, trackPaint);
    if (fraction > 0) {
      final progressPaint = Paint()
        ..color = progressColor
        ..style = PaintingStyle.stroke
        ..strokeWidth = 4
        ..strokeCap = StrokeCap.round;
      canvas.drawArc(arcRect, startAngle, sweep * fraction, false, progressPaint);
    }
    final coreRadius = radius * 0.62;
    canvas.drawCircle(center, coreRadius, Paint()..color = coreColor);
    final borderPaint = Paint()
      ..color = borderColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.2;
    canvas.drawCircle(center, coreRadius, borderPaint);
    final angle = startAngle + sweep * fraction;
    final direction = Offset(math.cos(angle), math.sin(angle));
    final pointerPaint = Paint()
      ..color = pointerColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2.4
      ..strokeCap = StrokeCap.round;
    canvas.drawLine(
      center + direction * coreRadius * 1.16,
      center + direction * radius * 0.94,
      pointerPaint,
    );
  }

  @override
  bool shouldRepaint(covariant _KnobPainter oldDelegate) {
    return fraction != oldDelegate.fraction ||
        trackColor != oldDelegate.trackColor ||
        progressColor != oldDelegate.progressColor ||
        pointerColor != oldDelegate.pointerColor ||
        coreColor != oldDelegate.coreColor ||
        borderColor != oldDelegate.borderColor;
  }
}

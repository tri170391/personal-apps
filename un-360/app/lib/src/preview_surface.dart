import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import 'rust/api/editor.dart';
import 'rust/api/source.dart';

/// Paints the equirectangular preview crop on the GPU from the editor state.
class PreviewPainter extends CustomPainter {
  PreviewPainter({
    required this.image,
    required this.shader,
    required this.state,
    required this.summary,
    required this.cylindrical,
  });

  final ui.Image image;
  final ui.FragmentShader shader;
  final EditorState state;
  final SourceSummary summary;
  final bool cylindrical;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    shader.setFloat(0, size.width);
    shader.setFloat(1, size.height);
    shader.setFloat(2, state.quatX);
    shader.setFloat(3, state.quatY);
    shader.setFloat(4, state.quatZ);
    shader.setFloat(5, state.quatW);
    final hfovRadians = state.hfovDeg * math.pi / 180.0;
    shader.setFloat(
      6,
      cylindrical ? hfovRadians : math.tan(hfovRadians / 2.0),
    );
    shader.setFloat(7, summary.fullW);
    shader.setFloat(8, summary.fullH);
    shader.setFloat(9, summary.cropW);
    shader.setFloat(10, summary.cropH);
    shader.setFloat(11, summary.left);
    shader.setFloat(12, summary.top);
    shader.setFloat(13, summary.wrapsLongitude ? 1.0 : 0.0);
    shader.setFloat(14, cylindrical ? 1.0 : 0.0);
    shader.setImageSampler(0, image, filterQuality: ui.FilterQuality.low);
    final paint = ui.Paint()..shader = shader;
    canvas.drawRect(Offset.zero & size, paint);
  }

  @override
  bool shouldRepaint(covariant PreviewPainter oldDelegate) {
    return oldDelegate.image != image ||
        oldDelegate.shader != shader ||
        oldDelegate.state != state ||
        oldDelegate.summary != summary ||
        oldDelegate.cylindrical != cylindrical;
  }
}

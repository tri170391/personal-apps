import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:un360app/src/minimap.dart';
import 'package:un360app/src/rust/api/source.dart';

void main() {
  testWidgets('vertical minimap drag aims the view inside a scrollable panel',
      (tester) async {
    final image = (await tester.runAsync(
      () => createTestImage(width: 300, height: 150),
    ))!;
    addTearDown(image.dispose);

    const summary = SourceSummary(
      fullW: 300,
      fullH: 150,
      cropW: 300,
      cropH: 150,
      left: 0,
      top: 0,
      sourceW: 300,
      sourceH: 150,
      wrapsLongitude: true,
      exifOrientation: 1,
      horizonBarDeg: 0,
      isFullSphere: true,
      warnings: [],
    );
    final seeks = <Offset>[];
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ListView(
            children: [
              const SizedBox(height: 100),
              MinimapView(
                image: image,
                summary: summary,
                footprint: const [],
                onSeek: seeks.add,
              ),
              const SizedBox(height: 1000),
            ],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final minimap = find.byType(MinimapView);
    expect(minimap, findsOneWidget);
    final start = tester.getCenter(minimap);
    await tester.dragFrom(start, const Offset(0, 80));
    await tester.pumpAndSettle();
    expect(seeks, isNotEmpty);
    expect(seeks.last.dy, greaterThan(seeks.first.dy));
  });
}

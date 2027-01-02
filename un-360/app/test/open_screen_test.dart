import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:un360app/src/app.dart';

Future<void> _pumpWelcome(WidgetTester tester, Size size) async {
  tester.view.physicalSize = size;
  tester.view.devicePixelRatio = 1.0;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
  SharedPreferences.setMockInitialValues(<String, Object>{});
  final preferences = await SharedPreferences.getInstance();
  await tester.pumpWidget(Un360App(preferences: preferences));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('welcome screen fits a phone in portrait', (tester) async {
    await _pumpWelcome(tester, const Size(360, 800));
    expect(tester.takeException(), isNull);
    final icon = tester.widget<Image>(find.byType(Image));
    expect((icon.image as AssetImage).assetName, 'assets/un360_icon.png');
  });

  testWidgets('welcome screen fits a phone in landscape', (tester) async {
    await _pumpWelcome(tester, const Size(800, 360));
    expect(tester.takeException(), isNull);
    expect(find.byType(Image), findsOneWidget);
  });

  testWidgets('welcome background fills a tablet viewport', (tester) async {
    await _pumpWelcome(tester, const Size(1280, 800));
    expect(tester.takeException(), isNull);
    final background = find.byKey(const ValueKey('open-screen-background'));
    expect(background, findsOneWidget);
    expect(tester.getSize(background), const Size(1280, 800));
  });
}

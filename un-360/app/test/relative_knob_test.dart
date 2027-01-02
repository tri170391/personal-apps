import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:un360app/src/relative_knob.dart';

void main() {
  testWidgets('relative knob ignores taps and drags without scrolling the panel',
      (tester) async {
    final value = ValueNotifier<double>(0);
    addTearDown(value.dispose);
    final controller = ScrollController();
    addTearDown(controller.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ListView(
            controller: controller,
            children: [
              const SizedBox(height: 100),
              Center(
                child: ValueListenableBuilder<double>(
                  valueListenable: value,
                  builder: (context, current, _) => RelativeKnob(
                    value: current,
                    minimum: -180,
                    maximum: 180,
                    onChanged: (next) => value.value = next,
                    centerText: current.round().toString(),
                    semanticLabel: 'Test knob',
                    semanticValue: current.toStringAsFixed(1),
                  ),
                ),
              ),
              const SizedBox(height: 1000),
            ],
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final knob = find.byType(RelativeKnob);
    expect(find.text('0'), findsOneWidget);
    await tester.tap(knob);
    await tester.pumpAndSettle();
    expect(value.value, 0);
    final start = tester.getCenter(knob);
    await tester.dragFrom(start, const Offset(0, 80));
    await tester.pumpAndSettle();
    expect(value.value, isNot(0));
    expect(controller.offset, 0);
  });
}

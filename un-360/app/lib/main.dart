import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'src/app.dart';
import 'src/rust/frb_generated.dart';
import 'src/temp_cleanup.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // Draw the app background under both system bars. Flutter targets Android
  // 15+ by default and already uses edge-to-edge there; making it explicit
  // keeps every route full-bleed and consistent on all supported versions.
  SystemChrome.setEnabledSystemUIMode(SystemUiMode.edgeToEdge);
  SystemChrome.setSystemUIOverlayStyle(
    const SystemUiOverlayStyle(
      statusBarColor: Colors.transparent,
      statusBarIconBrightness: Brightness.light,
      systemNavigationBarColor: Colors.transparent,
      systemNavigationBarIconBrightness: Brightness.light,
    ),
  );
  await RustLib.init();
  final preferences = await SharedPreferences.getInstance();
  try {
    await sweepUn360TempFiles(await getTemporaryDirectory());
  } catch (_) {
    // Cache cleanup must never prevent the app from opening.
  }
  runApp(Un360App(preferences: preferences));
}

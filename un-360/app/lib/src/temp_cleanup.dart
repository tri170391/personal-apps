import 'dart:io';

/// Delete Un-360 cache files that cannot belong to the current operation.
///
/// Sharing is file-save only and only one export runs at a time, so any
/// matching temp/scratch file in the app cache is left over from an earlier
/// run or a killed process. This is called before a new export and at app
/// startup.
Future<void> sweepUn360TempFiles(Directory directory) async {
  try {
    await for (final entity in directory.list()) {
      if (entity is! File) continue;
      final name = entity.path.split(Platform.pathSeparator).last;
      final isExport =
          name.startsWith('un360-export-') && name.endsWith('.jpg');
      final isPart =
          name.startsWith('.un360-export-') && name.endsWith('.jpg.part');
      final isSourceScratch =
          name.startsWith('un360-source-') && name.endsWith('.rgb');
      final isOutputScratch =
          name.startsWith('un360-output-') && name.endsWith('.rgb');
      if (!isExport && !isPart && !isSourceScratch && !isOutputScratch) continue;
      try {
        await entity.delete();
      } catch (_) {
        // Another cleanup or the OS may already have removed it.
      }
    }
  } catch (_) {
    // Temporary-directory cleanup is best effort.
  }
}

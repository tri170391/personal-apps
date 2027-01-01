import 'package:flutter/services.dart';

/// A photo chosen from the device gallery, copied to a readable app temp file.
class GalleryImage {
  const GalleryImage({required this.path, required this.name});

  final String path;
  final String name;
}

/// Native gallery picker. Android uses the system photo picker (or document
/// picker on older releases); iOS uses PHPicker with the current asset
/// representation so the original JPEG and its XMP/GPano metadata are kept.
class GalleryPicker {
  const GalleryPicker._();

  static const MethodChannel _channel = MethodChannel('com.aio.un360/gallery');

  static Future<GalleryImage?> pickImage() async {
    final raw = await _channel.invokeMethod<Object?>('pickImage');
    if (raw == null) return null;
    if (raw is Map) {
      final path = raw['path'];
      final name = raw['name'];
      if (path is String && path.isNotEmpty) {
        final fallback = path.split(RegExp(r'[/\\]')).last;
        return GalleryImage(
          path: path,
          name: name is String && name.isNotEmpty ? name : fallback,
        );
      }
    }
    throw PlatformException(
      code: 'gallery_bad_result',
      message: 'The gallery picker did not return a readable file.',
    );
  }
}

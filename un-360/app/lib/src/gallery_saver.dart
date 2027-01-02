import 'package:flutter/services.dart';

/// Native save to the device photo library. Android inserts into MediaStore
/// (Pictures/Un-360); iOS requests add-only Photos access.
class GallerySaver {
  const GallerySaver._();

  static const MethodChannel _channel = MethodChannel('com.aio.un360/gallery');

  static Future<void> saveImage({
    required String path,
    required String name,
  }) async {
    final saved = await _channel.invokeMethod<bool>('saveImage', <String, String>{
      'path': path,
      'name': name,
    });
    if (saved != true) {
      throw PlatformException(
        code: 'gallery_save_failed',
        message: 'The gallery did not accept the image.',
      );
    }
  }
}

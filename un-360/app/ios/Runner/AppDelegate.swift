import Flutter
import PhotosUI
import UIKit
import UniformTypeIdentifiers

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate, PHPickerViewControllerDelegate {
  private var galleryChannel: FlutterMethodChannel?
  private var galleryResult: FlutterResult?

  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)

    let channel = FlutterMethodChannel(
      name: "com.aio.un360/gallery",
      binaryMessenger: engineBridge.applicationRegistrar.messenger()
    )
    channel.setMethodCallHandler { [weak self] call, result in
      guard call.method == "pickImage" else {
        result(FlutterMethodNotImplemented)
        return
      }
      self?.pickGalleryImage(result: result)
    }
    galleryChannel = channel
  }

  private func pickGalleryImage(result: @escaping FlutterResult) {
    guard galleryResult == nil else {
      result(FlutterError(code: "gallery_busy", message: "A gallery picker is already open.", details: nil))
      return
    }
    guard let presenter = topViewController() else {
      result(FlutterError(code: "gallery_unavailable", message: "The gallery picker could not be presented.", details: nil))
      return
    }
    let configuration = PHPickerConfiguration()
    configuration.filter = .images
    configuration.selectionLimit = 1
    configuration.preferredAssetRepresentationMode = .current
    let picker = PHPickerViewController(configuration: configuration)
    picker.delegate = self
    galleryResult = result
    presenter.present(picker, animated: true)
  }

  private func topViewController() -> UIViewController? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    let windows = scenes.flatMap { $0.windows }
    guard let root = windows.first(where: { $0.isKeyWindow })?.rootViewController
      ?? windows.first?.rootViewController
    else {
      return nil
    }
    var top = root
    while let presented = top.presentedViewController {
      top = presented
    }
    return top
  }

  func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
    picker.dismiss(animated: true)
    let result = galleryResult
    galleryResult = nil
    guard let result else { return }
    guard let provider = results.first?.itemProvider,
      provider.hasItemConformingToTypeIdentifier(UTType.image.identifier)
    else {
      result(nil)
      return
    }
    provider.loadFileRepresentation(forTypeIdentifier: UTType.image.identifier) { url, error in
      DispatchQueue.main.async {
        guard let url else {
          result(FlutterError(
            code: "gallery_read_failed",
            message: error?.localizedDescription ?? "Could not read the selected photo.",
            details: nil
          ))
          return
        }
        do {
          let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("un360-gallery", isDirectory: true)
          if FileManager.default.fileExists(atPath: directory.path) {
            try? FileManager.default.removeItem(at: directory)
          }
          try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
          let originalName = url.lastPathComponent.isEmpty || url.lastPathComponent == "." || url.lastPathComponent == ".."
            ? "gallery.jpg"
            : url.lastPathComponent
          let destination = directory.appendingPathComponent("\(UUID().uuidString)-\(originalName)")
          try FileManager.default.copyItem(at: url, to: destination)
          result(["path": destination.path, "name": originalName])
        } catch {
          result(FlutterError(
            code: "gallery_copy_failed",
            message: error.localizedDescription,
            details: nil
          ))
        }
      }
    }
  }
}

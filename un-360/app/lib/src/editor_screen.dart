import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'export_dialog.dart';
import 'gallery_saver.dart';
import 'minimap.dart';
import 'relative_knob.dart';
import 'rust/api/editor.dart';
import 'rust/api/source.dart';
import 'temp_cleanup.dart';


const _exportDestinationKey = 'exportDestination';

enum _ExportDestination { files, gallery }

class EditorScreen extends StatefulWidget {
  const EditorScreen({
    super.key,
    required this.sessionId,
    required this.initialState,
    required this.summary,
    required this.sourcePath,
    required this.sourceName,
    required this.projection,
    required this.preferences,
  });

  final int sessionId;
  final EditorState initialState;
  final SourceSummary summary;
  final String sourcePath;
  final String sourceName;
  final String projection;
  final SharedPreferences preferences;

  @override
  State<EditorScreen> createState() => _EditorScreenState();
}

class _EditorScreenState extends State<EditorScreen> {
  late EditorState _state;
  ui.Image? _image;
  ui.Image? _frame;
  int _previewGeneration = 0;
  int _previewEpoch = 0;
  bool _previewInFlight = false;
  bool _previewPending = false;
  bool _showGrid = true;
  _PreviewDiagnostics? _previewDiagnostics;
  _ExportDiagnostics? _lastExportDiagnostics;
  String? _lastPreviewError;
  List<FootprintPoint> _footprint = const <FootprintPoint>[];
  bool _loading = true;
  String? _error;
  bool _exporting = false;
  _ExportDestination _exportDestination = _ExportDestination.files;
  double _lastScale = 1.0;

  bool get _isCylindrical => widget.projection == 'cylindrical';
  bool get _isStereographic => widget.projection == 'stereographic';
  bool get _usesDirectFov => _isCylindrical || _isStereographic;

  String get _projectionName {
    if (_isCylindrical) return 'Cylindrical';
    if (_isStereographic) return 'Stereographic';
    return 'Rectilinear';
  }

  @override
  void initState() {
    super.initState();
    _state = widget.initialState;
    if (widget.preferences.getString(_exportDestinationKey) ==
        _ExportDestination.gallery.name) {
      _exportDestination = _ExportDestination.gallery;
    }
    _footprint = _readFootprint();
    _loadAssets();
  }

  @override
  void dispose() {
    _image?.dispose();
    _frame?.dispose();
    editorClose(sessionId: widget.sessionId);
    super.dispose();
  }

  List<FootprintPoint> _readFootprint() {
    final result = editorFootprint(sessionId: widget.sessionId, samplesPerEdge: 20);
    if (result.error != null || result.points.length < 3) {
      return _footprint;
    }
    return result.points;
  }

  Future<void> _loadAssets() async {
    try {
      final directory = await getTemporaryDirectory();
      _previewEpoch += 1;
      _previewGeneration = 0;
      _previewInFlight = false;
      _previewPending = false;
      _previewDiagnostics = null;
      _lastPreviewError = null;
      final epoch = _previewEpoch;
      final texture = await editorPreviewAttach(
        sessionId: widget.sessionId,
        maxEdge: 2048,
        scratchDir: directory.path,
      );
      if (texture.error != null) {
        throw StateError(texture.error!);
      }
      if (texture.width <= 0 || texture.height <= 0 || texture.rgba.isEmpty) {
        throw StateError('The preview image is empty.');
      }
      final image = await _decodeRgba(texture.rgba, texture.width, texture.height);
      final frame = await editorPreviewFrame(
        sessionId: widget.sessionId,
        generation: BigInt.one,
      );
      if (!mounted || epoch != _previewEpoch) {
        image.dispose();
        return;
      }
      if (frame.error != null) {
        image.dispose();
        throw StateError(frame.error!);
      }
      if (frame.width <= 0 || frame.height <= 0 || frame.rgba.isEmpty) {
        image.dispose();
        throw StateError('The preview frame is empty.');
      }
      final frameImage = await _decodeRgba(frame.rgba, frame.width, frame.height);
      if (!mounted || epoch != _previewEpoch) {
        image.dispose();
        frameImage.dispose();
        return;
      }
      setState(() {
        _image?.dispose();
        _frame?.dispose();
        _image = image;
        _frame = frameImage;
        _previewDiagnostics = _PreviewDiagnostics.fromFrame(frame);
        _lastPreviewError = null;
        _previewGeneration = 1;
        _loading = false;
        _error = null;
      });
    } catch (error) {
      if (!mounted) return;
      final message = error is StateError
          ? error.message.toString()
          : error.toString();
      setState(() {
        _loading = false;
        _error = message;
      });
    }
  }

  Future<ui.Image> _decodeRgba(Uint8List rgba, int width, int height) {
    final completer = Completer<ui.Image>();
    ui.decodeImageFromPixels(
      rgba,
      width,
      height,
      ui.PixelFormat.rgba8888,
      completer.complete,
    );
    return completer.future;
  }

  void _requestPreviewFrame() {
    _previewPending = true;
    _pumpPreviewFrame();
  }

  void _pumpPreviewFrame() {
    if (!mounted || _previewInFlight || !_previewPending || _loading) return;
    _previewPending = false;
    final generation = _previewGeneration + 1;
    _previewGeneration = generation;
    final epoch = _previewEpoch;
    _previewInFlight = true;
    _renderPreviewFrame(BigInt.from(generation), epoch).whenComplete(() {
      if (epoch == _previewEpoch) {
        _previewInFlight = false;
        if (mounted && _previewPending) _pumpPreviewFrame();
      }
    });
  }

  Future<void> _renderPreviewFrame(BigInt generation, int epoch) async {
    if (!mounted || epoch != _previewEpoch) return;
    final result = await editorPreviewFrame(
      sessionId: widget.sessionId,
      generation: generation,
    );
    if (!mounted || epoch != _previewEpoch) return;
    if (result.error != null) {
      if (!result.error!.toLowerCase().contains('cancel') &&
          !result.error!.toLowerCase().contains('stale')) {
        setState(() {
          _lastPreviewError = result.error;
        });
      }
      debugPrint('Un-360 preview frame unavailable: ${result.error}');
      return;
    }
    if (result.width <= 0 || result.height <= 0 || result.rgba.isEmpty) return;
    final image = await _decodeRgba(result.rgba, result.width, result.height);
    if (!mounted || epoch != _previewEpoch) {
      image.dispose();
      return;
    }
    setState(() {
      _frame?.dispose();
      _frame = image;
      _previewDiagnostics = _PreviewDiagnostics.fromFrame(result);
      _lastPreviewError = null;
    });
  }

  void _retry() {
    setState(() {
      _loading = true;
      _error = null;
    });
    _loadAssets();
  }

  @override
  Widget build(BuildContext context) {
    if (_loading) {
      return _buildLoading(context);
    }
    if (_error != null || _image == null || _frame == null) {
      return _buildError(context);
    }
    return _buildEditor(context);
  }

  Widget _buildLoading(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    return Scaffold(
      backgroundColor: const Color(0xFF060A09),
      body: SafeArea(
        child: Center(
          child: Padding(
            padding: const EdgeInsets.all(32),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                const SizedBox(
                  width: 44,
                  height: 44,
                  child: CircularProgressIndicator(strokeWidth: 3),
                ),
                const SizedBox(height: 24),
                Text(
                  'Preparing preview',
                  style: textTheme.headlineSmall?.copyWith(fontWeight: FontWeight.w600),
                ),
                const SizedBox(height: 8),
                Text(
                  widget.sourceName,
                  textAlign: TextAlign.center,
                  style: textTheme.bodyMedium?.copyWith(color: scheme.onSurfaceVariant),
                ),
                const SizedBox(height: 18),
                Text(
                  'Building the preview proxy and rendering the first scheduler frame…',
                  textAlign: TextAlign.center,
                  style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
                ),
                const SizedBox(height: 24),
                TextButton.icon(
                  onPressed: () => Navigator.of(context).maybePop(),
                  icon: const Icon(Icons.arrow_back),
                  label: const Text('Back'),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildError(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    return Scaffold(
      backgroundColor: const Color(0xFF060A09),
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 540),
              child: Container(
                padding: const EdgeInsets.all(28),
                decoration: BoxDecoration(
                  color: scheme.surfaceContainerLow,
                  borderRadius: BorderRadius.circular(24),
                  border: Border.all(
                    color: scheme.outlineVariant.withValues(alpha: 0.35),
                  ),
                ),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Icon(Icons.error_outline, size: 48, color: scheme.error),
                    const SizedBox(height: 16),
                    Text(
                      'Preview unavailable',
                      style: textTheme.headlineSmall?.copyWith(
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                    const SizedBox(height: 12),
                    SelectableText(
                      _error ?? 'The preview could not be loaded.',
                      textAlign: TextAlign.center,
                      style: textTheme.bodyMedium?.copyWith(
                        color: scheme.onSurfaceVariant,
                        height: 1.4,
                      ),
                    ),
                    const SizedBox(height: 22),
                    Wrap(
                      alignment: WrapAlignment.center,
                      spacing: 12,
                      runSpacing: 10,
                      children: [
                        OutlinedButton.icon(
                          onPressed: () => Navigator.of(context).maybePop(),
                          icon: const Icon(Icons.arrow_back),
                          label: const Text('Back'),
                        ),
                        OutlinedButton.icon(
                          onPressed: _copyErrorDiagnostics,
                          icon: const Icon(Icons.copy_all),
                          label: const Text('Copy error'),
                        ),
                        FilledButton.icon(
                          onPressed: _retry,
                          icon: const Icon(Icons.refresh),
                          label: const Text('Try again'),
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildEditor(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    return Scaffold(
      backgroundColor: const Color(0xFF060A09),
      body: SafeArea(
        child: LayoutBuilder(
          builder: (context, constraints) {
            final landscape = constraints.maxWidth > constraints.maxHeight;
            final split = constraints.maxWidth >= 700 ||
                (landscape && constraints.maxWidth >= 540);
            if (!split) {
              return Column(
                children: [
                  Expanded(
                    flex: 5,
                    child: _buildPreviewColumn(context, scheme),
                  ),
                  Expanded(
                    flex: 6,
                    child: _buildPanel(
                      context,
                      scheme,
                      null,
                      compact: true,
                    ),
                  ),
                ],
              );
            }
            final panelWidth =
                (constraints.maxWidth * 0.38).clamp(280.0, 380.0).toDouble();
            return Row(
              children: [
                Expanded(child: _buildPreviewColumn(context, scheme)),
                _buildPanel(context, scheme, panelWidth, compact: false),
              ],
            );
          },
        ),
      ),
    );
  }

  Widget _buildPreviewColumn(BuildContext context, ColorScheme scheme) {
    return Column(
      children: [
        _buildTopBar(context, scheme),
        Expanded(
          child: Padding(
            padding: const EdgeInsets.fromLTRB(12, 0, 12, 6),
            child: LayoutBuilder(
              builder: (context, constraints) {
                final size = _fitPreview(constraints);
                if (size.isEmpty) {
                  return const SizedBox.shrink();
                }
                return Center(
                  child: SizedBox(
                    width: size.width,
                    height: size.height,
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onScaleStart: (_) {
                        _lastScale = 1.0;
                      },
                      onScaleUpdate: (details) => _handleScale(details, size),
                      onScaleEnd: (_) {
                        _lastScale = 1.0;
                      },
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(16),
                        child: ColoredBox(
                          color: Colors.black,
                          child: RepaintBoundary(
                            child: Stack(
                              fit: StackFit.expand,
                              children: [
                                RawImage(
                                  image: _frame,
                                  fit: BoxFit.fill,
                                  filterQuality: FilterQuality.medium,
                                ),
                                if (_showGrid)
                                  IgnorePointer(
                                    child: CustomPaint(
                                      painter: _FramingGridPainter(
                                        color: Colors.white.withValues(alpha: 0.68),
                                        shadowColor: Colors.black.withValues(alpha: 0.38),
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                );
              },
            ),
          ),
        ),
        _buildHorizonBar(context, scheme),
      ],
    );
  }

  Size _fitPreview(BoxConstraints constraints) {
    final aspect = _state.aspectRatio.isFinite && _state.aspectRatio > 0
        ? _state.aspectRatio
        : 16.0 / 9.0;
    var width = constraints.maxWidth;
    var height = width / aspect;
    if (height > constraints.maxHeight) {
      height = constraints.maxHeight;
      width = height * aspect;
    }
    return Size(math.max(0.0, width), math.max(0.0, height));
  }

  Widget _buildTopBar(BuildContext context, ColorScheme scheme) {
    final textTheme = Theme.of(context).textTheme;
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 10, 16, 10),
      child: Row(
        children: [
          IconButton(
            onPressed: () => Navigator.of(context).maybePop(),
            tooltip: 'Back',
            icon: const Icon(Icons.arrow_back),
          ),
          const SizedBox(width: 4),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  widget.sourceName,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: textTheme.titleMedium?.copyWith(
                    fontWeight: FontWeight.w600,
                  ),
                ),
                const SizedBox(height: 2),
                Text(
                  '${_state.aspect}  ·  ${_state.outputW} × ${_state.outputH} px  ·  sRGB',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: textTheme.bodySmall?.copyWith(
                    color: scheme.onSurfaceVariant,
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(width: 12),
          IconButton(
            onPressed: () {
              setState(() {
                _showGrid = !_showGrid;
              });
            },
            tooltip: _showGrid ? 'Hide framing grid' : 'Show framing grid',
            visualDensity: VisualDensity.compact,
            icon: Icon(_showGrid ? Icons.grid_on : Icons.grid_off),
          ),
          const SizedBox(width: 4),
          IconButton(
            onPressed: _exporting ? null : _resetView,
            tooltip: 'Reset view',
            visualDensity: VisualDensity.compact,
            icon: const Icon(Icons.restart_alt),
          ),
          const SizedBox(width: 4),
          _buildPreviewModeButton(context),
        ],
      ),
    );
  }

  Widget _buildPreviewModeButton(BuildContext context) {
    final textTheme = Theme.of(context).textTheme;
    final info = _previewDiagnostics;
    final error = _lastPreviewError;
    final Color background;
    final Color foreground;
    final String label;
    final String tooltip;
    if (info == null) {
      background = const Color(0xFF5F6368);
      foreground = Colors.white;
      label = '…';
      tooltip = 'Preview backend: detecting';
    } else if (error != null) {
      background = const Color(0xFFC62828);
      foreground = Colors.white;
      label = 'ERR';
      tooltip = 'Preview error. Tap for diagnostics.';
    } else if (info.usedGpu) {
      background = const Color(0xFF2E7D32);
      foreground = Colors.white;
      label = 'GPU';
      tooltip = 'Preview backend: GPU accelerator. Tap for diagnostics.';
    } else {
      background = const Color(0xFFF9A825);
      foreground = Colors.black87;
      label = 'CPU';
      tooltip = 'Preview backend: CPU fallback. Tap for diagnostics.';
    }
    return Tooltip(
      message: tooltip,
      child: Material(
        color: background,
        borderRadius: BorderRadius.circular(999),
        clipBehavior: Clip.antiAlias,
        child: InkWell(
          onTap: _showPreviewDiagnostics,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Icon(
                  error != null
                      ? Icons.warning_amber_rounded
                      : info == null
                          ? Icons.hourglass_top
                          : info.usedGpu
                              ? Icons.memory
                              : Icons.computer,
                  size: 14,
                  color: foreground,
                ),
                const SizedBox(width: 4),
                Text(
                  label,
                  maxLines: 1,
                  style: textTheme.labelSmall?.copyWith(
                    color: foreground,
                    fontWeight: FontWeight.w800,
                    letterSpacing: 0.6,
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Future<void> _showPreviewDiagnostics() async {
    final text = _buildPreviewDiagnosticsText();
    final copied = await showDialog<bool>(
      context: context,
      builder: (dialogContext) {
        return AlertDialog(
          title: const Text('Render diagnostics'),
          content: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 560),
            child: SingleChildScrollView(
              child: SelectableText(
                text,
                style: Theme.of(dialogContext).textTheme.bodySmall?.copyWith(
                  fontFamily: 'monospace',
                  height: 1.4,
                ),
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(false),
              child: const Text('Close'),
            ),
            FilledButton.icon(
              onPressed: () async {
                await Clipboard.setData(ClipboardData(text: text));
                if (dialogContext.mounted) {
                  Navigator.of(dialogContext).pop(true);
                }
              },
              icon: const Icon(Icons.copy_all),
              label: const Text('Copy'),
            ),
          ],
        );
      },
    );
    if (copied == true && mounted) {
      _showMessage('Preview diagnostics copied.');
    }
  }

  Future<void> _copyErrorDiagnostics() async {
    final buffer = StringBuffer();
    buffer.writeln('Un-360 preview error');
    buffer.writeln('captured_utc: ${DateTime.now().toUtc().toIso8601String()}');
    buffer.writeln('platform: ${Platform.operatingSystem} ${Platform.operatingSystemVersion}');
    buffer.writeln('source: ${widget.sourceName}');
    buffer.writeln('projection: ${widget.projection}');
    buffer.writeln('error: ${_error ?? 'unknown'}');
    await Clipboard.setData(ClipboardData(text: buffer.toString().trimRight()));
    if (mounted) {
      _showMessage('Error copied.');
    }
  }

  String _buildPreviewDiagnosticsText() {
    final info = _previewDiagnostics;
    final buffer = StringBuffer();
    buffer.writeln('Un-360 render diagnostics');
    buffer.writeln('captured_utc: ${DateTime.now().toUtc().toIso8601String()}');
    buffer.writeln('platform: ${Platform.operatingSystem} ${Platform.operatingSystemVersion}');
    buffer.writeln('source: ${widget.sourceName}');
    buffer.writeln(
      'preview_mode: ${info == null ? 'pending' : info.usedGpu ? 'gpu' : 'cpu_fallback'}',
    );
    if (info != null) {
      buffer.writeln('preview_backend: ${info.usedGpu ? 'GPU' : 'CPU (fallback)'}');
      if (info.gpuName != null || info.gpuBackend != null) {
        buffer.writeln('gpu_adapter: ${info.gpuName ?? 'unknown'}');
        buffer.writeln('gpu_backend: ${info.gpuBackend ?? 'unknown'}');
        buffer.writeln('gpu_device_type: ${info.gpuDeviceType ?? 'unknown'}');
        buffer.writeln('gpu_driver: ${info.gpuDriver ?? 'unknown'}');
        buffer.writeln('gpu_driver_info: ${info.gpuDriverInfo ?? 'unknown'}');
        buffer.writeln('gpu_vendor_id: ${info.gpuVendorId ?? 'unknown'}');
        buffer.writeln('gpu_device_id: ${info.gpuDeviceId ?? 'unknown'}');
      }
      if (!info.usedGpu) {
        buffer.writeln('fallback_reason: ${info.fallbackReason ?? 'unknown'}');
      }
      buffer.writeln(
        'frame: ${info.frameWidth} × ${info.frameHeight} px RGBA8',
      );
      buffer.writeln('frame_time_ms: ${info.elapsedMs}');
      buffer.writeln(
        'preview_source_proxy: ${info.sourceWidth} × ${info.sourceHeight} px',
      );
    }
    buffer.writeln('requested_source_max_edge: 2048');
    buffer.writeln('backend_policy: shared auto (GPU-first, CPU fallback)');
    buffer.writeln('projection: ${widget.projection}');
    buffer.writeln('framing_grid: ${_showGrid ? 'on' : 'off'}');
    buffer.writeln('aspect: ${_state.aspect}');
    buffer.writeln('view_hfov_deg: ${_state.hfovDeg.toStringAsFixed(2)}');
    buffer.writeln('view_vfov_deg: ${_state.vfovDeg.toStringAsFixed(2)}');
    buffer.writeln('view_yaw_deg: ${_state.yawDeg.toStringAsFixed(2)}');
    buffer.writeln('view_pitch_deg: ${_state.pitchDeg.toStringAsFixed(2)}');
    buffer.writeln('horizon_bar_deg: ${_state.horizonBarDeg.toStringAsFixed(2)}');
    buffer.writeln('export_output: ${_state.outputW} × ${_state.outputH} px');
    final export = _lastExportDiagnostics;
    if (export != null) {
      buffer.writeln('last_export_mode: ${export.backend ?? 'unknown'}');
      if (export.gpuName != null || export.gpuBackend != null) {
        buffer.writeln('last_export_gpu_adapter: ${export.gpuName ?? 'unknown'}');
        buffer.writeln('last_export_gpu_backend: ${export.gpuBackend ?? 'unknown'}');
        buffer.writeln(
          'last_export_gpu_device_type: ${export.gpuDeviceType ?? 'unknown'}',
        );
        buffer.writeln('last_export_gpu_driver: ${export.gpuDriver ?? 'unknown'}');
        buffer.writeln(
          'last_export_gpu_driver_info: ${export.gpuDriverInfo ?? 'unknown'}',
        );
        buffer.writeln(
          'last_export_gpu_vendor_id: ${export.gpuVendorId ?? 'unknown'}',
        );
        buffer.writeln(
          'last_export_gpu_device_id: ${export.gpuDeviceId ?? 'unknown'}',
        );
      }
      if (export.fallbackReason != null && export.fallbackReason!.isNotEmpty) {
        buffer.writeln(
          'last_export_fallback_reason: ${export.fallbackReason}',
        );
      }
    } else {
      buffer.writeln('last_export_mode: none');
    }
    if (_lastPreviewError != null) {
      buffer.writeln('last_frame_error: $_lastPreviewError');
    }
    return buffer.toString().trimRight();
  }

  Widget _buildHorizonBar(BuildContext context, ColorScheme scheme) {
    final textTheme = Theme.of(context).textTheme;
    final value = _state.horizonBarDeg.clamp(-180.0, 180.0).toDouble();
    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
      child: Row(
        children: [
          const Tooltip(
            message: 'Rotate the frame so the horizon is level',
            child: Icon(Icons.horizontal_rule, size: 20),
          ),
          const SizedBox(width: 8),
          Text(
            'Horizon',
            style: textTheme.labelLarge?.copyWith(fontWeight: FontWeight.w600),
          ),
          const Spacer(),
          RelativeKnob(
            value: value,
            minimum: -180,
            maximum: 180,
            onChanged: _setHorizon,
            size: 44,
            semanticLabel: 'Horizon',
            semanticValue: _signedDegrees(value),
          ),
          const SizedBox(width: 8),
          SizedBox(
            width: 64,
            child: Text(
              _signedDegrees(value),
              textAlign: TextAlign.end,
              style: textTheme.titleSmall?.copyWith(fontWeight: FontWeight.w600),
            ),
          ),
          Tooltip(
            message: 'Reset horizon to the source metadata default',
            child: TextButton(
              onPressed: _exporting ? null : _resetHorizon,
              style: TextButton.styleFrom(
                visualDensity: VisualDensity.compact,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                minimumSize: const Size(0, 36),
                tapTargetSize: MaterialTapTargetSize.shrinkWrap,
              ),
              child: const Text('Reset'),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildPanel(
    BuildContext context,
    ColorScheme scheme,
    double? width, {
    required bool compact,
  }) {
    final textTheme = Theme.of(context).textTheme;
    return Container(
      width: width,
      decoration: BoxDecoration(
        color: scheme.surfaceContainerLow,
        border: compact
            ? Border(
                top: BorderSide(
                  color: scheme.outlineVariant.withValues(alpha: 0.35),
                ),
              )
            : Border(
                left: BorderSide(
                  color: scheme.outlineVariant.withValues(alpha: 0.35),
                ),
              ),
      ),
      child: ListView(
        padding: EdgeInsets.fromLTRB(18, compact ? 14 : 18, 18, compact ? 28 : 24),
        children: [
          FilledButton.icon(
            onPressed: (_state.canExport && !_exporting) ? _openExportSheet : null,
            icon: _exporting
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.download_outlined),
            label: Text(_exporting ? 'Exporting…' : 'Export JPEG'),
            style: FilledButton.styleFrom(
              minimumSize: const Size.fromHeight(52),
            ),
          ),
          if (!_state.canExport) ...[
            const SizedBox(height: 10),
            Text(
              'This view has no export plan. Adjust the framing.',
              style: textTheme.bodySmall?.copyWith(color: scheme.error),
            ),
          ],
          const SizedBox(height: 14),
          Divider(color: scheme.outlineVariant.withValues(alpha: 0.35)),
          const SizedBox(height: 8),
          _panelLabel(scheme, textTheme, 'FRAME'),
          const SizedBox(height: 10),
          MinimapView(
            image: _image!,
            summary: widget.summary,
            footprint: _footprint,
            onSeek: _seekMinimap,
          ),
          const SizedBox(height: 14),
          Divider(color: scheme.outlineVariant.withValues(alpha: 0.35)),
          const SizedBox(height: 8),
          _buildFramingSection(scheme, textTheme),
          const SizedBox(height: 14),
          Divider(color: scheme.outlineVariant.withValues(alpha: 0.35)),
          const SizedBox(height: 8),
          _infoRow(scheme, textTheme, 'Aspect', _state.aspect),
          _infoRow(scheme, textTheme, 'Projection', _projectionName),
          _infoRow(
            scheme,
            textTheme,
            'Max-detail output',
            '${_state.outputW} × ${_state.outputH} px',
          ),
        ],
      ),
    );
  }

  Widget _buildFocalSection(
    ColorScheme scheme,
    TextTheme textTheme,
  ) {
    if (_usesDirectFov) {
      return _buildDirectFovSection(scheme, textTheme);
    }
    final minimum = _state.minFocal35Mm;
    final maximum = _state.maxFocal35Mm;
    final hasRange = minimum.isFinite &&
        maximum.isFinite &&
        minimum > 0 &&
        maximum > minimum;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _panelLabel(scheme, textTheme, 'FOCAL LENGTH'),
        const SizedBox(height: 8),
        Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    '${_formatFocal(_state.focal35Mm)} mm',
                    style: textTheme.titleMedium?.copyWith(
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  Text(
                    '35 mm equivalent',
                    style: textTheme.bodySmall?.copyWith(
                      color: scheme.onSurfaceVariant,
                    ),
                  ),
                  const SizedBox(height: 4),
                  Row(
                    children: [
                      Text(
                        'Wide',
                        style: textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                      const Spacer(),
                      Text(
                        'Telephoto',
                        style: textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            const SizedBox(width: 12),
            RelativeKnob(
              value: hasRange ? _focalT() : 0.5,
              minimum: 0,
              maximum: 1,
              onChanged: hasRange ? _setFocal : null,
              size: 60,
              semanticLabel: 'Focal length',
              semanticValue: '${_formatFocal(_state.focal35Mm)} mm',
            ),
          ],
        ),
        const SizedBox(height: 6),
        _infoRow(
          scheme,
          textTheme,
          'Field of view',
          '${_state.hfovDeg.toStringAsFixed(1)}° × ${_state.vfovDeg.toStringAsFixed(1)}°',
        ),
      ],
    );
  }

  Widget _buildDirectFovSection(
    ColorScheme scheme,
    TextTheme textTheme,
  ) {
    final minimum = _state.minHfovDeg;
    final maximum = _state.maxHfovDeg;
    final hasRange = minimum.isFinite &&
        maximum.isFinite &&
        minimum > 0 &&
        maximum > minimum;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _panelLabel(scheme, textTheme, 'HORIZONTAL FIELD OF VIEW'),
        const SizedBox(height: 8),
        Row(
          crossAxisAlignment: CrossAxisAlignment.center,
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    '${_state.hfovDeg.toStringAsFixed(1)}°',
                    style: textTheme.titleMedium?.copyWith(
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                  Text(
                    _isCylindrical
                        ? 'Cylindrical crop'
                        : 'Stereographic view',
                    style: textTheme.bodySmall?.copyWith(
                      color: scheme.onSurfaceVariant,
                    ),
                  ),
                  const SizedBox(height: 4),
                  Row(
                    children: [
                      Text(
                        'Narrow',
                        style: textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                      const Spacer(),
                      Text(
                        'Wide',
                        style: textTheme.bodySmall?.copyWith(
                          color: scheme.onSurfaceVariant,
                        ),
                      ),
                    ],
                  ),
                ],
              ),
            ),
            const SizedBox(width: 12),
            RelativeKnob(
              value: hasRange ? _directFovT() : 0.5,
              minimum: 0,
              maximum: 1,
              onChanged: hasRange ? _setDirectFov : null,
              size: 60,
              semanticLabel: 'Field of view',
              semanticValue: '${_state.hfovDeg.toStringAsFixed(1)}°',
            ),
          ],
        ),
        const SizedBox(height: 6),
        _infoRow(
          scheme,
          textTheme,
          'Field of view',
          '${_state.hfovDeg.toStringAsFixed(1)}° × ${_state.vfovDeg.toStringAsFixed(1)}°',
        ),
      ],
    );
  }

  Widget _buildFramingSection(
    ColorScheme scheme,
    TextTheme textTheme,
  ) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _panelLabel(scheme, textTheme, 'FRAMING'),
        const SizedBox(height: 8),
        _buildFocalSection(scheme, textTheme),
        const SizedBox(height: 12),
        Divider(color: scheme.outlineVariant.withValues(alpha: 0.2)),
        const SizedBox(height: 8),
        _buildFineControls(scheme, textTheme),
      ],
    );
  }

  Widget _buildFineControls(
    ColorScheme scheme,
    TextTheme textTheme,
  ) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        _panelLabel(scheme, textTheme, 'YAW & PITCH'),
        const SizedBox(height: 6),
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Expanded(
              child: _buildAngleControl(
                scheme,
                textTheme,
                label: 'Yaw',
                value: _state.yawDeg,
                minimum: -180,
                maximum: 180,
                onChanged: _setYaw,
              ),
            ),
            const SizedBox(width: 12),
            Expanded(
              child: _buildAngleControl(
                scheme,
                textTheme,
                label: 'Pitch',
                value: _state.pitchDeg,
                minimum: -90,
                maximum: 90,
                onChanged: _setPitch,
              ),
            ),
          ],
        ),
      ],
    );
  }

  Widget _buildAngleControl(
    ColorScheme scheme,
    TextTheme textTheme, {
    required String label,
    required double value,
    required double minimum,
    required double maximum,
    required ValueChanged<double> onChanged,
  }) {
    final clamped = value.isFinite
        ? value.clamp(minimum, maximum).toDouble()
        : 0.0;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Text(
              label,
              style: textTheme.bodySmall?.copyWith(
                color: scheme.onSurfaceVariant,
              ),
            ),
            const Spacer(),
            Text(
              _signedDegrees(clamped),
              style: textTheme.titleSmall?.copyWith(
                fontWeight: FontWeight.w600,
              ),
            ),
          ],
        ),
        const SizedBox(height: 4),
        Center(
          child: RelativeKnob(
            value: clamped,
            minimum: minimum,
            maximum: maximum,
            onChanged: onChanged,
            size: 48,
            semanticLabel: label,
            semanticValue: _signedDegrees(clamped),
          ),
        ),
      ],
    );
  }

  Widget _panelLabel(ColorScheme scheme, TextTheme textTheme, String text) {
    return Text(
      text,
      style: textTheme.labelSmall?.copyWith(
        color: scheme.primary,
        letterSpacing: 1.2,
        fontWeight: FontWeight.w700,
      ),
    );
  }

  Widget _infoRow(
    ColorScheme scheme,
    TextTheme textTheme,
    String label,
    String value,
  ) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 4),
      child: Row(
        children: [
          Text(
            label,
            style: textTheme.bodySmall?.copyWith(
              color: scheme.onSurfaceVariant,
            ),
          ),
          const SizedBox(width: 12),
          Expanded(
            child: Text(
              value,
              textAlign: TextAlign.end,
              style: textTheme.bodySmall?.copyWith(fontWeight: FontWeight.w600),
            ),
          ),
        ],
      ),
    );
  }

  void _handleScale(ScaleUpdateDetails details, Size viewport) {
    final delta = details.focalPointDelta;
    if (delta.dx.abs() > 0.01 || delta.dy.abs() > 0.01) {
      _apply(
        editorPan(
          sessionId: widget.sessionId,
          dx: delta.dx,
          dy: delta.dy,
          viewportW: viewport.width,
          viewportH: viewport.height,
        ),
      );
    }
    final scale = details.scale;
    if (!scale.isFinite || scale <= 0) return;
    if (_lastScale <= 0 || !_lastScale.isFinite) {
      _lastScale = scale;
    }
    final factor = scale / _lastScale;
    _lastScale = scale;
    if ((factor - 1.0).abs() > 0.005) {
      _apply(editorZoom(sessionId: widget.sessionId, factor: factor));
    }
  }

  void _apply(EditorStateResult result) {
    if (!mounted) return;
    final error = result.error;
    if (error != null) {
      _showMessage(error);
      return;
    }
    final state = result.state;
    if (state == null || state == _state) return;
    final footprint = _readFootprint();
    setState(() {
      _state = state;
      _footprint = footprint;
    });
    _requestPreviewFrame();
  }

  void _setDirectFov(double t) {
    final minimum = _state.minHfovDeg;
    final maximum = _state.maxHfovDeg;
    final current = _state.hfovDeg;
    if (!minimum.isFinite ||
        !maximum.isFinite ||
        minimum <= 0 ||
        maximum <= minimum ||
        !current.isFinite ||
        current <= 0 ||
        !t.isFinite) {
      return;
    }
    final target = (minimum * math.pow(maximum / minimum, t)).toDouble();
    if (target <= 0 || !target.isFinite) return;
    _apply(
      editorZoom(sessionId: widget.sessionId, factor: current / target),
    );
  }

  double _directFovT() {
    final minimum = _state.minHfovDeg;
    final maximum = _state.maxHfovDeg;
    final current = _state.hfovDeg;
    if (!minimum.isFinite ||
        !maximum.isFinite ||
        minimum <= 0 ||
        maximum <= minimum ||
        !current.isFinite ||
        current <= 0) {
      return 0.5;
    }
    final t = math.log(current / minimum) / math.log(maximum / minimum);
    return t.clamp(0.0, 1.0).toDouble();
  }

  void _setFocal(double t) {
    final minimum = _state.minFocal35Mm;
    final maximum = _state.maxFocal35Mm;
    if (!minimum.isFinite ||
        !maximum.isFinite ||
        minimum <= 0 ||
        maximum <= minimum ||
        !t.isFinite) {
      return;
    }
    final focal = (minimum * math.pow(maximum / minimum, t)).toDouble();
    _apply(
      editorSetFocal(sessionId: widget.sessionId, focal35Mm: focal),
    );
  }

  double _focalT() {
    final minimum = _state.minFocal35Mm;
    final maximum = _state.maxFocal35Mm;
    if (!minimum.isFinite ||
        !maximum.isFinite ||
        minimum <= 0 ||
        maximum <= minimum) {
      return 0.5;
    }
    final t = math.log(_state.focal35Mm / minimum) / math.log(maximum / minimum);
    return t.clamp(0.0, 1.0).toDouble();
  }

  void _setHorizon(double value) {
    _apply(
      editorSetHorizon(
        sessionId: widget.sessionId,
        correctionDeg: value,
      ),
    );
  }

  void _resetHorizon() {
    if (_exporting) return;
    final initial = widget.summary.horizonBarDeg;
    _apply(
      editorSetHorizon(
        sessionId: widget.sessionId,
        correctionDeg: initial.isFinite ? initial : 0.0,
      ),
    );
  }

  void _setYaw(double value) {
    _apply(
      editorSetView(
        sessionId: widget.sessionId,
        yawDeg: value,
        pitchDeg: _state.pitchDeg,
        horizonCorrectionDeg: _state.horizonBarDeg,
        focal35Mm: _state.focal35Mm,
      ),
    );
  }

  void _setPitch(double value) {
    _apply(
      editorSetView(
        sessionId: widget.sessionId,
        yawDeg: _state.yawDeg,
        pitchDeg: value,
        horizonCorrectionDeg: _state.horizonBarDeg,
        focal35Mm: _state.focal35Mm,
      ),
    );
  }

  void _seekMinimap(Offset normalized) {
    final summary = widget.summary;
    if (!summary.fullW.isFinite ||
        !summary.fullH.isFinite ||
        !summary.cropW.isFinite ||
        !summary.cropH.isFinite ||
        summary.fullW <= 0 ||
        summary.fullH <= 0 ||
        summary.cropW <= 0 ||
        summary.cropH <= 0) {
      return;
    }
    final x = normalized.dx * summary.cropW;
    final y = normalized.dy * summary.cropH;
    var xFull = summary.left + x;
    if (summary.wrapsLongitude) {
      xFull = xFull % summary.fullW;
      if (xFull < 0) xFull += summary.fullW;
    }
    final yaw = (xFull / summary.fullW - 0.5) * 360.0;
    final pitch = (0.5 - (summary.top + y) / summary.fullH) * 180.0;
    _apply(
      editorSetView(
        sessionId: widget.sessionId,
        yawDeg: yaw,
        pitchDeg: pitch,
        horizonCorrectionDeg: _state.horizonBarDeg,
        focal35Mm: 0.0,
      ),
    );
  }

  void _resetView() {
    if (_exporting) return;
    _apply(editorReset(sessionId: widget.sessionId));
  }

  Future<void> _export(_ExportDestination destination) async {
    if (_exporting || !_state.canExport) return;
    setState(() {
      _exporting = true;
    });
    String? tempPath;
    int? jobId;
    try {
      final directory = await getTemporaryDirectory();
      await sweepUn360TempFiles(directory);
      tempPath =
          '${directory.path}${Platform.pathSeparator}un360-export-${DateTime.now().microsecondsSinceEpoch}.jpg';
      final started = editorExportStart(
        sessionId: widget.sessionId,
        outputPath: tempPath,
      );
      jobId = started.jobId;
      if (jobId == null) {
        if (mounted) {
          _showMessage(started.error ?? 'The export could not start.');
        }
        return;
      }
      if (!mounted) return;
      final outcome = await showExportProgressDialog(context, jobId);
      if (!mounted) return;
      final status = outcome.status;
      if (status == null) {
        _showMessage(outcome.error ?? 'The export failed.');
        return;
      }
      final exportDiagnostics = _ExportDiagnostics.fromStatus(status);
      if (exportDiagnostics.backend != null) {
        setState(() {
          _lastExportDiagnostics = exportDiagnostics;
        });
      }
      if (status.cancelled) {
        _showMessage('Export cancelled.');
        return;
      }
      if (status.error != null) {
        _showMessage('Export failed: ${status.error}');
        return;
      }
      final outputPath = status.outputPath ?? tempPath;
      if (outputPath == null) {
        _showMessage('The export did not produce a file.');
        return;
      }
      final fileName = status.suggestedName.isNotEmpty
          ? status.suggestedName
          : 'un-360.jpg';
      if (destination == _ExportDestination.gallery) {
        try {
          await GallerySaver.saveImage(path: outputPath, name: fileName);
        } on PlatformException catch (error) {
          if (mounted) {
            _showMessage(error.message ?? 'Could not save to gallery.');
          }
          return;
        } catch (error) {
          if (mounted) {
            _showMessage('Could not save to gallery: $error');
          }
          return;
        }
        if (mounted) {
          _showMessage('Saved to gallery${_exportBackendSuffix(status)}.');
        }
        return;
      }
      final saved = await _saveExport(outputPath, fileName);
      if (!mounted) return;
      if (saved) {
        _showMessage('Saved flattened JPEG${_exportBackendSuffix(status)}.');
      } else {
        _showMessage('Save cancelled.');
      }
    } catch (error) {
      if (mounted) {
        _showMessage('Export failed: $error');
      }
    } finally {
      if (jobId != null) {
        editorExportCleanup(jobId: jobId);
      }
      if (tempPath != null) {
        try {
          final file = File(tempPath);
          if (await file.exists()) {
            await file.delete();
          }
        } catch (_) {
          // The cache file is disposable.
        }
      }
      if (mounted) {
        setState(() {
          _exporting = false;
        });
      }
    }
  }

  String _exportBackendSuffix(ExportStatus status) {
    switch (status.backend) {
      case 'gpu':
        return ' · GPU';
      case 'cpu':
        return ' · CPU fallback';
      case 'legacy':
        return ' · legacy fallback';
      default:
        return '';
    }
  }

  void _rememberExportDestination(_ExportDestination destination) {
    if (_exportDestination == destination) return;
    _exportDestination = destination;
    unawaited(
      widget.preferences.setString(_exportDestinationKey, destination.name),
    );
  }

  Future<void> _openExportSheet() async {
    if (_exporting || !_state.canExport) return;
    final destination = await showModalBottomSheet<_ExportDestination>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (sheetContext) {
        var selectedDestination = _exportDestination;
        return StatefulBuilder(
          builder: (sheetContext, setSheetState) {
            final scheme = Theme.of(sheetContext).colorScheme;
            final textTheme = Theme.of(sheetContext).textTheme;
            final isDark = Theme.of(sheetContext).brightness == Brightness.dark;
            final needsPrefilterCpu = _previewDiagnostics?.needsPrefilter ?? false;
            final suggestedName = editorSuggestedFilename(
              sessionId: widget.sessionId,
            );
            final sourcePixels =
                widget.summary.sourceW * widget.summary.sourceH;
            final outputPixels = _state.outputW * _state.outputH;
            final sourceBytes = sourcePixels * 3;
            final outputBytes = outputPixels * 3;
            const maxTileCacheBytes = (64 + 32) * 1024 * 1024;
            const maxBandBytes = 16 * 1024 * 1024;
            const maxPixels = 100000000;
            const nearLimitPixels = 80000000;
            final workingBytes = maxTileCacheBytes + maxBandBytes;
            final sourceOver = sourcePixels > maxPixels;
            final outputOver = outputPixels > maxPixels;
            final nearLimit = !sourceOver &&
                !outputOver &&
                (sourcePixels >= nearLimitPixels ||
                    outputPixels >= nearLimitPixels);
            final overLimit = sourceOver || outputOver;
            final String? resourceWarning = sourceOver
                ? 'The source exceeds the 100 MP sanity limit and will be rejected.'
                : outputOver
                    ? 'The output exceeds the 100 MP sanity limit; adjust the view before exporting.'
                    : nearLimit
                        ? 'This export is near the fixed 100 MP sanity limit; it may need substantial time and resources.'
                        : null;
            final canStartExport = _state.canExport && !overLimit;
            return SafeArea(
              child: SingleChildScrollView(
                padding: const EdgeInsets.fromLTRB(24, 0, 24, 24),
                child: Center(
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 720),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'Export flat JPEG',
                          style: textTheme.headlineSmall?.copyWith(
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                        if (needsPrefilterCpu) ...[
                          const SizedBox(height: 14),
                          Container(
                            width: double.infinity,
                            padding: const EdgeInsets.fromLTRB(12, 11, 12, 11),
                            decoration: BoxDecoration(
                              color: isDark
                                  ? const Color(0xFF3B2F00)
                                  : const Color(0xFFFFF8E1),
                              borderRadius: BorderRadius.circular(12),
                              border: Border.all(
                                color: isDark
                                    ? const Color(0xFF806000)
                                    : const Color(0xFFFFCA28),
                              ),
                            ),
                            child: Row(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Icon(
                                  Icons.warning_amber_rounded,
                                  size: 20,
                                  color: isDark
                                      ? const Color(0xFFFFCA28)
                                      : const Color(0xFFB26A00),
                                ),
                                const SizedBox(width: 10),
                                Expanded(
                                  child: Text(
                                    'This view needs prefiltering because it includes high-latitude/polar areas, which the GPU export path does not support yet. Export will run on the CPU and may take longer.',
                                    style: textTheme.bodySmall?.copyWith(
                                      color: isDark
                                          ? const Color(0xFFFFE082)
                                          : const Color(0xFF5D4200),
                                      height: 1.35,
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ],
                        const SizedBox(height: 16),
                        _infoRow(scheme, textTheme, 'Aspect', _state.aspect),
                        _infoRow(scheme, textTheme, 'Projection', _projectionName),
                        _infoRow(
                          scheme,
                          textTheme,
                          'Output',
                          '${_state.outputW} × ${_state.outputH} px',
                        ),
                        if (_state.focal35Mm > 0)
                          _infoRow(
                            scheme,
                            textTheme,
                            'Focal length',
                            '${_formatFocal(_state.focal35Mm)} mm · 35 mm equivalent',
                          ),
                        _infoRow(
                          scheme,
                          textTheme,
                          'Field of view',
                          '${_state.hfovDeg.toStringAsFixed(1)}° × ${_state.vfovDeg.toStringAsFixed(1)}°',
                        ),
                        _infoRow(scheme, textTheme, 'Colour', 'sRGB JPEG · embedded ICC'),
                        _infoRow(scheme, textTheme, 'Quality', '95 · 4:4:4'),
                        _infoRow(
                          scheme,
                          textTheme,
                          'Filename',
                          suggestedName.isEmpty ? 'un-360.jpg' : suggestedName,
                        ),
                        const SizedBox(height: 14),
                        Container(
                          width: double.infinity,
                          padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
                          decoration: BoxDecoration(
                            color: scheme.surfaceContainerLow,
                            borderRadius: BorderRadius.circular(16),
                            border: Border.all(
                              color: scheme.outlineVariant.withValues(alpha: 0.35),
                            ),
                          ),
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                'Resource estimate',
                                style: textTheme.labelLarge?.copyWith(
                                  fontWeight: FontWeight.w600,
                                ),
                              ),
                              const SizedBox(height: 4),
                              _infoRow(
                                scheme,
                                textTheme,
                                'Output raw volume',
                                '${_formatMegapixels(outputPixels)} MP · ${_formatMegabytes(outputBytes)}',
                              ),
                              _infoRow(
                                scheme,
                                textTheme,
                                'Source raw volume',
                                '${_formatMegapixels(sourcePixels)} MP · ${_formatMegabytes(sourceBytes)}',
                              ),
                              _infoRow(
                                scheme,
                                textTheme,
                                'Working memory',
                                'up to ~${_formatMegabytes(workingBytes)}',
                              ),
                              _infoRow(
                                scheme,
                                textTheme,
                                'Source scratch',
                                'up to ~${_formatMegabytes(sourceBytes)} on disk',
                              ),
                              _infoRow(
                                scheme,
                                textTheme,
                                'Output scratch',
                                '~${_formatMegabytes(outputBytes)} on disk',
                              ),
                              if (resourceWarning != null) ...[
                                const SizedBox(height: 8),
                                Container(
                                  padding: const EdgeInsets.all(10),
                                  decoration: BoxDecoration(
                                    color: overLimit
                                        ? scheme.errorContainer
                                        : scheme.surfaceContainerHighest,
                                    borderRadius: BorderRadius.circular(12),
                                  ),
                                  child: Text(
                                    resourceWarning,
                                    style: textTheme.bodySmall?.copyWith(
                                      color: overLimit
                                          ? scheme.onErrorContainer
                                          : scheme.onSurface,
                                      height: 1.35,
                                    ),
                                  ),
                                ),
                              ],
                            ],
                          ),
                        ),
                        const SizedBox(height: 16),
                        Text(
                          'Save to',
                          style: textTheme.labelLarge?.copyWith(
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                        const SizedBox(height: 8),
                        SizedBox(
                          width: double.infinity,
                          child: SegmentedButton<_ExportDestination>(
                            segments: const [
                              ButtonSegment(
                                value: _ExportDestination.files,
                                label: Text('Files'),
                                icon: Icon(Icons.folder_outlined),
                              ),
                              ButtonSegment(
                                value: _ExportDestination.gallery,
                                label: Text('Gallery'),
                                icon: Icon(Icons.photo_library_outlined),
                              ),
                            ],
                            selected: {selectedDestination},
                            showSelectedIcon: false,
                            expandedInsets: EdgeInsets.zero,
                            onSelectionChanged: (selection) {
                              final next = selection.first;
                              setSheetState(() {
                                selectedDestination = next;
                              });
                              _rememberExportDestination(next);
                            },
                          ),
                        ),
                        const SizedBox(height: 18),
                        Row(
                          children: [
                            Expanded(
                              child: OutlinedButton(
                                onPressed: () => Navigator.of(sheetContext).pop(),
                                child: const Text('Cancel'),
                              ),
                            ),
                            const SizedBox(width: 12),
                            Expanded(
                              child: FilledButton(
                                onPressed: canStartExport
                                    ? () => Navigator.of(sheetContext).pop(selectedDestination)
                                    : null,
                                child: Text(
                                  selectedDestination == _ExportDestination.gallery
                                      ? 'Export to Gallery'
                                      : 'Export to Files',
                                ),
                              ),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            );
          },
        );
      },
    );
    if (destination == null || !mounted) return;
    _rememberExportDestination(destination);
    await _export(destination);
  }

  Future<bool> _saveExport(String path, String fileName) async {
    try {
      if (FilePicker.supportsSaveFileFromStream) {
        final stream = File(path)
            .openRead()
            .map((chunk) => Uint8List.fromList(chunk));
        final saved = await FilePicker.saveFileFromStream(
          fileName: fileName,
          data: stream,
          mimeType: 'image/jpeg',
          dialogTitle: 'Save flattened JPEG',
        );
        return saved != null;
      }
      final bytes = await File(path).readAsBytes();
      final saved = await FilePicker.saveFile(
        fileName: fileName,
        bytes: bytes,
        mimeType: 'image/jpeg',
        dialogTitle: 'Save flattened JPEG',
      );
      return saved != null;
    } catch (error) {
      if (mounted) {
        _showMessage('Could not save the export: $error');
      }
      return false;
    }
  }

  void _showMessage(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message)),
    );
  }

  String _formatFocal(double value) {
    return value >= 10 ? value.toStringAsFixed(0) : value.toStringAsFixed(1);
  }

  String _formatMegapixels(int pixels) {
    final megapixels = pixels / 1000000.0;
    if (megapixels >= 100) return megapixels.toStringAsFixed(0);
    if (megapixels >= 10) return megapixels.toStringAsFixed(1);
    return megapixels.toStringAsFixed(2);
  }

  String _formatMegabytes(int bytes) {
    final megabytes = bytes / 1000000.0;
    if (megabytes >= 100) return '${megabytes.toStringAsFixed(0)} MB';
    return '${megabytes.toStringAsFixed(1)} MB';
  }

  String _signedDegrees(double value) {
    final magnitude = value.abs();
    if (magnitude < 0.05) return '0.0°';
    final text = magnitude.toStringAsFixed(1);
    return value > 0 ? '+$text°' : '−$text°';
  }
}

class _FramingGridPainter extends CustomPainter {
  const _FramingGridPainter({
    required this.color,
    required this.shadowColor,
  });

  final Color color;
  final Color shadowColor;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    void drawLine(Offset from, Offset to) {
      canvas.drawLine(
        from,
        to,
        Paint()
          ..color = shadowColor
          ..strokeWidth = 2.4
          ..style = PaintingStyle.stroke,
      );
      canvas.drawLine(
        from,
        to,
        Paint()
          ..color = color
          ..strokeWidth = 1.0
          ..style = PaintingStyle.stroke,
      );
    }

    for (final fraction in const [1.0 / 3.0, 2.0 / 3.0]) {
      final x = size.width * fraction;
      drawLine(Offset(x, 0), Offset(x, size.height));
      final y = size.height * fraction;
      drawLine(Offset(0, y), Offset(size.width, y));
    }
  }

  @override
  bool shouldRepaint(covariant _FramingGridPainter oldDelegate) {
    return oldDelegate.color != color || oldDelegate.shadowColor != shadowColor;
  }
}

class _PreviewDiagnostics {
  const _PreviewDiagnostics({
    required this.mode,
    this.gpuName,
    this.gpuBackend,
    this.gpuDeviceType,
    this.gpuDriver,
    this.gpuDriverInfo,
    this.gpuVendorId,
    this.gpuDeviceId,
    this.fallbackReason,
    required this.elapsedMs,
    required this.frameWidth,
    required this.frameHeight,
    required this.sourceWidth,
    required this.sourceHeight,
  });

  factory _PreviewDiagnostics.fromFrame(PreviewFrameResult frame) {
    return _PreviewDiagnostics(
      mode: (frame.mode ?? 'unknown').toLowerCase(),
      gpuName: frame.gpuName,
      gpuBackend: frame.gpuBackend,
      gpuDeviceType: frame.gpuDeviceType,
      gpuDriver: frame.gpuDriver,
      gpuDriverInfo: frame.gpuDriverInfo,
      gpuVendorId: frame.gpuVendorId,
      gpuDeviceId: frame.gpuDeviceId,
      fallbackReason: frame.fallbackReason,
      elapsedMs: frame.elapsedMs,
      frameWidth: frame.width,
      frameHeight: frame.height,
      sourceWidth: frame.sourceWidth,
      sourceHeight: frame.sourceHeight,
    );
  }

  final String mode;
  final String? gpuName;
  final String? gpuBackend;
  final String? gpuDeviceType;
  final String? gpuDriver;
  final String? gpuDriverInfo;
  final int? gpuVendorId;
  final int? gpuDeviceId;
  final String? fallbackReason;
  final int elapsedMs;
  final int frameWidth;
  final int frameHeight;
  final int sourceWidth;
  final int sourceHeight;

  bool get usedGpu => mode == 'gpu';

  bool get needsPrefilter =>
      !usedGpu && fallbackReason == 'the view selects a prefilter level';
}

class _ExportDiagnostics {
  const _ExportDiagnostics({
    this.backend,
    this.gpuName,
    this.gpuBackend,
    this.gpuDeviceType,
    this.gpuDriver,
    this.gpuDriverInfo,
    this.gpuVendorId,
    this.gpuDeviceId,
    this.fallbackReason,
  });

  factory _ExportDiagnostics.fromStatus(ExportStatus status) {
    return _ExportDiagnostics(
      backend: status.backend,
      gpuName: status.gpuName,
      gpuBackend: status.gpuBackend,
      gpuDeviceType: status.gpuDeviceType,
      gpuDriver: status.gpuDriver,
      gpuDriverInfo: status.gpuDriverInfo,
      gpuVendorId: status.gpuVendorId,
      gpuDeviceId: status.gpuDeviceId,
      fallbackReason: status.fallbackReason,
    );
  }

  final String? backend;
  final String? gpuName;
  final String? gpuBackend;
  final String? gpuDeviceType;
  final String? gpuDriver;
  final String? gpuDriverInfo;
  final int? gpuVendorId;
  final int? gpuDeviceId;
  final String? fallbackReason;
}

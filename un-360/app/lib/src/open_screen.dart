import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'editor_screen.dart';
import 'gallery_picker.dart';
import 'rust/api/editor.dart';
import 'rust/api/source.dart';

const _aspectLabels = ['16:9', '4:3', '1:1'];
const _aspectKey = 'aspect';
const _projectionLabels = ['rectilinear', 'cylindrical', 'stereographic'];
const _projectionKey = 'projection';

class OpenScreen extends StatefulWidget {
  const OpenScreen({super.key, required this.preferences});

  final SharedPreferences preferences;

  @override
  State<OpenScreen> createState() => _OpenScreenState();
}

class _OpenScreenState extends State<OpenScreen> {
  String _aspect = '16:9';
  String _projection = 'rectilinear';
  bool _picking = false;
  bool _galleryPicking = false;
  bool _probing = false;
  bool _opening = false;
  String? _filePath;
  String? _fileName;
  SourceSummary? _summary;
  String? _probeError;
  String? _openError;

  bool get _busy => _picking || _galleryPicking || _probing || _opening;

  @override
  void initState() {
    super.initState();
    final stored = widget.preferences.getString(_aspectKey);
    if (stored != null && _aspectLabels.contains(stored)) {
      _aspect = stored;
    }
    final storedProjection = widget.preferences.getString(_projectionKey);
    if (storedProjection != null &&
        _projectionLabels.contains(storedProjection)) {
      _projection = storedProjection;
    }
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    return Scaffold(
      backgroundColor: Colors.transparent,
      body: DecoratedBox(
        decoration: const BoxDecoration(
          gradient: LinearGradient(
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
            colors: [Color(0xFF0C1715), Color(0xFF060A09)],
          ),
        ),
        child: SafeArea(
          child: LayoutBuilder(
            builder: (context, constraints) {
              final wide = constraints.maxWidth >= 900;
              final horizontal = constraints.maxWidth < 600 ? 20.0 : 40.0;
              final sourceCard = _buildSourceCard(scheme, textTheme);
              final actionCard = _buildActionCard(scheme, textTheme);
              return SingleChildScrollView(
                padding: EdgeInsets.symmetric(
                  horizontal: horizontal,
                  vertical: 28,
                ),
                child: Center(
                  child: ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 1120),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        _buildHeader(scheme, textTheme),
                        const SizedBox(height: 26),
                        if (wide)
                          Row(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Expanded(flex: 5, child: sourceCard),
                              const SizedBox(width: 24),
                              Expanded(flex: 4, child: actionCard),
                            ],
                          )
                        else ...[
                          sourceCard,
                          const SizedBox(height: 16),
                          actionCard,
                        ],
                        const SizedBox(height: 22),
                        Text(
                          'JPEG with valid GPano geometry  ·  source ICC honoured  ·  sRGB export',
                          style: textTheme.bodySmall?.copyWith(
                            color: scheme.onSurfaceVariant,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              );
            },
          ),
        ),
      ),
    );
  }

  Widget _buildHeader(ColorScheme scheme, TextTheme textTheme) {
    return Row(
      crossAxisAlignment: CrossAxisAlignment.center,
      children: [
        ClipRRect(
          borderRadius: BorderRadius.circular(18),
          child: Image.asset(
            'assets/un360_icon.png',
            width: 58,
            height: 58,
            fit: BoxFit.cover,
            filterQuality: FilterQuality.medium,
            semanticLabel: 'Un-360 app icon',
          ),
        ),
        const SizedBox(width: 16),
        Expanded(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(
                'Un-360',
                style: textTheme.headlineMedium?.copyWith(
                  fontWeight: FontWeight.w700,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                'Cut a natural, straight frame from a GPano panorama.',
                style: textTheme.bodyLarge?.copyWith(
                  color: scheme.onSurfaceVariant,
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _buildSourceCard(ColorScheme scheme, TextTheme textTheme) {
    final file = _fileName;
    return Container(
      padding: const EdgeInsets.all(24),
      decoration: BoxDecoration(
        color: scheme.surfaceContainerLow,
        borderRadius: BorderRadius.circular(24),
        border: Border.all(color: scheme.outlineVariant.withValues(alpha: 0.35)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(Icons.photo_library_outlined, size: 20, color: scheme.primary),
              const SizedBox(width: 8),
              Text(
                '1  ·  SOURCE',
                style: textTheme.labelLarge?.copyWith(
                  color: scheme.primary,
                  letterSpacing: 1.2,
                  fontWeight: FontWeight.w700,
                ),
              ),
            ],
          ),
          const SizedBox(height: 14),
          Text(
            'Choose an equirectangular JPEG with usable GPano geometry from Files or your gallery. Files without it are rejected rather than guessed at.',
            style: textTheme.bodyMedium?.copyWith(
              color: scheme.onSurfaceVariant,
              height: 1.35,
            ),
          ),
          const SizedBox(height: 18),
          Wrap(
            spacing: 12,
            runSpacing: 12,
            children: [
              FilledButton.icon(
                onPressed: _busy ? null : _pickFile,
                icon: _picking
                    ? const SizedBox(
                        width: 16,
                        height: 16,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.folder_open_outlined),
                label: Text(file == null ? 'Choose JPEG' : 'Choose another JPEG'),
              ),
              OutlinedButton.icon(
                onPressed: _busy ? null : _pickFromGallery,
                icon: _galleryPicking
                    ? const SizedBox(
                        width: 16,
                        height: 16,
                        child: CircularProgressIndicator(strokeWidth: 2),
                      )
                    : const Icon(Icons.photo_library_outlined),
                label: const Text('Choose from gallery'),
              ),
            ],
          ),
          if (file != null) ...[
            const SizedBox(height: 18),
            Container(
              padding: const EdgeInsets.all(14),
              decoration: BoxDecoration(
                color: scheme.surfaceContainerHighest,
                borderRadius: BorderRadius.circular(16),
              ),
              child: Row(
                children: [
                  Icon(Icons.image_outlined, size: 22, color: scheme.primary),
                  const SizedBox(width: 12),
                  Expanded(
                    child: Text(
                      file,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.bodyMedium?.copyWith(
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ],
          if (_probing) ...[
            const SizedBox(height: 18),
            const LinearProgressIndicator(),
            const SizedBox(height: 10),
            Text(
              'Reading metadata, applying the source colour profile and validating GPano geometry…',
              style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
            ),
          ],
          if (_probeError != null) ...[
            const SizedBox(height: 18),
            _buildMessageBox(
              scheme,
              textTheme,
              _probeError!,
              icon: Icons.error_outline,
              isError: true,
            ),
          ],
          if (_summary != null) ...[
            const SizedBox(height: 18),
            _buildSourceSummary(scheme, textTheme, _summary!),
          ],
        ],
      ),
    );
  }

  Widget _buildSourceSummary(
    ColorScheme scheme,
    TextTheme textTheme,
    SourceSummary summary,
  ) {
    final coverage = summary.wrapsLongitude ? 'full spherical wrap' : 'partial coverage';
    final orientation = summary.exifOrientation == 1
        ? 'upright tag'
        : 'EXIF orientation ${summary.exifOrientation} applied';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            _buildChip(scheme, '${summary.sourceW} × ${summary.sourceH} px'),
            _buildChip(scheme, '${_formatNumber(summary.cropW)} × ${_formatNumber(summary.cropH)} crop'),
            _buildChip(scheme, '${_formatNumber(summary.fullW)} × ${_formatNumber(summary.fullH)} full pano'),
          ],
        ),
        const SizedBox(height: 12),
        Text(
          'Equirectangular · $coverage · $orientation',
          style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
        ),
        const SizedBox(height: 6),
        Text(
          'Crop origin ${_formatNumber(summary.left)}, ${_formatNumber(summary.top)} px',
          style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant),
        ),
        if (summary.warnings.isNotEmpty) ...[
          const SizedBox(height: 14),
          ...summary.warnings.map(
            (warning) => Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Icon(Icons.info_outline, size: 16, color: scheme.tertiary),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      warning,
                      style: textTheme.bodySmall?.copyWith(
                        color: scheme.onSurfaceVariant,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
        ],
      ],
    );
  }

  Widget _buildActionCard(ColorScheme scheme, TextTheme textTheme) {
    final canOpen = !_busy && _filePath != null && _summary != null;
    return Container(
      padding: const EdgeInsets.all(24),
      decoration: BoxDecoration(
        color: scheme.surfaceContainerLow,
        borderRadius: BorderRadius.circular(24),
        border: Border.all(color: scheme.outlineVariant.withValues(alpha: 0.35)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Icon(Icons.aspect_ratio, size: 20, color: scheme.primary),
              const SizedBox(width: 8),
              Text(
                '2  ·  FRAME',
                style: textTheme.labelLarge?.copyWith(
                  color: scheme.primary,
                  letterSpacing: 1.2,
                  fontWeight: FontWeight.w700,
                ),
              ),
            ],
          ),
          const SizedBox(height: 14),
          Text(
            'Aspect ratio',
            style: textTheme.titleMedium?.copyWith(fontWeight: FontWeight.w600),
          ),
          const SizedBox(height: 10),
          SegmentedButton<String>(
            segments: const [
              ButtonSegment(value: '16:9', label: Text('16:9')),
              ButtonSegment(value: '4:3', label: Text('4:3')),
              ButtonSegment(value: '1:1', label: Text('1:1')),
            ],
            selected: {_aspect},
            onSelectionChanged: _busy
                ? null
                : (selection) {
                    if (selection.isNotEmpty) {
                      _setAspect(selection.first);
                    }
                  },
            showSelectedIcon: false,
            style: const ButtonStyle(
              visualDensity: VisualDensity.comfortable,
            ),
          ),
          const SizedBox(height: 10),
          Text(
            'The frame shape is fixed for this edit. Change it here by returning to this screen.',
            style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant, height: 1.35),
          ),
          const SizedBox(height: 22),
          Text(
            'Projection',
            style: textTheme.titleMedium?.copyWith(fontWeight: FontWeight.w600),
          ),
          const SizedBox(height: 10),
          SegmentedButton<String>(
            segments: const [
              ButtonSegment(value: 'rectilinear', label: Text('Rectilinear')),
              ButtonSegment(value: 'cylindrical', label: Text('Cylindrical')),
              ButtonSegment(value: 'stereographic', label: Text('Stereo')),
            ],
            selected: {_projection},
            onSelectionChanged: _busy
                ? null
                : (selection) {
                    if (selection.isNotEmpty) {
                      _setProjection(selection.first);
                    }
                  },
            showSelectedIcon: false,
            style: const ButtonStyle(
              visualDensity: VisualDensity.comfortable,
            ),
          ),
          const SizedBox(height: 10),
          Text(
            'Rectilinear is the normal flat-photo projection. Cylindrical uses uniform longitude/latitude spacing for a cropped panoramic strip. Stereographic (Stereo) is a conformal wide-angle projection that stays finite beyond a hemisphere. The projection is fixed for this edit; change it here by returning to this screen.',
            style: textTheme.bodySmall?.copyWith(color: scheme.onSurfaceVariant, height: 1.35),
          ),
          const SizedBox(height: 22),
          FilledButton.icon(
            onPressed: canOpen ? _openEditor : null,
            icon: _opening
                ? const SizedBox(
                    width: 16,
                    height: 16,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : const Icon(Icons.arrow_forward),
            label: const Text('Open editor'),
            style: FilledButton.styleFrom(
              minimumSize: const Size.fromHeight(52),
            ),
          ),
          if (_openError != null) ...[
            const SizedBox(height: 14),
            _buildMessageBox(
              scheme,
              textTheme,
              _openError!,
              icon: Icons.error_outline,
              isError: true,
            ),
          ],
          const SizedBox(height: 18),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Icon(Icons.palette_outlined, size: 18, color: scheme.primary),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  'Colour is managed end to end: the embedded source ICC profile is applied before preview and export, and the flat JPEG is tagged sRGB.',
                  style: textTheme.bodySmall?.copyWith(
                    color: scheme.onSurfaceVariant,
                    height: 1.35,
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildChip(ColorScheme scheme, String label) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: BoxDecoration(
        color: scheme.secondaryContainer,
        borderRadius: BorderRadius.circular(999),
      ),
      child: Text(
        label,
        style: Theme.of(context).textTheme.labelSmall?.copyWith(
          color: scheme.onSecondaryContainer,
          fontWeight: FontWeight.w600,
        ),
      ),
    );
  }

  Widget _buildMessageBox(
    ColorScheme scheme,
    TextTheme textTheme,
    String message, {
    required IconData icon,
    bool isError = false,
  }) {
    final background = isError ? scheme.errorContainer : scheme.surfaceContainerHighest;
    final foreground = isError ? scheme.onErrorContainer : scheme.onSurface;
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(16),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Icon(icon, size: 18, color: foreground),
          const SizedBox(width: 10),
          Expanded(
            child: Text(
              message,
              style: textTheme.bodySmall?.copyWith(color: foreground, height: 1.35),
            ),
          ),
        ],
      ),
    );
  }

  Future<void> _setAspect(String value) async {
    if (_aspect == value) return;
    setState(() {
      _aspect = value;
    });
    await widget.preferences.setString(_aspectKey, value);
  }

  Future<void> _setProjection(String value) async {
    if (_projection == value) return;
    setState(() {
      _projection = value;
    });
    await widget.preferences.setString(_projectionKey, value);
  }

  Future<void> _pickFile() async {
    if (_busy) return;
    setState(() {
      _picking = true;
      _probeError = null;
      _openError = null;
    });
    try {
      final picked = await FilePicker.pickFile(
        type: FileType.custom,
        allowedExtensions: const ['jpg', 'jpeg'],
        dialogTitle: 'Choose a GPano JPEG',
      );
      if (!mounted) return;
      if (picked == null) {
        setState(() {
          _picking = false;
        });
        return;
      }
      final path = picked.path;
      if (path == null) {
        setState(() {
          _picking = false;
          _probeError = 'The picker could not provide a readable local path for this file.';
        });
        return;
      }
      final name = picked.name.isNotEmpty
          ? picked.name
          : path.split(Platform.pathSeparator).last;
      await _acceptPickedFile(path, name);
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _picking = false;
        _probing = false;
        _probeError = 'Could not read the selected file: $error';
      });
    }
  }

  Future<void> _pickFromGallery() async {
    if (_busy) return;
    setState(() {
      _galleryPicking = true;
      _probeError = null;
      _openError = null;
    });
    try {
      final picked = await GalleryPicker.pickImage();
      if (!mounted) return;
      if (picked == null) {
        setState(() {
          _galleryPicking = false;
        });
        return;
      }
      await _acceptPickedFile(picked.path, picked.name);
    } on PlatformException catch (error) {
      if (!mounted) return;
      setState(() {
        _galleryPicking = false;
        _probing = false;
        _probeError = error.message ?? 'Could not read the selected photo.';
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _galleryPicking = false;
        _probing = false;
        _probeError = 'Could not read the selected photo: $error';
      });
    }
  }

  Future<void> _acceptPickedFile(String path, String name) async {
    if (!mounted) return;
    setState(() {
      _picking = false;
      _galleryPicking = false;
      _probing = true;
      _probeError = null;
      _openError = null;
      _filePath = path;
      _fileName = name;
      _summary = null;
    });
    try {
      final result = await probeSource(path: path);
      if (!mounted) return;
      setState(() {
        _probing = false;
        _summary = result.source;
        _probeError = result.error;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _probing = false;
        _probeError = 'Could not read the selected file: $error';
      });
    }
  }

  Future<void> _openEditor() async {
    final path = _filePath;
    final summary = _summary;
    if (_busy || path == null || summary == null) return;
    setState(() {
      _opening = true;
      _openError = null;
    });
    try {
      final opened = await editorOpen(
        path: path,
        aspect: '$_aspect|$_projection',
      );
      if (!mounted) return;
      final state = opened.state;
      final sessionId = opened.sessionId;
      if (opened.error != null || state == null || sessionId == null) {
        setState(() {
          _opening = false;
          _openError = opened.error ?? 'The editor could not open this source.';
        });
        return;
      }
      setState(() {
        _opening = false;
      });
      await Navigator.of(context).push(
        MaterialPageRoute<void>(
          builder: (_) => EditorScreen(
            sessionId: sessionId,
            initialState: state,
            summary: summary,
            sourcePath: path,
            sourceName: _fileName ?? 'Panorama',
            projection: _projection,
          ),
        ),
      );
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _opening = false;
        _openError = 'Could not open the editor: $error';
      });
    }
  }
}

String _formatNumber(double value) {
  if (value.isFinite && value == value.roundToDouble()) {
    return value.round().toString();
  }
  return value.isFinite ? value.toStringAsFixed(1) : '—';
}

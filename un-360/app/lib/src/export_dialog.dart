import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'rust/api/editor.dart';

class ExportOutcome {
  const ExportOutcome({this.status, this.error});

  final ExportStatus? status;
  final String? error;
}

Future<ExportOutcome> showExportProgressDialog(
  BuildContext context,
  int jobId,
) async {
  final outcome = await showDialog<ExportOutcome>(
    context: context,
    barrierDismissible: false,
    builder: (context) => _ExportProgressDialog(jobId: jobId),
  );
  return outcome ?? const ExportOutcome(error: 'The export dialog closed unexpectedly.');
}

class _ExportProgressDialog extends StatefulWidget {
  const _ExportProgressDialog({required this.jobId});

  final int jobId;

  @override
  State<_ExportProgressDialog> createState() => _ExportProgressDialogState();
}

class _ExportProgressDialogState extends State<_ExportProgressDialog> {
  Timer? _timer;
  ExportStatus? _status;
  bool _cancelRequested = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      _poll();
      _timer = Timer.periodic(const Duration(milliseconds: 250), (_) {
        _poll();
      });
    });
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _poll() {
    if (!mounted) return;
    final result = editorExportStatus(jobId: widget.jobId);
    if (!mounted) return;
    if (result.error != null) {
      _finish(ExportOutcome(error: result.error));
      return;
    }
    final status = result.status;
    if (status == null) {
      _finish(const ExportOutcome(error: 'The export job is no longer available.'));
      return;
    }
    setState(() {
      _status = status;
    });
    if (status.done) {
      _finish(ExportOutcome(status: status));
    }
  }

  void _finish(ExportOutcome outcome) {
    _timer?.cancel();
    if (!mounted) return;
    Navigator.of(context).pop(outcome);
  }

  void _requestCancel() {
    if (_cancelRequested) return;
    editorExportCancel(jobId: widget.jobId);
    setState(() {
      _cancelRequested = true;
    });
  }

  double? _progressValue(ExportStatus? status) {
    if (status == null) return null;
    if (status.phase == 'Preparing') return null;
    return status.progress.clamp(0.0, 1.0).toDouble();
  }

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final textTheme = Theme.of(context).textTheme;
    final status = _status;
    final phase = status?.phase ?? 'Preparing';
    return PopScope(
      canPop: false,
      child: AlertDialog(
        title: const Text('Exporting'),
        content: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 360),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Text(
                      phase,
                      style: textTheme.titleSmall?.copyWith(
                        fontWeight: FontWeight.w600,
                      ),
                    ),
                  ),
                  if (status != null)
                    Text(
                      '${(status.progress.clamp(0.0, 1.0) * 100).round()}%',
                      style: textTheme.labelMedium?.copyWith(
                        color: scheme.onSurfaceVariant,
                      ),
                    ),
                ],
              ),
              const SizedBox(height: 14),
              LinearProgressIndicator(value: _progressValue(status)),
              const SizedBox(height: 14),
              if (status != null)
                Text(
                  '${status.width} × ${status.height} px  ·  sRGB JPEG',
                  style: textTheme.bodySmall?.copyWith(
                    color: scheme.onSurfaceVariant,
                  ),
                ),
              const SizedBox(height: 8),
              Text(
                'Full-resolution rendering, colour conversion and metadata rewriting run in the background. Cancelling stops the export before the file is written; the current decode or encode phase may finish first.',
                style: textTheme.bodySmall?.copyWith(
                  color: scheme.onSurfaceVariant,
                  height: 1.35,
                ),
              ),
            ],
          ),
        ),
        actions: [
          TextButton(
            onPressed: _cancelRequested ? null : _requestCancel,
            child: Text(_cancelRequested ? 'Cancelling…' : 'Cancel'),
          ),
        ],
      ),
    );
  }
}

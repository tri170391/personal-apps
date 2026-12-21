using Microsoft.Win32;
using System.Collections.ObjectModel;
using System.Collections.Concurrent;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows;
using System.Windows.Media.Imaging;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace GpanoApp;

public partial class MainWindow : Window
{
    private readonly ObservableCollection<QueueItem> _items = new();
    private readonly List<string> _inputs = new();
    private readonly string _root = AppContext.BaseDirectory;
    private readonly RuntimeManager _runtime = new();
    private readonly string _configDirectory = Path.Combine(AppContext.BaseDirectory, "config");
    private string ConfigPath => Path.Combine(_configDirectory, "gpano.ini");
    private string TemplatePath => Path.Combine(_configDirectory, "template.pto");
    private AppSettings _settings;
    private CancellationTokenSource? _runCts;
    private readonly object _progressLock = new();
    private readonly ConcurrentDictionary<string, double> _jobProgress = new(StringComparer.OrdinalIgnoreCase);
    private int _batchTotal;
    private int _completed, _failed, _active;
    private DateTime _started;
    private readonly DispatcherTimer _etaTimer = new() { Interval = TimeSpan.FromSeconds(1) };
    private TimeSpan _etaRemaining = TimeSpan.Zero;
    private readonly System.Windows.Media.RotateTransform _spinnerRotation = new();

    public MainWindow()
    {
        InitializeComponent();
        ActivitySpinner.RenderTransform = _spinnerRotation;
        ActivitySpinner.RenderTransformOrigin = new Point(0.5, 0.5);
        Directory.CreateDirectory(_configDirectory);
        EnsureConfigFiles();
        _settings = LoadSettings();
        OutputFolderLabel.Text = string.IsNullOrWhiteSpace(_settings.OutputDirectory) ? "Choose output folder" : _settings.OutputDirectory;
        UpdateOutputPreviews();
        UpdateQueueSummary();
        _etaTimer.Tick += (_, _) =>
        {
            if (_runCts == null) return;
            if (_etaRemaining > TimeSpan.Zero) _etaRemaining = TimeSpan.FromSeconds(Math.Max(0, _etaRemaining.TotalSeconds - 1));
            EtaText.Text = "ETA " + FormatEta(_etaRemaining);
        };
        AllowDrop = true;
    }

    private AppSettings LoadSettings()
    {
        try
        {
            if (File.Exists(ConfigPath))
            {
                var values = ParseIni(File.ReadAllLines(ConfigPath));
                var loaded = new AppSettings();
                if (values.TryGetValue("OutputDirectory", out var output)) loaded.OutputDirectory = Environment.ExpandEnvironmentVariables(output.Trim());
                if (values.TryGetValue("Workers", out var workers) && int.TryParse(workers, out var w)) loaded.Workers = w;
                if (values.TryGetValue("ThreadsPerJob", out var threads) && int.TryParse(threads, out var t)) loaded.ThreadsPerJob = t;
                loaded.Workers = Math.Clamp(loaded.Workers, 1, 8);
                loaded.ThreadsPerJob = Math.Clamp(loaded.ThreadsPerJob, 1, 64);
                return loaded;
            }
        }
        catch { }
        return new();
    }

    private void SaveSettings()
    {
        Directory.CreateDirectory(_configDirectory);
        if (!File.Exists(ConfigPath))
        {
            File.WriteAllLines(ConfigPath, new[]
            {
                "; GPano portable settings. Edit while GPano is closed.",
                "; Paths may use environment variables, e.g. %USERPROFILE%\\Pictures\\GPano.",
                "[Paths]",
                $"OutputDirectory={_settings.OutputDirectory}",
                "",
                "[Processing]",
                $"Workers={_settings.Workers}",
                $"ThreadsPerJob={_settings.ThreadsPerJob}",
                ""
            }, new UTF8Encoding(false));
            return;
        }

        // Update only the managed keys. Comments, section order and any
        // user-added settings must survive a save from the Settings page.
        var lines = File.ReadAllLines(ConfigPath).ToList();
        UpdateIniValue(lines, "Paths", "OutputDirectory", _settings.OutputDirectory);
        UpdateIniValue(lines, "Processing", "Workers", _settings.Workers.ToString());
        UpdateIniValue(lines, "Processing", "ThreadsPerJob", _settings.ThreadsPerJob.ToString());
        File.WriteAllLines(ConfigPath, lines, new UTF8Encoding(false));
    }

    private static void UpdateIniValue(List<string> lines, string section, string key, string value)
    {
        var start = -1;
        var end = lines.Count;
        for (var i = 0; i < lines.Count; i++)
        {
            var trimmed = lines[i].Trim();
            if (!trimmed.StartsWith("[") || !trimmed.EndsWith("]")) continue;
            if (start >= 0) { end = i; break; }
            if (trimmed[1..^1].Trim().Equals(section, StringComparison.OrdinalIgnoreCase)) start = i;
        }

        if (start >= 0)
        {
            var found = false;
            for (var i = start + 1; i < end; i++)
            {
                var trimmed = lines[i].Trim();
                if (trimmed.Length == 0 || trimmed.StartsWith(";") || trimmed.StartsWith("#")) continue;
                var separator = trimmed.IndexOf('=');
                if (separator <= 0 || !trimmed[..separator].Trim().Equals(key, StringComparison.OrdinalIgnoreCase)) continue;
                lines[i] = key + "=" + value;
                found = true;
            }
            if (found) return;

            var insertAt = end;
            while (insertAt > start + 1 && string.IsNullOrWhiteSpace(lines[insertAt - 1])) insertAt--;
            lines.Insert(insertAt, key + "=" + value);
            return;
        }

        if (lines.Count > 0 && !string.IsNullOrWhiteSpace(lines[^1])) lines.Add("");
        lines.Add("[" + section + "]");
        lines.Add(key + "=" + value);
    }

    private void AddFiles(IEnumerable<string> paths)
    {
        foreach (var path in paths.Where(File.Exists).Where(p => new[] { ".tif", ".tiff" }.Contains(Path.GetExtension(p), StringComparer.OrdinalIgnoreCase)))
            if (!_inputs.Contains(Path.GetFullPath(path), StringComparer.OrdinalIgnoreCase))
            {
                var full = Path.GetFullPath(path); _inputs.Add(full);
                _items.Add(new QueueItem(Path.GetFileName(full), "Queued"));
            }
        UpdateQueueSummary();
        if (_inputs.Count > 0)
        {
            if (_runCts == null) _ = StartProcessingAsync();
        }
    }

    private void AddPhotos_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFileDialog { Title = "Select source TIFF photos", Filter = "TIFF images (*.tif;*.tiff)|*.tif;*.tiff", Multiselect = true };
        if (dialog.ShowDialog(this) == true) AddFiles(dialog.FileNames);
    }

    private void AddFolder_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFolderDialog { Title = "Select a folder containing TIFF photos", Multiselect = false };
        if (dialog.ShowDialog(this) == true) AddFiles(Directory.EnumerateFiles(dialog.FolderName).Where(p => new[] { ".tif", ".tiff" }.Contains(Path.GetExtension(p), StringComparer.OrdinalIgnoreCase)));
    }

    private void OutputFolder_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new OpenFolderDialog { Title = "Choose output folder", InitialDirectory = Directory.Exists(_settings.OutputDirectory) ? _settings.OutputDirectory : Environment.GetFolderPath(Environment.SpecialFolder.MyPictures) };
        if (dialog.ShowDialog(this) == true) { _settings.OutputDirectory = dialog.FolderName; OutputFolderLabel.Text = _settings.OutputDirectory; SaveSettings(); }
    }


    private async Task StartProcessingAsync()
    {
        if (_runCts != null || _inputs.Count == 0) return;
        var hugin = _runtime.HuginExecutorPath;
        var exif = _runtime.ExifToolPath;
        var template = TemplatePath;
        if (!File.Exists(hugin) || !File.Exists(exif) || !File.Exists(template))
        {
            var missing = new List<string>();
            if (!File.Exists(hugin)) missing.Add("Hugin executor");
            if (!File.Exists(exif)) missing.Add("ExifTool");
            if (!File.Exists(template)) missing.Add("PTO template");
            MessageBox.Show(this, "The processing runtime is incomplete: " + string.Join(", ", missing) + ".\n\nClose GPano Windows and relaunch to retry runtime setup.", "GPano Windows runtime incomplete", MessageBoxButton.OK, MessageBoxImage.Warning);
            return;
        }
        Directory.CreateDirectory(_settings.OutputDirectory);
        var outDir = _settings.OutputDirectory;
        var failedDir = Path.Combine(outDir, "_failed");
        Directory.CreateDirectory(failedDir);
        var batch = _inputs.ToList();
        var duplicateNames = batch.GroupBy(p => Path.GetFileNameWithoutExtension(p), StringComparer.OrdinalIgnoreCase).Where(g => g.Count() > 1).Select(g => g.Key).ToList();
        if (duplicateNames.Count > 0)
        {
            MessageBox.Show(this, "These input files share an output basename and would overwrite/collide:\n" + string.Join("\n", duplicateNames) + "\nRename the files or process them in separate batches.", "Duplicate output names", MessageBoxButton.OK, MessageBoxImage.Warning);
            return;
        }
        var todo = batch.Where(p => !File.Exists(Path.Combine(outDir, Path.GetFileNameWithoutExtension(p) + ".jpg"))).ToList();
        foreach (var p in batch.Except(todo)) SetStatus(p, "Already exists · skipped");
        if (todo.Count == 0)
        {
            PreparationView.Visibility = Visibility.Collapsed;
            ProgressView.Visibility = Visibility.Visible;
            StateText.Text = "Finished";
            CurrentText.Text = "All selected photos already have output files in the destination folder.";
            OverallProgress.IsIndeterminate = false;
            OverallProgress.Value = 100;
            EtaText.Text = "ETA 0:00";
            CancelButton.Visibility = Visibility.Collapsed;
            CloseButton.Visibility = Visibility.Visible;
            UpdateOutputPreviews();
            return;
        }

        PreparationView.Visibility = Visibility.Collapsed;
        ProgressView.Visibility = Visibility.Visible;
        _runCts = new CancellationTokenSource();
        _completed = _failed = _active = 0; _batchTotal = todo.Count; _jobProgress.Clear(); _started = DateTime.UtcNow;
        CancelButton.Visibility = Visibility.Visible;
        CloseButton.Visibility = Visibility.Collapsed;
        StateText.Text = $"0 / {todo.Count} processed"; CurrentText.Text = "Starting panorama workers…"; OverallProgress.Value = 0; OverallProgress.IsIndeterminate = false; StartActivitySpinner();
        _etaRemaining = TimeSpan.Zero; EtaText.Text = "ETA --:--"; _etaTimer.Start();
        Empty1.Text = "Waiting for image…"; Empty2.Text = "Waiting for image…";
        SetPreview(Preview1, Empty1, PreviewName1, null); SetPreview(Preview2, Empty2, PreviewName2, null);
        int workers = Math.Clamp(_settings.Workers, 1, 8), threads = Math.Min(Math.Clamp(_settings.ThreadsPerJob, 1, 64), Math.Max(1, Environment.ProcessorCount / Math.Clamp(_settings.Workers, 1, 8)));
        var next = 0; var tasks = new List<Task>();
        try
        {
            for (int w = 0; w < workers; w++)
            {
                tasks.Add(Task.Run(async () =>
                {
                    while (!_runCts.Token.IsCancellationRequested)
                    {
                        var idx = Interlocked.Increment(ref next) - 1; if (idx >= todo.Count) break;
                        var reserved = false;
                        while (!reserved)
                        {
                            lock (_progressLock)
                            {
                                if (GetAvailableMemoryBytes() >= 5L * 1024 * 1024 * 1024 || _active == 0)
                                { _active++; reserved = true; }
                            }
                            if (!reserved) await Task.Delay(1500, _runCts.Token);
                        }
                        var source = todo[idx]; SetStatus(source, "Preparing");
                        _jobProgress[source] = 0.03; UpdateProgress(todo.Count);
                        try
                        {
                            await ProcessPhotoAsync(source, hugin, exif, template, outDir, failedDir, threads, _runCts.Token);
                            _jobProgress.TryRemove(source, out _); Interlocked.Increment(ref _completed); SetStatus(source, "Complete");
                            Dispatcher.Invoke(UpdateOutputPreviews);
                        }
                        catch (OperationCanceledException) { SetStatus(source, "Cancelled"); }
                        catch (Exception ex) { _jobProgress.TryRemove(source, out _); Interlocked.Increment(ref _failed); SetStatus(source, "Failed"); LogFailure(source, failedDir, ex); }
                        finally { lock (_progressLock) _active--; UpdateProgress(todo.Count); }
                    }
                }, _runCts.Token));
            }
            await Task.WhenAll(tasks);
            StateText.Text = _runCts.IsCancellationRequested ? "Finished · stopped" : _failed == 0 ? "Finished" : $"Finished · {_failed} failure(s)";
            if (!_runCts.IsCancellationRequested && _completed + _failed == todo.Count) OverallProgress.Value = 100;
            CurrentText.Text = $"{_completed} completed · {_failed} failed · {todo.Count - _completed - _failed} not run. Close GPano to exit.";
        }
        catch (OperationCanceledException) { StateText.Text = "Finished · stopped"; CurrentText.Text = "Processing was stopped. Close GPano to exit."; }
        finally
        {
            _etaTimer.Stop();
            StopActivitySpinner();
            _runCts.Dispose(); _runCts = null; CancelButton.Visibility = Visibility.Collapsed;
            EtaText.Text = "ETA 0:00";
            UpdateQueueSummary(); UpdateOutputPreviews();
            CloseButton.Visibility = Visibility.Visible;
        }
    }

    private async Task ProcessPhotoAsync(string source, string hugin, string exif, string template, string outDir, string failedDir, int threads, CancellationToken ct)
    {
        var name = Path.GetFileName(source); var stem = Path.GetFileNameWithoutExtension(source);
        var work = Path.Combine(Path.GetTempPath(), "GPano", Guid.NewGuid().ToString("N")); Directory.CreateDirectory(work);
        var published = false;
        try
        {
            SetStatus(source, "Preparing PTO");
            var pto = Path.Combine(work, "job.pto");
            var lines = await File.ReadAllLinesAsync(template, ct); int imageLines = 0;
            for (int i = 0; i < lines.Length; i++)
            {
                if (Regex.IsMatch(lines[i], @"^i\s"))
                {
                    imageLines++;
                    if (!Regex.IsMatch(lines[i], "n\\\"[^\\\"]*\\\"")) throw new InvalidDataException("Template image entry does not contain a quoted n\"...\" filename.");
                    lines[i] = new Regex("n\\\"[^\\\"]*\\\"").Replace(lines[i], "n\"input.tif\"", 1);
                }
            }
            if (imageLines != 1) throw new InvalidDataException($"Expected exactly one PTO image entry; found {imageLines}.");

            // Match the long-running reference workflow: ask Hugin itself to
            // render JPEG at quality 90. Replace existing directives rather
            // than accumulating duplicate PTO comments across template edits.
            lines = lines.Where(line =>
                !line.TrimStart().StartsWith("#hugin_outputImageType", StringComparison.OrdinalIgnoreCase) &&
                !line.TrimStart().StartsWith("#hugin_outputJPEGQuality", StringComparison.OrdinalIgnoreCase)).ToArray();
            lines = lines.Concat(new[] { "#hugin_outputImageType jpg", "#hugin_outputJPEGQuality 90" }).ToArray();
            await File.WriteAllLinesAsync(pto, lines, new UTF8Encoding(false), ct);
            var staged = Path.Combine(work, "input.tif");
            if (!CreateHardLink(staged, source, IntPtr.Zero)) await CopyInputAsync(source, staged, ct);

            SetStatus(source, "Stitching");
            var prefix = Path.Combine(work, stem);
            SetActivityForJob(source, "Hugin · starting…", 0.05);
            var result = await RunProcessAsync(hugin, new[] { "-s", "-t", threads.ToString(), "-p", prefix, pto }, work, ct, line => UpdateHuginActivity(source, line));
            await File.WriteAllTextAsync(Path.Combine(work, "hugin.log"), result.Output, ct);

            // Hugin's one-image remap can produce the final TIFF successfully, then
            // Enblend exits non-zero because there is nothing to blend. Its output
            // uses a numbered suffix (e.g. DSCF65050000.tif), not stem + extension.
            var candidates = Directory.EnumerateFiles(work, stem + "*")
                .Where(p => new[] { ".jpg", ".jpeg", ".tif", ".tiff" }.Contains(Path.GetExtension(p), StringComparer.OrdinalIgnoreCase))
                .Where(p => new FileInfo(p).Length > 0).ToList();
            var singleImageEnblendNotice = result.Output.Contains("only one input image given", StringComparison.OrdinalIgnoreCase)
                && result.Output.Contains("The output will be the same as the input", StringComparison.OrdinalIgnoreCase);
            if (result.ExitCode != 0 && !(singleImageEnblendNotice && candidates.Count == 1))
                throw new InvalidOperationException($"Full Hugin stitching failed (exit {result.ExitCode}).\n{result.Output}");
            if (candidates.Count != 1) throw new InvalidDataException($"Expected one Hugin image output, found {candidates.Count}: {string.Join(", ", candidates.Select(Path.GetFileName))}");
            var huginOutput = candidates[0]; var ext = Path.GetExtension(huginOutput).ToLowerInvariant();
            SetActivityForJob(source, "Hugin · stitching complete (3/3)", 0.99);
            var final = Path.Combine(work, stem + ".jpg");
            if (ext is not (".jpg" or ".jpeg"))
                throw new InvalidDataException($"Hugin was configured for direct JPEG output but produced '{ext}'. Refusing implicit conversion; check the PTO output directives. Hugin output: {Path.GetFileName(huginOutput)}");
            if (!string.Equals(huginOutput, final, StringComparison.OrdinalIgnoreCase)) File.Copy(huginOutput, final, true);

            if (!File.Exists(final) || new FileInfo(final).Length == 0) throw new InvalidDataException("Final JPEG is missing or empty.");

            SetActivityForJob(source, "Validating GPano metadata…", 0.97);
            await ValidateGpanoAsync(exif, final, work, ct);
            var destination = Path.Combine(outDir, stem + ".jpg");
            if (File.Exists(destination)) throw new IOException("Output already exists: " + destination);
            File.Move(final, destination); published = true;
        }
        catch (Exception ex)
        {
            try { await File.WriteAllTextAsync(Path.Combine(work, "failure.txt"), ex.ToString(), CancellationToken.None); } catch { }
            throw;
        }
        finally
        {
            if (published) { try { Directory.Delete(work, true); } catch { } }
            else if (Directory.Exists(work))
            {
                var safe = Regex.Replace(stem, "[^A-Za-z0-9._-]", "_");
                var target = Path.Combine(failedDir, safe + "-" + DateTime.Now.ToString("yyyyMMdd-HHmmss-fff"));
                try { Directory.Move(work, target); } catch { }
            }
        }
    }

    private static async Task ValidateGpanoAsync(string exif, string jpeg, string work, CancellationToken ct)
    {
        var required = new[]
        {
            "ProjectionType",
            "FullPanoWidthPixels",
            "FullPanoHeightPixels",
            "CroppedAreaImageWidthPixels",
            "CroppedAreaImageHeightPixels",
            "CroppedAreaLeftPixels",
            "CroppedAreaTopPixels"
        };
        var values = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var problems = new List<string>();
        foreach (var tag in required)
        {
            var check = await RunProcessAsync(exif, new[] { "-s3", $"-XMP-GPano:{tag}", jpeg }, work, ct);
            var value = check.Output.Trim();
            if (check.ExitCode != 0 || value.Length == 0) problems.Add("missing " + tag);
            else values[tag] = value;
        }

        if (problems.Count == 0)
        {
            if (!values["ProjectionType"].Equals("equirectangular", StringComparison.OrdinalIgnoreCase))
                problems.Add($"ProjectionType is '{values["ProjectionType"]}', expected 'equirectangular'");

            var dimensions = new Dictionary<string, long>(StringComparer.OrdinalIgnoreCase);
            foreach (var tag in required.Skip(1))
            {
                if (!long.TryParse(values[tag], out var number))
                {
                    problems.Add($"{tag} is not a whole number ('{values[tag]}')");
                    continue;
                }
                if (tag is "FullPanoWidthPixels" or "FullPanoHeightPixels" or "CroppedAreaImageWidthPixels" or "CroppedAreaImageHeightPixels")
                {
                    if (number <= 0) problems.Add($"{tag} must be greater than zero");
                    else dimensions[tag] = number;
                }
                else if (number < 0)
                {
                    problems.Add($"{tag} must not be negative");
                }
                else
                {
                    dimensions[tag] = number;
                }
            }

            if (problems.Count == 0)
            {
                var fullWidth = dimensions["FullPanoWidthPixels"];
                var fullHeight = dimensions["FullPanoHeightPixels"];
                var cropWidth = dimensions["CroppedAreaImageWidthPixels"];
                var cropHeight = dimensions["CroppedAreaImageHeightPixels"];
                var left = dimensions["CroppedAreaLeftPixels"];
                var top = dimensions["CroppedAreaTopPixels"];
                if (cropWidth > fullWidth || left > fullWidth - cropWidth)
                    problems.Add("cropped image width/left position extends outside the full panorama width");
                if (cropHeight > fullHeight || top > fullHeight - cropHeight)
                    problems.Add("cropped image height/top position extends outside the full panorama height");
            }
        }

        if (problems.Count == 0) return;

        var dump = await RunProcessAsync(exif, new[] { "-a", "-G1", "-s", "-XMP", jpeg }, work, ct);
        await File.WriteAllTextAsync(
            Path.Combine(work, "gpano-diagnostic.txt"),
            "Invalid GPano metadata: " + string.Join("; ", problems) + Environment.NewLine + dump.Output,
            ct);
        throw new InvalidDataException("GPano metadata validation failed: " + string.Join("; ", problems));
    }

    private static async Task CopyInputAsync(string source, string target, CancellationToken ct)
    { await using var input = new FileStream(source, FileMode.Open, FileAccess.Read, FileShare.Read, 1024 * 1024, true); await using var output = new FileStream(target, FileMode.CreateNew, FileAccess.Write, FileShare.None, 1024 * 1024, true); await input.CopyToAsync(output, 1024 * 1024, ct); }

    private static async Task<(int ExitCode, string Output)> RunProcessAsync(string exe, IEnumerable<string> args, string cwd, CancellationToken ct, Action<string>? onOutput = null)
    {
        var psi = new ProcessStartInfo(exe) { WorkingDirectory = cwd, UseShellExecute = false, RedirectStandardOutput = true, RedirectStandardError = true, CreateNoWindow = true };
        foreach (var arg in args) psi.ArgumentList.Add(arg);
        using var process = new Process { StartInfo = psi };
        var output = new StringBuilder();
        var exeDir = Path.GetDirectoryName(exe) ?? AppContext.BaseDirectory;
        var runtimeBin = new[] { exeDir, Path.Combine(AppContext.BaseDirectory, "runtime", "hugin", "bin"), Path.Combine(AppContext.BaseDirectory, "runtime", "hugin", "System64") }
            .Where(Directory.Exists).Distinct(StringComparer.OrdinalIgnoreCase);
        psi.Environment["PATH"] = string.Join(Path.PathSeparator, runtimeBin) + Path.PathSeparator + (Environment.GetEnvironmentVariable("PATH") ?? "");
        process.OutputDataReceived += (_, e) => { if (e.Data != null) { lock (output) output.AppendLine(e.Data); onOutput?.Invoke(e.Data); } };
        process.ErrorDataReceived += (_, e) => { if (e.Data != null) { lock (output) output.AppendLine(e.Data); onOutput?.Invoke(e.Data); } };
        if (!process.Start()) throw new InvalidOperationException("Could not start " + exe);
        process.BeginOutputReadLine(); process.BeginErrorReadLine();
        using var registration = ct.Register(() => { try { if (!process.HasExited) process.Kill(true); } catch { } });
        try { await process.WaitForExitAsync(ct); process.WaitForExit(); }
        catch (OperationCanceledException) { try { process.Kill(true); } catch { } throw; }
        return (process.ExitCode, output.ToString());
    }

    private void StartActivitySpinner()
    {
        ActivitySpinner.Visibility = Visibility.Visible;
        var animation = new DoubleAnimation(0, 360, TimeSpan.FromSeconds(1.05))
        {
            RepeatBehavior = RepeatBehavior.Forever
        };
        _spinnerRotation.BeginAnimation(System.Windows.Media.RotateTransform.AngleProperty, animation);
    }

    private void StopActivitySpinner()
    {
        _spinnerRotation.BeginAnimation(System.Windows.Media.RotateTransform.AngleProperty, null);
        ActivitySpinner.Visibility = Visibility.Collapsed;
    }

    private void SetActivityForJob(string source, string message, double fraction)
    {
        _jobProgress.AddOrUpdate(source, fraction, (_, current) => Math.Max(current, fraction));
        Dispatcher.BeginInvoke(new Action(() => CurrentText.Text = $"{Path.GetFileName(source)} · {message}"));
        UpdateProgress(_batchTotal);
    }

    private void UpdateHuginActivity(string source, string line)
    {
        if (string.IsNullOrWhiteSpace(line)) return;
        var lower = line.ToLowerInvariant();
        if (lower.Contains("enblend") || lower.Contains("blending") || lower.Contains("blend"))
            SetActivityForJob(source, "Hugin · blending (2/3)…", 2.0 / 3.0);
        else if (lower.Contains("enfuse") || lower.Contains("fusing") || lower.Contains("fuse"))
            SetActivityForJob(source, "Hugin · fusing exposures (2/3)…", 2.0 / 3.0);
        else if (lower.Contains("nona") || lower.Contains("remap") || lower.Contains("remapping"))
            SetActivityForJob(source, "Hugin · remapping (1/3)…", 1.0 / 3.0);
    }

    private void LogFailure(string source, string failedDir, Exception ex)
    {
        Dispatcher.BeginInvoke(new Action(() => CurrentText.Text = $"{Path.GetFileName(source)}: {ex.Message}"));
        try { Directory.CreateDirectory(failedDir); File.AppendAllText(Path.Combine(failedDir, "GPano-errors.log"), $"[{DateTime.Now:O}] {source}\n{ex}\n\n"); } catch { }
    }

    private void SetStatus(string source, string status)
    {
        Dispatcher.BeginInvoke(new Action(() => { var idx = _inputs.FindIndex(p => string.Equals(p, source, StringComparison.OrdinalIgnoreCase)); if (idx >= 0 && idx < _items.Count) _items[idx].Status = status; }));
    }

    private void UpdateProgress(int total)
    {
        var done = Volatile.Read(ref _completed) + Volatile.Read(ref _failed);
        var inFlight = _jobProgress.Values.Sum();
        var elapsed = DateTime.UtcNow - _started;
        var estimate = done > 0 ? TimeSpan.FromSeconds(elapsed.TotalSeconds / done * Math.Max(0, total - done)) : TimeSpan.Zero;
        Dispatcher.BeginInvoke(new Action(() =>
        {
            OverallProgress.IsIndeterminate = false;
            OverallProgress.Value = total == 0 ? 0 : Math.Min(99.5, 100.0 * (done + inFlight) / total);
            // Completed jobs count as whole units; active jobs contribute their estimated stage fraction.
            // Fractions are stage markers, not measured Hugin percentages.
            _etaRemaining = estimate;
            EtaText.Text = "ETA " + FormatEta(_etaRemaining);
            StateText.Text = $"{done} / {total} processed";
        }));
    }

    private static string FormatEta(TimeSpan value)
        => $"{(int)Math.Max(0, value.TotalMinutes)}:{Math.Max(0, value.Seconds):D2}";

    private void UpdateQueueSummary()
    {
        var completedCount = Directory.Exists(_settings.OutputDirectory)
            ? Directory.EnumerateFiles(_settings.OutputDirectory, "*.jpg").Count()
            : 0;
        QueueText.Text = $"{_inputs.Count} queued";
        SummaryText.Text = $"{completedCount} completed panoramas";
    }

    private void UpdateOutputPreviews()
    {
        var files = Directory.Exists(_settings.OutputDirectory) ? Directory.EnumerateFiles(_settings.OutputDirectory).Where(p => new[] { ".jpg", ".jpeg" }.Contains(Path.GetExtension(p), StringComparer.OrdinalIgnoreCase)).OrderByDescending(File.GetLastWriteTimeUtc).Take(2).ToList() : new();
        var placeholder = _runCts != null ? "Waiting for image…" : "Completed panoramas appear here";
        Empty1.Text = placeholder; Empty2.Text = placeholder;
        SetPreview(Preview1, Empty1, PreviewName1, files.ElementAtOrDefault(0)); SetPreview(Preview2, Empty2, PreviewName2, files.ElementAtOrDefault(1)); UpdateQueueSummary();
    }
    private static void SetPreview(System.Windows.Controls.Image image, System.Windows.Controls.TextBlock empty, System.Windows.Controls.TextBlock fileName, string? path)
    {
        if (path == null) { image.Source = null; fileName.Text = string.Empty; fileName.Visibility = Visibility.Collapsed; empty.Visibility = Visibility.Visible; return; }
        try { fileName.Text = Path.GetFileName(path); fileName.ToolTip = Path.GetFileName(path); fileName.Visibility = Visibility.Visible; var bitmap = new BitmapImage(); bitmap.BeginInit(); bitmap.CacheOption = BitmapCacheOption.OnLoad; bitmap.UriSource = new Uri(path); bitmap.DecodePixelWidth = 1200; bitmap.EndInit(); bitmap.Freeze(); image.Source = bitmap; empty.Visibility = Visibility.Collapsed; }
        catch { image.Source = null; fileName.Text = string.Empty; fileName.Visibility = Visibility.Collapsed; empty.Visibility = Visibility.Visible; }
    }


    private void Settings_Click(object sender, RoutedEventArgs e)
    {
        if (_runCts != null) return;
        WorkersBox.Text = _settings.Workers.ToString();
        ThreadsBox.Text = _settings.ThreadsPerJob.ToString();
        PreparationHome.Visibility = Visibility.Collapsed;
        SettingsPage.Visibility = Visibility.Visible;
    }

    private void SettingsSave_Click(object sender, RoutedEventArgs e)
    {
        if (!int.TryParse(WorkersBox.Text, out var workers) || workers is < 1 or > 8 ||
            !int.TryParse(ThreadsBox.Text, out var threads) || threads is < 1 or > 64)
        {
            MessageBox.Show(this, "Workers must be 1–8 and threads per job must be 1–64.", "Invalid parallelism settings", MessageBoxButton.OK, MessageBoxImage.Warning);
            return;
        }
        _settings.Workers = workers;
        _settings.ThreadsPerJob = threads;
        SaveSettings();
        SettingsPage.Visibility = Visibility.Collapsed;
        PreparationHome.Visibility = Visibility.Visible;
    }

    private void SettingsCancel_Click(object sender, RoutedEventArgs e)
    {
        SettingsPage.Visibility = Visibility.Collapsed;
        PreparationHome.Visibility = Visibility.Visible;
    }

    private void CloseButton_Click(object sender, RoutedEventArgs e) => Close();

    private void Cancel_Click(object sender, RoutedEventArgs e) { _runCts?.Cancel(); StateText.Text = "Stopping…"; CurrentText.Text = "Stopping active jobs and preserving diagnostics…"; }
    private void Window_DragOver(object sender, DragEventArgs e) { e.Effects = e.Data.GetDataPresent(DataFormats.FileDrop) ? DragDropEffects.Copy : DragDropEffects.None; e.Handled = true; }
    private void Window_Drop(object sender, DragEventArgs e) { if (PreparationView.Visibility != Visibility.Visible) return; if (e.Data.GetData(DataFormats.FileDrop) is string[] paths) AddFiles(paths.SelectMany(p => Directory.Exists(p) ? Directory.EnumerateFiles(p) : new[] { p })); }

    private static Dictionary<string, string> ParseIni(IEnumerable<string> lines)
    {
        var result = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var raw in lines)
        {
            var line = raw.Trim();
            if (line.Length == 0 || line.StartsWith(";") || line.StartsWith("#") || line.StartsWith("[")) continue;
            var separator = line.IndexOf('=');
            if (separator <= 0) continue;
            result[line[..separator].Trim()] = line[(separator + 1)..].Trim();
        }
        return result;
    }

    private void EnsureConfigFiles()
    {
        var packagedConfig = Path.Combine(_root, "config");
        var packagedTemplate = Path.Combine(packagedConfig, "template.pto");
        var packagedSettings = Path.Combine(packagedConfig, "gpano.ini");
        if (!File.Exists(TemplatePath))
        {
            if (File.Exists(packagedTemplate)) File.Copy(packagedTemplate, TemplatePath, false);
            else throw new FileNotFoundException("The packaged config/template.pto file is missing.", packagedTemplate);
        }
        if (!File.Exists(ConfigPath))
        {
            if (File.Exists(packagedSettings)) File.Copy(packagedSettings, ConfigPath, false);
            else
            {
                var defaults = new AppSettings();
                File.WriteAllLines(ConfigPath, new[] { "; GPano portable settings", "[Paths]", $"OutputDirectory={defaults.OutputDirectory}", "", "[Processing]", $"Workers={defaults.Workers}", $"ThreadsPerJob={defaults.ThreadsPerJob}" }, new UTF8Encoding(false));
            }
        }
    }

    private static long GetAvailableMemoryBytes()
    {
        var status = new MemoryStatusEx { Length = (uint)Marshal.SizeOf<MemoryStatusEx>() };
        return GlobalMemoryStatusEx(ref status) ? (long)status.AvailablePhysical : long.MaxValue;
    }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)] private struct MemoryStatusEx { public uint Length, MemoryLoad; public ulong TotalPhysical, AvailablePhysical, TotalPageFile, AvailablePageFile, TotalVirtual, AvailableVirtual, AvailableExtendedVirtual; }
    [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)] private static extern bool GlobalMemoryStatusEx(ref MemoryStatusEx buffer);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] private static extern bool CreateHardLink(string fileName, string existingFileName, IntPtr securityAttributes);
}

public sealed class QueueItem : INotifyPropertyChanged
{
    public string Name { get; }
    private string _status;
    public string Status { get => _status; set { _status = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(Status))); } }
    public QueueItem(string name, string status) { Name = name; _status = status; }
    public event PropertyChangedEventHandler? PropertyChanged;
}

public sealed class AppSettings
{
    public string OutputDirectory { get; set; } = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.MyPictures), "GPano");
    public int Workers { get; set; } = 2;
    public int ThreadsPerJob { get; set; } = 12;
}

using System.Buffers;
using System.IO;
using System.IO.Compression;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text.Json;

namespace GpanoApp;

internal sealed record RuntimeProgress(string Message, double? Percent);

internal sealed class RuntimeManager
{
    private readonly string _manifestPath;
    private readonly string _runtimeRoot;
    private readonly string _activeDirectory;
    private readonly string _stagingDirectory;
    private readonly string _previousDirectory;
    private readonly string _markerPath;
    private readonly string _archivePath;

    public RuntimeManager()
    {
        _manifestPath = Path.Combine(AppContext.BaseDirectory, "runtime", "runtime.json");
        // Keep the installed runtime inside the application folder so the whole
        // GPano Windows folder remains movable and portable.
        _runtimeRoot = Path.Combine(AppContext.BaseDirectory, "runtime");
        _activeDirectory = Path.Combine(_runtimeRoot, "active");
        _stagingDirectory = Path.Combine(_runtimeRoot, "staging");
        _previousDirectory = Path.Combine(_runtimeRoot, "previous");
        _markerPath = Path.Combine(_runtimeRoot, "runtime-installed.sha256");
        _archivePath = Path.Combine(_runtimeRoot, "runtime-download.zip");
    }

    public string HuginExecutorPath => Path.Combine(_activeDirectory, "hugin", "bin", "hugin_executor.exe");
    public string ExifToolPath => Path.Combine(_activeDirectory, "exiftool", "exiftool.exe");

    public bool IsInstalled()
    {
        try
        {
            return IsInstalled(ReadManifest());
        }
        catch
        {
            return false;
        }
    }

    public bool IsApplicationFolderWritable()
    {
        try
        {
            EnsureRuntimeRootWritable();
            return true;
        }
        catch
        {
            return false;
        }
    }

    public async Task EnsureInstalledAsync(IProgress<RuntimeProgress>? progress, CancellationToken ct)
    {
        EnsureRuntimeRootWritable();
        CleanupTransient();
        progress?.Report(new RuntimeProgress("Checking GPano Windows runtime…", null));
        var manifest = ReadManifest();
        if (IsInstalled(manifest))
        {
            progress?.Report(new RuntimeProgress("Processing runtime is ready.", 100));
            return;
        }

        try
        {
            DeleteIfExists(_archivePath);
            await DownloadArchiveAsync(manifest, progress, ct);
            ExtractAndValidate(progress);
            Activate(manifest, progress);
        }
        finally
        {
            DeleteIfExists(_archivePath);
        }
    }

    private bool IsInstalled(RuntimeManifest manifest)
    {
        try
        {
            var marker = File.Exists(_markerPath) ? File.ReadAllText(_markerPath).Trim() : string.Empty;
            return marker.Equals(manifest.Sha256, StringComparison.OrdinalIgnoreCase)
                && File.Exists(HuginExecutorPath)
                && File.Exists(ExifToolPath)
                && Directory.Exists(Path.Combine(_activeDirectory, "exiftool", "exiftool_files"));
        }
        catch
        {
            return false;
        }
    }

    private RuntimeManifest ReadManifest()
    {
        if (!File.Exists(_manifestPath))
            throw new FileNotFoundException("The GPano Windows runtime manifest is missing. Build the app through the GitHub Actions workflow.", _manifestPath);

        using var document = JsonDocument.Parse(File.ReadAllText(_manifestPath));
        var root = document.RootElement;
        var version = RequiredString(root, "version");
        var fileId = RequiredString(root, "fileId");
        var sha256 = RequiredString(root, "sha256").ToLowerInvariant();
        if (!root.TryGetProperty("sizeBytes", out var sizeElement) || !sizeElement.TryGetInt64(out var sizeBytes) || sizeBytes <= 0)
            throw new InvalidDataException("The GPano Windows runtime manifest has no valid sizeBytes.");
        if (fileId.StartsWith("REPLACE", StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("This GPano Windows build has no published runtime manifest. Run the GitHub Actions Windows workflow to produce a release build.");
        if (sha256.Length != 64 || sha256.Any(c => !Uri.IsHexDigit(c)))
            throw new InvalidDataException("The GPano Windows runtime manifest has an invalid SHA-256.");
        if (string.IsNullOrWhiteSpace(version))
            throw new InvalidDataException("The GPano Windows runtime manifest has no version.");

        return new RuntimeManifest(version, fileId, sha256, sizeBytes);
    }

    private static string RequiredString(JsonElement root, string name)
    {
        if (!root.TryGetProperty(name, out var element) || element.ValueKind != JsonValueKind.String)
            throw new InvalidDataException($"The GPano Windows runtime manifest is missing '{name}'.");
        return element.GetString()?.Trim() ?? string.Empty;
    }

    private async Task DownloadArchiveAsync(RuntimeManifest manifest, IProgress<RuntimeProgress>? progress, CancellationToken ct)
    {
        progress?.Report(new RuntimeProgress("Downloading processing runtime…", 0));
        using var client = new HttpClient { Timeout = Timeout.InfiniteTimeSpan };
        var uri = new Uri("https://drive.usercontent.google.com/download?id=" +
            Uri.EscapeDataString(manifest.FileId) + "&export=download&confirm=t");
        using var request = new HttpRequestMessage(HttpMethod.Get, uri);
        request.Headers.TryAddWithoutValidation("User-Agent", "GPano-Windows");
        using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, ct);
        if (!response.IsSuccessStatusCode)
        {
            var body = await response.Content.ReadAsStringAsync(ct);
            if (body.Length > 500) body = body[..500];
            throw new InvalidOperationException($"Runtime download failed (HTTP {(int)response.StatusCode}). {body}".Trim());
        }

        await using var input = await response.Content.ReadAsStreamAsync(ct);
        await using var output = new FileStream(_archivePath, FileMode.Create, FileAccess.Write, FileShare.None,
            1024 * 1024, FileOptions.Asynchronous | FileOptions.SequentialScan);
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        var buffer = ArrayPool<byte>.Shared.Rent(1024 * 1024);
        try
        {
            long total = 0;
            var lastPercent = -1;
            int read;
            while ((read = await input.ReadAsync(buffer.AsMemory(0, buffer.Length), ct)) > 0)
            {
                await output.WriteAsync(buffer.AsMemory(0, read), ct);
                hash.AppendData(buffer, 0, read);
                total += read;
                var percent = (int)Math.Min(100, total * 100 / Math.Max(1, manifest.SizeBytes));
                if (percent >= lastPercent + 1)
                {
                    lastPercent = percent;
                    progress?.Report(new RuntimeProgress("Downloading processing runtime…", percent));
                }
            }
            await output.FlushAsync(ct);
            var actualSha256 = Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
            progress?.Report(new RuntimeProgress("Verifying runtime download…", null));
            if (total != manifest.SizeBytes)
                throw new InvalidDataException($"Runtime download size mismatch: expected {manifest.SizeBytes} bytes, got {total}.");
            if (!actualSha256.Equals(manifest.Sha256, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException($"Runtime download checksum mismatch: expected {manifest.Sha256}, got {actualSha256}.");
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(buffer);
        }
    }

    private void ExtractAndValidate(IProgress<RuntimeProgress>? progress)
    {
        if (Directory.Exists(_stagingDirectory)) Directory.Delete(_stagingDirectory, true);
        Directory.CreateDirectory(_stagingDirectory);
        progress?.Report(new RuntimeProgress("Extracting processing runtime…", null));
        var extractionRoot = Path.GetFullPath(_stagingDirectory) + Path.DirectorySeparatorChar;
        using (var archive = ZipFile.OpenRead(_archivePath))
        {
            foreach (var entry in archive.Entries)
            {
                var destination = Path.GetFullPath(Path.Combine(_stagingDirectory, entry.FullName));
                if (!destination.StartsWith(extractionRoot, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("The runtime archive contains an entry outside its extraction directory.");
                if (entry.FullName.EndsWith("/", StringComparison.Ordinal) || entry.FullName.EndsWith("\\", StringComparison.Ordinal))
                {
                    Directory.CreateDirectory(destination);
                    continue;
                }
                Directory.CreateDirectory(Path.GetDirectoryName(destination)!);
                entry.ExtractToFile(destination, true);
            }
        }

        progress?.Report(new RuntimeProgress("Checking processing tools…", null));
        if (!File.Exists(Path.Combine(_stagingDirectory, "hugin", "bin", "hugin_executor.exe")))
            throw new InvalidDataException("The runtime archive does not contain hugin/bin/hugin_executor.exe.");
        if (!File.Exists(Path.Combine(_stagingDirectory, "exiftool", "exiftool.exe")))
            throw new InvalidDataException("The runtime archive does not contain exiftool/exiftool.exe.");
        if (!Directory.Exists(Path.Combine(_stagingDirectory, "exiftool", "exiftool_files")))
            throw new InvalidDataException("The runtime archive does not contain exiftool/exiftool_files.");
    }

    private void Activate(RuntimeManifest manifest, IProgress<RuntimeProgress>? progress)
    {
        progress?.Report(new RuntimeProgress("Activating processing runtime…", null));
        if (Directory.Exists(_previousDirectory)) Directory.Delete(_previousDirectory, true);
        if (Directory.Exists(_activeDirectory)) Directory.Move(_activeDirectory, _previousDirectory);
        try
        {
            Directory.Move(_stagingDirectory, _activeDirectory);
            File.WriteAllText(_markerPath, manifest.Sha256);
        }
        catch
        {
            if (Directory.Exists(_activeDirectory)) Directory.Delete(_activeDirectory, true);
            if (Directory.Exists(_previousDirectory)) Directory.Move(_previousDirectory, _activeDirectory);
            throw;
        }
        if (Directory.Exists(_previousDirectory)) Directory.Delete(_previousDirectory, true);
        progress?.Report(new RuntimeProgress("GPano Windows runtime is ready.", 100));
    }

    private void CleanupTransient()
    {
        if (!Directory.Exists(_activeDirectory) && Directory.Exists(_previousDirectory))
            Directory.Move(_previousDirectory, _activeDirectory);
        else if (Directory.Exists(_previousDirectory))
            Directory.Delete(_previousDirectory, true);
        if (Directory.Exists(_stagingDirectory)) Directory.Delete(_stagingDirectory, true);
        DeleteIfExists(_archivePath);
    }

    private void EnsureRuntimeRootWritable()
    {
        try
        {
            Directory.CreateDirectory(_runtimeRoot);
            var probe = Path.Combine(_runtimeRoot, ".write-test-" + Guid.NewGuid().ToString("N"));
            using (File.Create(probe)) { }
            File.Delete(probe);
        }
        catch (Exception ex) when (ex is UnauthorizedAccessException or IOException)
        {
            throw new InvalidOperationException(
                "GPano Windows cannot write its runtime into the application folder. Keep the application in a writable folder and try again.", ex);
        }
    }

    private static void DeleteIfExists(string path)
    {
        try
        {
            if (File.Exists(path)) File.Delete(path);
        }
        catch
        {
        }
    }

    private sealed record RuntimeManifest(string Version, string FileId, string Sha256, long SizeBytes);
}

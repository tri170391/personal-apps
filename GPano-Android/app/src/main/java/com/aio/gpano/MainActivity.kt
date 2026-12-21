package com.aio.gpano

import android.content.ContentValues
import android.graphics.BitmapFactory
import android.media.MediaScannerConnection
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.MediaStore
import android.provider.DocumentsContract
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddPhotoAlternate
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.automirrored.filled.ListAlt
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.documentfile.provider.DocumentFile
import com.aio.gpano.runtime.RuntimeClient
import com.aio.gpano.runtime.RuntimeManager
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import kotlinx.coroutines.delay
import java.io.File
import kotlin.coroutines.resume
import java.util.concurrent.atomic.AtomicInteger

private val Black = Color(0xFF000000)
private val Panel = Color(0xFF101112)
private val PanelRaised = Color(0xFF17191A)
private val Teal = Color(0xFF35C7B4)
private val Muted = Color(0xFF929A9B)
private val ErrorRed = Color(0xFFFF8A80)
private const val SHARED_ROOT = "/storage/emulated/0/Download/GPano"
private const val PREFS = "gpano_settings"
private const val OUTPUT_TREE = "output_tree_uri"
private const val PREF_THREADS = "processing_threads"
private const val PREF_WORKERS = "concurrent_workers"
private enum class UiPhase { SELECT, PREPARING, PROCESSING, FINISHED }

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { GpanoTheme { RootScreen() } }
    }
}

@Composable
private fun GpanoTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Teal, onPrimary = Color.Black, background = Black,
            onBackground = Color.White, surface = Panel, onSurface = Color.White,
            surfaceVariant = PanelRaised, onSurfaceVariant = Muted, error = ErrorRed
        ), content = content
    )
}

private enum class Gate { CHECKING, MISSING, PERMISSION, MEDIA_PERMISSION, EXTERNAL, STORAGE, DEPENDENCIES, INSTALLING, READY, FAILED }
private data class InputItem(val displayName: String, val sourcePath: String)
private data class OutputPreview(val uri: Uri, val fileName: String)

@Composable
private fun RootScreen() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboardManager.current
    var gate by remember { mutableStateOf(Gate.CHECKING) }
    var message by remember { mutableStateOf("Checking GPano Android runtime…") }
    var detail by remember { mutableStateOf("") }
    var errorDialogDetails by remember { mutableStateOf<String?>(null) }
    var setupBusy by remember { mutableStateOf(false) }
    var inputs by remember { mutableStateOf(listOf<InputItem>()) }
    var outputLines by remember { mutableStateOf(listOf<String>()) }
    var previews by remember { mutableStateOf(listOf<OutputPreview>()) }
    var processing by remember { mutableStateOf(false) }
    var addingFiles by remember { mutableStateOf(false) }
    var addingMessage by remember { mutableStateOf("Checking selected files…") }
    var threads by remember { mutableIntStateOf(3) }
    var workers by remember { mutableIntStateOf(2) }
    var progress by remember { mutableFloatStateOf(0f) }
    var processedCount by remember { mutableIntStateOf(0) }
    var succeededCount by remember { mutableIntStateOf(0) }
    var failedCount by remember { mutableIntStateOf(0) }
    var batchTotal by remember { mutableIntStateOf(0) }
    var batchElapsedSeconds by remember { mutableLongStateOf(0L) }
    var batchWasCancelled by remember { mutableStateOf(false) }
    var elapsedSeconds by remember { mutableLongStateOf(0L) }
    var processingStartedAt by remember { mutableLongStateOf(0L) }
    val prefs = remember { context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE) }
    var outputTree by remember { mutableStateOf(prefs.getString(OUTPUT_TREE, null)?.let(Uri::parse)) }
    LaunchedEffect(Unit) {
        threads = prefs.getInt(PREF_THREADS, 3).coerceIn(2, 8)
        workers = prefs.getInt(PREF_WORKERS, 2).coerceIn(1, 4)
    }
    var outputLabel by remember { mutableStateOf("Download/GPano/Output (default)") }
    var phase by remember { mutableStateOf(UiPhase.SELECT) }
    var prepared by remember { mutableStateOf(false) }
    var prepProgress by remember { mutableFloatStateOf(0f) }
    var prepMessage by remember { mutableStateOf("") }
    var prepJob by remember { mutableStateOf<Job?>(null) }
    var processJob by remember { mutableStateOf<Job?>(null) }

    LaunchedEffect(phase) {
        while (phase == UiPhase.PROCESSING) {
            elapsedSeconds = ((System.currentTimeMillis() - processingStartedAt).coerceAtLeast(0L) / 1000L)
            delay(1000L)
        }
    }

    val mediaPermission = if (Build.VERSION.SDK_INT >= 33) android.Manifest.permission.READ_MEDIA_IMAGES else android.Manifest.permission.READ_EXTERNAL_STORAGE

    fun recheck() {
        scope.launch {
            setupBusy = true
            gate = Gate.INSTALLING
            message = "Preparing GPano Android Debian runtime…"
            try {
                if (context.checkSelfPermission(mediaPermission) != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                    gate = Gate.MEDIA_PERMISSION
                    message = "Image access is required"
                    detail = "Allow image access so GPano Android can read selected TIFFs and publish JPEGs."
                    return@launch
                }
                val runtime = RuntimeManager(context)
                if (!runtime.isInstalled()) {
                    detail = "Downloading Debian ARM64 runtime…"
                    runtime.install { line ->
                        outputLines = outputLines + line
                        scope.launch(Dispatchers.Main.immediate) { detail = line }
                    }
                }
                detail = "Checking Hugin, Nona and Enblend…"
                val result = RuntimeClient.run(context, """
                    set -eu
                    for tool in hugin_executor nona enblend; do
                      command -v "${'$'}tool" >/dev/null 2>&1 || { echo "Missing required command: ${'$'}tool"; exit 31; }
                    done
                    mkdir -p "${'$'}HOME/.gpano"
                    if [ ! -s "${'$'}HOME/.gpano/template.pto" ] || ! grep -Fq '#hugin_outputImageType jpg' "${'$'}HOME/.gpano/template.pto" || ! grep -Fq '#hugin_outputJPEGQuality 90' "${'$'}HOME/.gpano/template.pto"; then
                      cp -f /opt/aio-gpano/template.pto "${'$'}HOME/.gpano/template.pto"
                    fi
                    echo GPANO_VERIFY_OK
                """.trimIndent(), label = "GPano Android runtime verification", timeoutMs = 120000)
                detail = result.summary()
                if (result.ok && result.stdout.contains("GPANO_VERIFY_OK")) {
                    gate = Gate.READY
                    message = "GPano Android runtime ready"
                } else {
                    gate = Gate.FAILED
                    message = "GPano Android runtime verification failed"
                    errorDialogDetails = "GPano Android backend verification failed\n\n${result.summary()}"
                }
            } catch (e: Exception) {
                gate = Gate.FAILED
                message = "Could not prepare GPano Android runtime"
                detail = e.stackTraceToString()
                errorDialogDetails = "GPano Android runtime setup failed\n\n$detail"
            } finally { setupBusy = false }
        }
    }

    val requestMediaPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) recheck() else { gate = Gate.MEDIA_PERMISSION; detail = "Image access is needed to read inputs and publish previews." }
    }
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) { RuntimeManager(context).cleanTempWorkspaceOnStartup() }
        recheck()
    }

    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) {
            addingFiles = true
            addingMessage = "Resolving file locations and checking for duplicates…"
            scope.launch {
                try {
                    val existingPaths = inputs.map { normalizePath(it.sourcePath) }.toMutableSet()
                    val accepted = mutableListOf<InputItem>()
                    val rejected = mutableListOf<String>()
                    withContext(Dispatchers.IO) {
                        uris.forEach { uri ->
                            currentCoroutineContext().ensureActive()
                            val name = queryDisplayName(context, uri) ?: "input.tif"
                            if (!name.lowercase().endsWith(".tif") && !name.lowercase().endsWith(".tiff")) {
                                rejected += "$name: not a TIFF file"
                            } else {
                                runCatching { context.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
                                val path = resolveSharedStoragePath(context, uri)
                                if (path == null) rejected += "$name: no direct shared-storage path; cloud/app-private files aren't supported without copying"
                                else {
                                    val key = normalizePath(path)
                                    if (!existingPaths.add(key)) rejected += "$name: duplicate skipped"
                                    else accepted += InputItem(name, path)
                                }
                            }
                        }
                    }
                    inputs = inputs + accepted
                    if (accepted.isNotEmpty()) prepared = false
                    outputLines = outputLines + "Added ${accepted.size} file(s) · ${rejected.count { it.contains("duplicate skipped") }} duplicate(s) skipped" +
                        if (rejected.any { !it.contains("duplicate skipped") }) " · ${rejected.filterNot { it.contains("duplicate skipped") }.size} unsupported file(s)" else ""
                    if (rejected.isNotEmpty()) outputLines = outputLines + rejected.take(8)
                } catch (e: CancellationException) {
                    outputLines = outputLines + "File selection cancelled"
                } catch (e: Exception) {
                    outputLines = outputLines + "Could not add files: ${e.message}"
                } finally { addingFiles = false }
            }
        }
    }
    val pickOutput = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            val localPath = localFilesystemPathForTree(uri)
            if (localPath == null) {
                outputLines = outputLines + "Output folder rejected: choose a local device-storage folder. Cloud and other SAF-only locations are not supported."
            } else {
                runCatching { context.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION) }
                outputTree = uri
                prefs.edit().putString(OUTPUT_TREE, uri.toString()).apply()
                outputLabel = localPath
                outputLines = outputLines + "Output folder selected: $localPath"
            }
        }
    }

    LaunchedEffect(outputTree) {
        outputLabel = outputTree?.let { runCatching { DocumentFile.fromTreeUri(context, it)?.name }.getOrNull() ?: "Selected folder" }
            ?: "Download/GPano/Output (default)"
    }

    fun startProcessing() {
                    processingStartedAt = System.currentTimeMillis()
                    elapsedSeconds = 0L
                    processedCount = 0
                    succeededCount = 0
                    failedCount = 0
                    batchTotal = inputs.size
                    batchElapsedSeconds = 0L
                    batchWasCancelled = false
                    phase = UiPhase.PROCESSING
                    processJob = scope.launch {
                        processing = true; progress = 0f; processedCount = 0; succeededCount = 0; failedCount = 0
                        elapsedSeconds = 0L; processingStartedAt = System.currentTimeMillis(); previews = emptyList()
                        val work = inputs.toList(); val completed = AtomicInteger(0)
                        val failures = java.util.Collections.synchronizedList(mutableListOf<String>())
                        try {
                            outputLines = outputLines + "Launching one PRoot session for ${work.size} jobs (concurrency $workers)…"
                            processBatch(context, work, threads, workers, outputTree) { index, result ->
                                val item = work[index]
                                val n = completed.incrementAndGet()
                                progress = n.toFloat() / work.size
                                processedCount = n
                                if (result.first) succeededCount++ else failedCount++
                                val previewUri = result.third
                                if (previewUri != null) {
                                    previews = (listOf(OutputPreview(previewUri, item.displayName.substringBeforeLast('.', item.displayName) + ".jpg")) + previews).take(2)
                                }
                                if (result.first) {
                                    outputLines = outputLines + "Finished: ${item.displayName} · ${result.second.lineSequence().firstOrNull().orEmpty()}"
                                } else {
                                    val diagnostic = "GPano processing failed\nFile: ${item.displayName}\nSource: ${item.sourcePath}\n\n${result.second}"
                                    failures.add(diagnostic)
                                    outputLines = outputLines + "Failed: ${item.displayName} · ${result.second.lineSequence().firstOrNull().orEmpty()}"
                                }
                            }
                            if (batchWasCancelled) {
                                outputLines = outputLines + "Processing stopped. Completed outputs were kept."
                            } else {
                                outputLines = outputLines + "Batch complete"
                                if (failures.isNotEmpty()) {
                                    errorDialogDetails = failures.joinToString("\n\n==============================\n\n")
                                }
                            }
                        } catch (e: CancellationException) {
                            batchWasCancelled = true
                            outputLines = outputLines + "Processing stopped. Completed outputs were kept."
                        } catch (e: Exception) {
                            val diagnostic = "GPano batch processing exception\n\n${e.stackTraceToString()}"
                            errorDialogDetails = diagnostic
                            outputLines = outputLines + "Processing error: ${e.message ?: e::class.java.simpleName}"
                        } finally {
                            batchElapsedSeconds = ((System.currentTimeMillis() - processingStartedAt).coerceAtLeast(0L) / 1000L)
                            processing = false
                            phase = UiPhase.FINISHED
                            processJob = null
                        }
                    }
    }

    fun prepareBatch() {
        if (inputs.isEmpty() || prepJob?.isActive == true) return
        phase = UiPhase.PREPARING
        prepProgress = 0f
        prepJob = scope.launch {
            try {
                val batch = inputs.toList()
                prepMessage = "Checking direct file access in GPano Android runtime…"
                val checkScript = """
                    set -eu
                    for src in "${'$'}@"; do
                      [ -f "${'$'}src" ] && [ -r "${'$'}src" ] || { echo "Cannot read selected TIFF directly: ${'$'}src"; exit 51; }
                    done
                    echo GPANO_INPUTS_READY
                """.trimIndent()
                val result = RuntimeClient.run(context, checkScript, batch.map { it.sourcePath }.toTypedArray(), "Check GPano input files", timeoutMs = 120000)
                if (!result.ok || !result.stdout.contains("GPANO_INPUTS_READY")) error(result.summary())
                prepProgress = 1f
                prepared = true
                prepMessage = "Batch prepared — original TIFFs will be read directly"
                outputLines = outputLines + "Prepared ${batch.size} TIFF file(s) without copying. Ready to run."
                outputLines = outputLines + "Starting processing…"
                startProcessing()
            } catch (e: CancellationException) {
                prepMessage = "Preparation cancelled"
                outputLines = outputLines + "Batch preparation cancelled"
                phase = UiPhase.SELECT
            } catch (e: Exception) {
                prepMessage = "Preparation failed: ${e.message}"
                outputLines = outputLines + prepMessage
                errorDialogDetails = "GPano batch preparation failed\n\n${e.stackTraceToString()}"
                phase = UiPhase.SELECT
            }
        }
    }

    fun cancelProcessing() {
        val job = processJob
        if (job == null || !job.isActive) return
        batchWasCancelled = true
        outputLines = outputLines + "Cancel requested…"
        scope.launch {
            if (!job.isActive) return@launch
            val stopResult = runCatching {
                val activeDir = File(context.filesDir, "temp/active").absolutePath
                RuntimeClient.run(
                    context,
                    buildCancelScript(),
                    arrayOf(activeDir),
                    label = "Cancel GPano jobs",
                    timeoutMs = 30000
                )
            }
            // The normal path lets the scheduler observe the cancel flag and exit after its
            // current jobs stop, so processBatch can finish publishing and run cleanup safely.
            // Only fall back to cancelling the coroutine if the guest stop command failed.
            if (stopResult.getOrNull()?.ok != true) job.cancel()
        }
    }

    Box(Modifier.fillMaxSize()) {
    when (gate) {
        Gate.CHECKING, Gate.MISSING, Gate.PERMISSION, Gate.MEDIA_PERMISSION, Gate.EXTERNAL, Gate.STORAGE, Gate.DEPENDENCIES, Gate.INSTALLING, Gate.FAILED -> {
            SetupScreen(
                gate = gate, message = message, detail = detail, busy = setupBusy,
                onRequestMedia = { requestMediaPermission.launch(mediaPermission) },
                onRetry = ::recheck
            )
        }
        Gate.READY -> when (phase) {
            UiPhase.SELECT -> BatchScreen(
                inputs = inputs, logs = outputLines, processing = false, progress = progress, threads = threads, workers = workers,
                onAdd = { pickFiles.launch(arrayOf("image/tiff", "image/tif", "image/*")) },
                onClear = { inputs = emptyList(); outputLines = emptyList(); previews = emptyList(); progress = 0f; prepared = false },
                onThreads = { threads = it; prefs.edit().putInt(PREF_THREADS, it).apply() },
                onWorkers = { workers = it; prefs.edit().putInt(PREF_WORKERS, it).apply() },
                onProcess = {
                    val collisions = inputs.groupBy { it.displayName.substringBeforeLast('.', it.displayName).lowercase() }.filterValues { it.size > 1 }.keys
                    if (collisions.isNotEmpty()) {
                        outputLines = outputLines + "Duplicate output basenames: ${collisions.joinToString()}. Rename files or split this batch."
                    } else prepareBatch()
                },
                outputLabel = outputLabel, prepared = prepared, onChooseOutput = { pickOutput.launch(outputTree) },
                onRemove = { item -> inputs = inputs - item; prepared = false }
            )
            UiPhase.PREPARING -> PreparationProgress(prepMessage, prepProgress, onCancel = { prepJob?.cancel() })
            UiPhase.PROCESSING -> ProcessingScreen(inputs.size, processedCount, progress, elapsedSeconds, outputLines, previews, onCancel = ::cancelProcessing)
            UiPhase.FINISHED -> FinishedScreen(
                total = batchTotal, succeeded = succeededCount, failed = failedCount,
                elapsedSeconds = batchElapsedSeconds, cancelled = batchWasCancelled,
                logs = outputLines, previews = previews,
                onNewBatch = {
                    inputs = emptyList(); outputLines = emptyList(); previews = emptyList()
                    prepared = false; progress = 0f; processedCount = 0
                    succeededCount = 0; failedCount = 0; batchTotal = 0
                    batchElapsedSeconds = 0L; batchWasCancelled = false
                    phase = UiPhase.SELECT
                }
            )
        }
    }
    if (addingFiles) Dialog(onDismissRequest = {}, properties = DialogProperties(dismissOnBackPress = false, dismissOnClickOutside = false, usePlatformDefaultWidth = false)) {
        Box(Modifier.fillMaxSize().background(Color(0x99000000)), contentAlignment = Alignment.Center) {
            Column(Modifier.width(360.dp).background(Panel, RoundedCornerShape(16.dp)).padding(28.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp)) {
                CircularProgressIndicator(color = Teal)
                Text("Adding files", color = Color.White, style = MaterialTheme.typography.titleLarge)
                Text(addingMessage, color = Muted, textAlign = TextAlign.Center)
                Text("GPano is resolving file paths and removing duplicates. Large TIFF files are not being copied.", color = Muted, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
            }
        }
    }
    errorDialogDetails?.let { diagnostic ->
        ReadOnlyTextDialog(
            title = "GPano error details",
            content = diagnostic,
            copyLabel = "Copy details",
            onDismiss = { errorDialogDetails = null }
        )
    }
    }
}

@Composable
private fun SetupScreen(
    gate: Gate, message: String, detail: String, busy: Boolean,
    onRequestMedia: () -> Unit, onRetry: () -> Unit
) {
    Box(Modifier.fillMaxSize().background(Black).padding(24.dp), contentAlignment = Alignment.Center) {
        Column(Modifier.fillMaxWidth(.76f).background(Panel, RoundedCornerShape(18.dp)).padding(28.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(13.dp)) {
            Text("GPano Android", color = Color.White, style = MaterialTheme.typography.headlineLarge, fontWeight = FontWeight.Bold)
            Text("DEBIAN ARM64 · PROOT BACKEND", color = Teal, style = MaterialTheme.typography.labelLarge)
            Text(message, color = Color.White, style = MaterialTheme.typography.titleMedium, textAlign = TextAlign.Center)
            if (busy || gate == Gate.CHECKING || gate == Gate.INSTALLING) LinearProgressIndicator(Modifier.fillMaxWidth(), color = Teal)
            if (gate == Gate.MEDIA_PERMISSION) Button(onClick = onRequestMedia) { Text("Allow image access") }
            if (gate == Gate.FAILED) OutlinedButton(onClick = onRetry) { Text("Retry runtime setup") }
            if (detail.isNotBlank()) Text(detail, color = if (gate == Gate.FAILED) ErrorRed else Muted,
                style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center, maxLines = 12)
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun BatchScreen(
    inputs: List<InputItem>, logs: List<String>, processing: Boolean, progress: Float, threads: Int, workers: Int,
    onAdd: () -> Unit, onClear: () -> Unit, onThreads: (Int) -> Unit, onWorkers: (Int) -> Unit, onProcess: () -> Unit,
    outputLabel: String, prepared: Boolean, onChooseOutput: () -> Unit, onRemove: (InputItem) -> Unit
) {
    Scaffold(containerColor = Black, topBar = {
        TopAppBar(title = { Column {
            Text("GPano", fontWeight = FontWeight.Bold)
            Text("PREPARE AND RUN", color = Teal, style = MaterialTheme.typography.labelSmall)
        } }, colors = TopAppBarDefaults.topAppBarColors(containerColor = Black))
    }) { padding ->
        Row(Modifier.fillMaxSize().padding(padding).padding(20.dp), horizontalArrangement = Arrangement.spacedBy(18.dp)) {
            Column(Modifier.weight(1.5f).fillMaxHeight(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Prepare and run a panorama batch", color = Color.White, style = MaterialTheme.typography.headlineSmall)
                Text("Selected TIFFs are used at their original shared-storage paths. GPano does not copy large input files.", color = Muted)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = onAdd, enabled = !processing) { Icon(Icons.Default.AddPhotoAlternate, null); Spacer(Modifier.width(7.dp)); Text("Add photos") }
                    OutlinedButton(onClick = onChooseOutput, enabled = !processing) { Icon(Icons.Default.FolderOpen, null); Spacer(Modifier.width(7.dp)); Text("Output folder") }
                }
                Text("Save outputs to: $outputLabel", color = Teal, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text("${inputs.size} input files", color = Color.White, fontWeight = FontWeight.SemiBold)
                Column(Modifier.weight(1f).fillMaxWidth().background(Panel, RoundedCornerShape(12.dp)).padding(10.dp)) {
                    Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text("#", color = Muted, style = MaterialTheme.typography.labelSmall, modifier = Modifier.width(42.dp))
                        Text("FILE NAME", color = Muted, style = MaterialTheme.typography.labelSmall, modifier = Modifier.weight(1f))
                        Text("ACTION", color = Muted, style = MaterialTheme.typography.labelSmall, modifier = Modifier.width(112.dp), textAlign = TextAlign.Center)
                    }
                    HorizontalDivider(color = Color(0xFF303536))
                    LazyColumn(Modifier.weight(1f).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        items(inputs, key = { it.sourcePath }) { item ->
                            val rowNumber = inputs.indexOf(item) + 1
                            Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 5.dp), verticalAlignment = Alignment.CenterVertically) {
                                Text(rowNumber.toString().padStart(2, '0'), color = Muted, style = MaterialTheme.typography.labelMedium, modifier = Modifier.width(42.dp))
                                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                                    Icon(Icons.Default.AddPhotoAlternate, contentDescription = "TIFF image", tint = Teal, modifier = Modifier.size(19.dp))
                                    Text(if (item.displayName.length > 38) "…${item.displayName.takeLast(37)}" else item.displayName,
                                        color = Color.White, maxLines = 1, softWrap = false, modifier = Modifier.weight(1f),
                                        style = MaterialTheme.typography.bodyMedium)
                                }
                                OutlinedButton(onClick = { onRemove(item) }, contentPadding = PaddingValues(horizontal = 9.dp, vertical = 5.dp),
                                    modifier = Modifier.width(112.dp), colors = ButtonDefaults.outlinedButtonColors(contentColor = ErrorRed)) {
                                    Icon(Icons.Default.Delete, contentDescription = null, modifier = Modifier.size(15.dp))
                                    Spacer(Modifier.width(5.dp)); Text("Remove", style = MaterialTheme.typography.labelMedium)
                                }
                            }
                            HorizontalDivider(color = Color(0xFF25292A))
                        }
                        if (inputs.isEmpty()) item { Text("No photos selected yet", color = Muted, modifier = Modifier.padding(14.dp)) }
                    }
                }
                Text(logs.takeLast(2).joinToString(" · "), color = Muted, style = MaterialTheme.typography.labelSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Column(Modifier.width(300.dp).fillMaxHeight().background(Panel, RoundedCornerShape(14.dp)).padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("PROCESSING SETTINGS", color = Teal, fontWeight = FontWeight.SemiBold)
                Text("CONCURRENT JOBS · $workers", color = Color.White, style = MaterialTheme.typography.labelSmall)
                Slider(value = workers.toFloat(), onValueChange = { onWorkers(it.toInt().coerceIn(1, 4)) }, valueRange = 1f..4f, steps = 2, enabled = !processing)
                Text("HUGIN THREADS PER JOB · $threads", color = Color.White, style = MaterialTheme.typography.labelSmall)
                Slider(value = threads.toFloat(), onValueChange = { onThreads(it.toInt().coerceIn(2, 8)) }, valueRange = 2f..8f, steps = 5, enabled = !processing)
                Text("JPEG QUALITY · FIXED AT 90 (CLI DEFAULT)", color = Muted, style = MaterialTheme.typography.labelSmall)
                HorizontalDivider(color = Color(0xFF303536))
                Button(onClick = onProcess, enabled = inputs.isNotEmpty() && !processing, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Default.PlayArrow, null)
                    Spacer(Modifier.width(7.dp)); Text("Prepare and Run")
                }
                OutlinedButton(onClick = onClear, enabled = inputs.isNotEmpty() && !processing, modifier = Modifier.fillMaxWidth()) { Text("Clear batch") }
            }
        }
    }
}

@Composable
private fun PreparationProgress(label: String, progress: Float, onCancel: () -> Unit) {
    Box(Modifier.fillMaxSize().background(Black), contentAlignment = Alignment.Center) {
        Column(Modifier.width(520.dp).background(Panel, RoundedCornerShape(16.dp)).padding(26.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Text("Preparing batch", color = Color.White, style = MaterialTheme.typography.headlineSmall)
            Text(label, color = Muted)
            LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth(), color = Teal)
            Text("${(progress * 100).toInt()}%", color = Teal)
            OutlinedButton(onClick = onCancel) { Text("Cancel preparation") }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ProcessingScreen(total: Int, completed: Int, progress: Float, elapsedSeconds: Long, logs: List<String>, previews: List<OutputPreview>, onCancel: () -> Unit) {
    var showActivity by remember { mutableStateOf(false) }
    if (showActivity) {
        ReadOnlyTextDialog(
            title = "File activity",
            content = logs.joinToString("\n"),
            copyLabel = "Copy activity",
            onDismiss = { showActivity = false }
        )
    }
    Scaffold(containerColor = Black, topBar = {
        TopAppBar(title = { Column { Text("GPano", fontWeight = FontWeight.Bold); Text("PROCESSING BATCH", color = Teal, style = MaterialTheme.typography.labelSmall) } },
            actions = {
                TextButton(onClick = { showActivity = true }) { Icon(Icons.AutoMirrored.Filled.ListAlt, null); Spacer(Modifier.width(5.dp)); Text("Activity") }
                TextButton(onClick = onCancel) { Icon(Icons.Default.Stop, null, tint = ErrorRed); Spacer(Modifier.width(5.dp)); Text("Cancel", color = ErrorRed) }
            }, colors = TopAppBarDefaults.topAppBarColors(containerColor = Black))
    }) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).padding(horizontal = 18.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("Output previews", color = Color.White, style = MaterialTheme.typography.titleLarge)
            Row(Modifier.weight(1f).fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                repeat(2) { index ->
                    val preview = previews.getOrNull(index)
                    Column(Modifier.weight(1f).fillMaxHeight(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(preview?.fileName ?: "Waiting for output", color = if (preview == null) Muted else Color.White,
                            style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Preview(preview?.uri, Modifier.weight(1f).fillMaxWidth())
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(28.dp), color = Teal, strokeWidth = 3.dp)
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                    Text("Processing images…", color = Color.White, style = MaterialTheme.typography.titleSmall)
                    LinearProgressIndicator(progress = { progress }, modifier = Modifier.fillMaxWidth(), color = Teal)
                    Text("$completed / $total files processed  ·  ${(progress * 100).toInt()}%", color = Muted, style = MaterialTheme.typography.labelMedium)
                }
                Column(horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("Elapsed", color = Muted, style = MaterialTheme.typography.labelSmall)
                    Text(formatDuration(elapsedSeconds), color = Color.White, style = MaterialTheme.typography.labelMedium)
                    Text("ETA", color = Muted, style = MaterialTheme.typography.labelSmall)
                    val eta = if (completed > 0 && completed < total) (elapsedSeconds * (total - completed).toDouble() / completed).toLong() else null
                    Text(if (completed >= total) "—" else eta?.let(::formatDuration) ?: "Calculating…", color = Teal, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
    }
}

@Composable
private fun FinishedScreen(
    total: Int,
    succeeded: Int,
    failed: Int,
    elapsedSeconds: Long,
    cancelled: Boolean,
    logs: List<String>,
    previews: List<OutputPreview>,
    onNewBatch: () -> Unit
) {
    var showActivity by remember { mutableStateOf(false) }
    if (showActivity) {
        ReadOnlyTextDialog(
            title = "File activity",
            content = logs.joinToString("\n"),
            copyLabel = "Copy activity",
            onDismiss = { showActivity = false }
        )
    }
    Column(Modifier.fillMaxSize().background(Black).padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(if (cancelled) "Batch stopped" else "Batch completed", color = Color.White, style = MaterialTheme.typography.headlineSmall)
                Text(if (cancelled) "Processing was cancelled; completed outputs were kept." else "Processing run summary", color = Muted, style = MaterialTheme.typography.bodySmall)
            }
            TextButton(onClick = { showActivity = true }) {
                Icon(Icons.AutoMirrored.Filled.ListAlt, contentDescription = null)
                Spacer(Modifier.width(5.dp))
                Text("Activity")
            }
        }
        Card(colors = CardDefaults.cardColors(containerColor = Panel), modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Run summary", color = Teal, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    SummaryMetric("Processed / total", "${succeeded + failed} / $total", Modifier.weight(1f))
                    SummaryMetric("Successful", succeeded.toString(), Modifier.weight(1f))
                    SummaryMetric("Failed", failed.toString(), Modifier.weight(1f))
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("Total files", color = Muted)
                    Text(total.toString(), color = Color.White, fontWeight = FontWeight.Medium)
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Text("Time taken", color = Muted)
                    Text(formatDuration(elapsedSeconds), color = Color.White, fontWeight = FontWeight.Medium)
                }
            }
        }
        Text("Latest output previews", color = Color.White, style = MaterialTheme.typography.titleMedium)
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Preview(previews.getOrNull(0)?.uri, Modifier.weight(1f).fillMaxHeight())
            Preview(previews.getOrNull(1)?.uri, Modifier.weight(1f).fillMaxHeight())
        }
        Button(onClick = onNewBatch, modifier = Modifier.fillMaxWidth()) { Text("New batch") }
    }
}

@Composable
private fun SummaryMetric(label: String, value: String, modifier: Modifier = Modifier) {
    Column(modifier.background(PanelRaised, RoundedCornerShape(10.dp)).padding(10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        Text(value, color = Color.White, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        Text(label, color = Muted, style = MaterialTheme.typography.labelSmall)
    }
}

@Composable
private fun ReadOnlyTextDialog(
    title: String,
    content: String,
    copyLabel: String,
    onDismiss: () -> Unit
) {
    val clipboard = LocalClipboardManager.current
    var copied by remember(content) { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title, color = Color.White) },
        text = {
            Column(Modifier.fillMaxWidth().heightIn(max = 440.dp).verticalScroll(rememberScrollState())) {
                SelectionContainer {
                    Text(content.ifBlank { "No activity recorded." }, color = Muted, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                clipboard.setText(AnnotatedString(content))
                copied = true
            }) {
                Icon(Icons.Default.ContentCopy, contentDescription = null)
                Spacer(Modifier.width(6.dp))
                Text(if (copied) "Copied" else copyLabel)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Close") } },
        containerColor = Panel
    )
}

private fun queryDisplayName(context: android.content.Context, uri: Uri): String? =
    context.contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
        if (it.moveToFirst()) it.getString(0) else null
    }

/** Resolve only real files on shared emulated storage. Never fall back to copying a huge TIFF. */
private fun resolveSharedStoragePath(context: android.content.Context, uri: Uri): String? {
    if (uri.scheme == "file") return uri.path?.takeIf { it.startsWith("/storage/emulated/0/") }
    if (DocumentsContract.isDocumentUri(context, uri)) {
        val docId = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull().orEmpty()
        if (docId.startsWith("primary:")) {
            val relative = docId.removePrefix("primary:").trimStart('/')
            return normalizePath("/storage/emulated/0/$relative")
        }
        if (docId.startsWith("raw:/storage/emulated/0/")) return normalizePath(docId.removePrefix("raw:"))
    }
    val dataColumn = runCatching {
        context.contentResolver.query(uri, arrayOf(MediaStore.MediaColumns.DATA), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
    }.getOrNull()
    return dataColumn?.takeIf { it.startsWith("/storage/emulated/0/") }?.let(::normalizePath)
}

private fun normalizePath(path: String): String = File(path).absoluteFile.toPath().normalize().toString()

private fun formatDuration(seconds: Long): String {
    val safe = seconds.coerceAtLeast(0L)
    val hours = safe / 3600
    val minutes = (safe % 3600) / 60
    val secs = safe % 60
    return if (hours > 0) String.format(java.util.Locale.US, "%d:%02d:%02d", hours, minutes, secs)
    else String.format(java.util.Locale.US, "%02d:%02d", minutes, secs)
}

private fun localFilesystemPathForTree(tree: Uri): String? = runCatching {
    if (tree.scheme != "content" || tree.authority != "com.android.externalstorage.documents") return null
    val documentId = DocumentsContract.getTreeDocumentId(tree)
    val separator = documentId.indexOf(':')
    if (separator <= 0) return null
    val volume = documentId.substring(0, separator)
    val relative = documentId.substring(separator + 1).trim('/')
    if (relative.isBlank() || relative.split('/').any { it == "." || it == ".." }) return null
    val base = if (volume.equals("primary", ignoreCase = true)) {
        "/storage/emulated/0"
    } else {
        if (!volume.matches(Regex("[A-Fa-f0-9-]{4,}"))) return null
        "/storage/$volume"
    }
    "$base/$relative"
}.getOrNull()

private fun buildProcessJob(context: android.content.Context, item: InputItem, threads: Int): RuntimeClient.Job {
    val packageName = context.packageName
    val tempDir = File(context.filesDir, "temp").absolutePath
    val outputDir = File(context.filesDir, "temp/output").absolutePath
    val script = """
        set -euo pipefail

        if [ "${'$'}#" -ne 5 ]; then
          echo "GPANO_ARG_ERROR: expected 5 arguments (source, threads, output basename, output directory, temp directory); received ${'$'}#"
          exit 40
        fi

        SRC="${'$'}1"
        THREADS="${'$'}2"
        NAME="${'$'}3"
        OUT="${'$'}4"
        TMPDIR="${'$'}5"
        export TMPDIR

        case "${'$'}THREADS" in ''|*[!0-9]*) echo "Invalid thread count: ${'$'}THREADS"; exit 40;; esac
        case "${'$'}NAME" in ''|*[!A-Za-z0-9._-]*) echo "Invalid output basename"; exit 40;; esac
        [ "${'$'}THREADS" -ge 1 ] && [ "${'$'}THREADS" -le 32 ] || exit 40

        case "${'$'}OUT" in
          "${outputDir}"|"/data/data/${packageName}/files/temp/output") ;;
          *) echo "Rejected output path: not GPano Android temporary output storage"; exit 41 ;;
        esac
        case "${'$'}TMPDIR" in
          "${tempDir}"|"/data/data/${packageName}/files/temp") ;;
          *) echo "Rejected temporary path: not GPano Android private temp storage"; exit 41 ;;
        esac
        mkdir -p "${'$'}TMPDIR"
        mkdir -p "${'$'}OUT"
        [ -d "${'$'}OUT" ] && [ -w "${'$'}OUT" ] || { echo "GPano Android output directory is not writable: ${'$'}OUT"; exit 41; }
        [ -r "${'$'}SRC" ] || { echo "Cannot read input: ${'$'}SRC (check GPano Android runtime shared-storage permission)"; exit 41; }

        ACTIVE_DIR="${'$'}{GPANO_ACTIVE_DIR:-${'$'}TMPDIR/active}"
        mkdir -p "${'$'}ACTIVE_DIR"
        if [ -f "${'$'}ACTIVE_DIR/cancel-requested" ]; then
          echo "Job cancelled before starting"
          exit 143
        fi
        ACTIVE_FILE="${'$'}ACTIVE_DIR/job-${'$'}${'$'}.pid"
        printf '%s\n' "${'$'}${'$'}" > "${'$'}ACTIVE_FILE"
        WORK=""
        cleanup() {
          if [ -n "${'$'}{WORK:-}" ]; then
            if [ "${'$'}{GPANO_KEEP_WORK:-0}" = 1 ]; then
              echo "GPANO_DIAGNOSTICS: retained work directory=${'$'}WORK"
            else
              rm -rf "${'$'}WORK"
            fi
          fi
          [ -z "${'$'}{ACTIVE_FILE:-}" ] || rm -f "${'$'}ACTIVE_FILE"
        }
        trap cleanup EXIT
        trap 'exit 143' TERM INT
        trap 'exit 129' HUP

        for tool in hugin_executor nona enblend; do
          command -v "${'$'}tool" >/dev/null 2>&1 || { echo "Missing required command: ${'$'}tool"; exit 42; }
        done

        echo "GPANO_DIAGNOSTICS: GPano Android source version=0.2.19"
        echo "GPANO_DIAGNOSTICS: input=${'$'}SRC"
        echo "GPANO_DIAGNOSTICS: output directory=${'$'}OUT"
        echo "GPANO_DIAGNOSTICS: hugin_executor=$(command -v hugin_executor)"
        echo "GPANO_DIAGNOSTICS: nona=$(command -v nona)"
        echo "GPANO_DIAGNOSTICS: enblend=$(command -v enblend)"
        echo "GPANO_DIAGNOSTICS: threads=${'$'}THREADS"
        echo "GPANO_DIAGNOSTICS: Hugin job produces JPEG directly (no external TIFF converter)"
        export OMP_WAIT_POLICY=PASSIVE
        # The minimal Debian rootfs does not install en_US.UTF-8 locales.
        # C is always available and avoids locale-dependent tool output.
        export LANG=C
        export LANGUAGE=C
        export LC_ALL=C

        mkdir -p "${'$'}HOME/.gpano"
        WORK=${'$'}(mktemp -d "${'$'}{TMPDIR:-/tmp}/gpano.XXXXXX")

        TEMPLATE="${'$'}HOME/.gpano/template.pto"
        [ -s "${'$'}TEMPLATE" ] || { echo "Missing PTO template: ${'$'}TEMPLATE"; exit 43; }
        JOB_PTO="${'$'}WORK/job.pto"
        PREFIX="${'$'}OUT/${'$'}NAME"
        if ! PTO_INPUT_PATH="${'$'}SRC" awk '
          BEGIN { image_count = 0; invalid = 0 }
          /^i[[:space:]]/ {
            image_count++
            if ($0 !~ /n"[^"]*"/) {
              invalid = 1
            } else {
              start = match($0, /n"[^"]*"/)
              old_len = RLENGTH
              $0 = substr($0, 1, start - 1) "n\"" ENVIRON["PTO_INPUT_PATH"] "\"" substr($0, start + old_len)
            }
          }
          { print }
          END {
            if (image_count != 1 || invalid) {
              printf "Expected exactly one PTO image entry with a quoted n\"...\" filename (found %d).\n", image_count > "/dev/stderr"
              exit 2
            }
          }
        ' "${'$'}TEMPLATE" > "${'$'}JOB_PTO"; then
          echo "Could not prepare PTO with original input path"
          exit 43
        fi

        echo "GPANO_DIAGNOSTICS: PTO image path:"
        grep '^[[:space:]]*i[[:space:]]' "${'$'}JOB_PTO"
        grep -Fq '#hugin_outputImageType jpg' "${'$'}JOB_PTO" && grep -Fq '#hugin_outputJPEGQuality 90' "${'$'}JOB_PTO" || { echo "PTO is missing Hugin's native JPEG output directives"; exit 43; }
        echo "GPANO_DIAGNOSTICS: PTO output setting: JPEG quality 90"
        rm -f "${'$'}PREFIX".*
        echo "GPANO_DIAGNOSTICS: invoking hugin_executor -s -t ${'$'}THREADS -p <prefix> <job.pto>"
        if hugin_executor -s -t "${'$'}THREADS" -p "${'$'}PREFIX" "${'$'}JOB_PTO" >"${'$'}WORK/hugin.log" 2>&1; then
          cat "${'$'}WORK/hugin.log"
        else
          rc=${'$'}?
          cat "${'$'}WORK/hugin.log"
          echo "Hugin failed with exit code ${'$'}rc"
          exit "${'$'}rc"
        fi

        shopt -s nullglob
        candidates=("${'$'}OUT/${'$'}NAME".*)
        [ "${'$'}{#candidates[@]}" -eq 1 ] || {
          printf 'Expected exactly one Hugin output; found %s: %s\n' "${'$'}{#candidates[@]}" "${'$'}{candidates[*]:-none}"
          exit 44
        }
        HUGIN_OUTPUT="${'$'}{candidates[0]}"
        OUTPUT="${'$'}OUT/${'$'}NAME.jpg"
        ext="${'$'}{HUGIN_OUTPUT##*.}"
        ext="${'$'}{ext,,}"
        case "${'$'}ext" in
          jpg|jpeg)
            [ "${'$'}HUGIN_OUTPUT" = "${'$'}OUTPUT" ] || cp -- "${'$'}HUGIN_OUTPUT" "${'$'}OUTPUT"
            ;;
          tif|tiff)
            echo "Hugin produced TIFF instead of the JPEG configured in the PTO."
            echo "Check the template's JPEG output setting; no external conversion or metadata-writing step is used."
            exit 45
            ;;
          *)
            echo "Unsupported Hugin output format: ${'$'}ext"
            exit 47
            ;;
        esac

        [ -s "${'$'}OUTPUT" ] || { echo "Final JPEG missing or empty"; exit 48; }
        echo "GPANO_DIAGNOSTICS: Hugin JPEG carries its own embedded GPano metadata; no separate metadata writer is invoked."

        echo "GPANO_OUTPUT:${'$'}OUT/${'$'}NAME.jpg"
    """.trimIndent()
    val base = item.displayName.substringBeforeLast('.', item.displayName).replace(Regex("[^A-Za-z0-9._-]"), "_")
    return RuntimeClient.Job(script, arrayOf(item.sourcePath, threads.toString(), base, outputDir, tempDir))
}

/** Stop the active job process groups before Kotlin cancels the scheduler and cleans the workspace. */
private fun buildCancelScript(): String = """
    set -u
    ACTIVE="${'$'}1"
    mkdir -p "${'$'}ACTIVE"
    : > "${'$'}ACTIVE/cancel-requested"

    groups=()
    for f in "${'$'}ACTIVE"/job-*.pid; do
      [ -f "${'$'}f" ] || continue
      p=${'$'}(cat "${'$'}f" 2>/dev/null || true)
      case "${'$'}p" in ''|*[!0-9]*) continue;; esac
      groups+=("${'$'}p")
      kill -TERM -- "-${'$'}p" 2>/dev/null || true
    done

    for ((attempt=0; attempt<50; attempt++)); do
      remaining=0
      for p in "${'$'}{groups[@]}"; do
        kill -0 -- "-${'$'}p" 2>/dev/null && { remaining=1; break; }
      done
      [ "${'$'}remaining" -eq 0 ] && break
      sleep 0.1
    done
    for p in "${'$'}{groups[@]}"; do
      kill -KILL -- "-${'$'}p" 2>/dev/null || true
    done
""".trimIndent()

private suspend fun processBatch(
    context: android.content.Context,
    items: List<InputItem>,
    threads: Int,
    workers: Int,
    outputTree: Uri?,
    onJobComplete: suspend (Int, Triple<Boolean, String, Uri?>) -> Unit
): List<Triple<Boolean, String, Uri?>> {
    val jobs = items.map { buildProcessJob(context, it, threads) }
    val logs = MutableList(items.size) { StringBuilder() }
    val results = MutableList<Triple<Boolean, String, Uri?>?>(items.size) { null }
    val exitCodes = MutableList(items.size) { 125 }
    var current = -1

    val batchResult = RuntimeClient.runBatch(
        context, jobs, workers, timeoutMs = 60L * 60L * 1000L,
        onOutput = { line ->
            when {
                line.startsWith("GPANO_JOB_BEGIN:") -> {
                    current = line.substringAfter(':').toIntOrNull() ?: -1
                }
                line.startsWith("GPANO_JOB_RESULT:") -> {
                    val fields = line.split(':')
                    val index = fields.getOrNull(1)?.toIntOrNull()
                    val code = fields.getOrNull(2)?.toIntOrNull()
                    if (index != null && index in items.indices && code != null && results[index] == null) {
                        exitCodes[index] = code
                        val log = logs[index].toString().trim()
                        val item = items[index]
                        val base = item.displayName.substringBeforeLast('.', item.displayName).replace(Regex("[^A-Za-z0-9._-]"), "_")
                        val outputName = "$base.jpg"
                        val outputFile = File(context.filesDir, "temp/output/$outputName")
                        val result = if (code != 0 || !log.contains("GPANO_OUTPUT:")) {
                            Triple(false, if (log.isNotBlank()) log else "Batch job did not return a successful output (exit $code).", null)
                        } else {
                            val uri = publishOutput(context, outputFile, outputName, outputTree)
                            if (uri == null) Triple(false, "Hugin created the JPEG, but Android could not publish it to the selected output folder.\n$log", null)
                            else Triple(true, log, uri).also { outputFile.delete() }
                        }
                        results[index] = result
                        withContext(Dispatchers.Main.immediate) { onJobComplete(index, result) }
                    }
                    current = -1
                }
                current in logs.indices -> logs[current].appendLine(line)
            }
        }
    )

    // Preserve a visible failure for any job that never emitted its completion event.
    items.indices.forEach { index ->
        if (results[index] == null) {
            val detail = batchResult.summary().takeIf { it.isNotBlank() }?.let { "\n$it" }.orEmpty()
            val result = Triple(false, "Batch job did not emit a completion event (exit ${exitCodes[index]}).$detail", null)
            results[index] = result
            withContext(Dispatchers.Main.immediate) { onJobComplete(index, result) }
        }
    }
    return results.map { it!! }
}

private suspend fun publishOutput(context: android.content.Context, source: File, name: String, tree: Uri?): Uri? = withContext(Dispatchers.IO) {
    if (!source.isFile || source.length() <= 0L) return@withContext null
    runCatching {
        if (tree != null) {
            val directory = DocumentFile.fromTreeUri(context, tree) ?: error("Selected output folder is unavailable")
            directory.findFile(name)?.delete()
            val target = directory.createFile("image/jpeg", name) ?: error("Could not create output JPEG")
            context.contentResolver.openOutputStream(target.uri, "wt")!!.use { output -> source.inputStream().use { it.copyTo(output) } }
            target.uri
        } else {
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME, name)
                put(MediaStore.MediaColumns.MIME_TYPE, "image/jpeg")
                put(MediaStore.MediaColumns.RELATIVE_PATH, "Download/GPano/Output")
                put(MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val uri = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
                ?: error("Could not create JPEG in Download/GPano/Output")
            try {
                context.contentResolver.openOutputStream(uri, "w")!!.use { output -> source.inputStream().use { it.copyTo(output) } }
                context.contentResolver.update(uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
                uri
            } catch (t: Throwable) {
                context.contentResolver.delete(uri, null, null)
                throw t
            }
        }
    }.getOrNull()
}

@Composable
private fun Preview(uri: Uri?, modifier: Modifier) {
    val context = LocalContext.current
    var bitmap by remember(uri) { mutableStateOf<android.graphics.Bitmap?>(null) }
    LaunchedEffect(uri) {
        bitmap = uri?.let { selected -> withContext(Dispatchers.IO) {
            runCatching {
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                context.contentResolver.openInputStream(selected)?.use { BitmapFactory.decodeStream(it, null, bounds) }
                var sample = 1
                while (bounds.outWidth / sample > 1400 || bounds.outHeight / sample > 900) sample *= 2
                val options = BitmapFactory.Options().apply { inSampleSize = sample.coerceAtLeast(1) }
                context.contentResolver.openInputStream(selected)?.use { BitmapFactory.decodeStream(it, null, options) }
            }.getOrNull()
        } }
    }
    Box(modifier.background(Panel, RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
        if (bitmap == null) Text(if (uri == null) "Waiting for output" else "Loading preview…", color = Color(0xFF777777))
        else Image(bitmap!!.asImageBitmap(), contentDescription = "Processed GPano panorama", Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
    }
}

package com.aio.gpanor

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.FolderOpen
import androidx.compose.material.icons.filled.Info
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.documentfile.provider.DocumentFile
import com.aio.gpanor.core.NativeCore
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.util.UUID

private val Black = Color(0xFF000000)
private val Panel = Color(0xFF101112)
private val PanelRaised = Color(0xFF17191A)
private val Teal = Color(0xFF35C7B4)
private val Muted = Color(0xFF929A9B)
private val ErrorRed = Color(0xFFFF8A80)
private const val SOURCE_URL = "https://github.com/tri170391/personal-apps/tree/main/GPanoR"

private enum class ScreenPhase { SETUP, PROCESSING, FINISHED }

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContent { GpanorTheme { RootScreen() } }
    }
}

@Composable
private fun GpanorTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Teal,
            onPrimary = Color.Black,
            background = Black,
            onBackground = Color.White,
            surface = Panel,
            onSurface = Color.White,
            surfaceVariant = PanelRaised,
            onSurfaceVariant = Muted,
            error = ErrorRed,
        ),
        content = content,
    )
}

@Composable
private fun RootScreen() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val prefs = remember { context.getSharedPreferences("gpanor_prefs", Context.MODE_PRIVATE) }
    var phase by remember { mutableStateOf(ScreenPhase.SETUP) }
    var inputs by remember { mutableStateOf(listOf<InputSelection>()) }
    var outputTree by remember { mutableStateOf(prefs.getString("output_tree", null)?.let(Uri::parse)) }
    var outputLabel by remember { mutableStateOf("Choose output folder") }
    var overwrite by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf(ProgressInfo()) }
    var result by remember { mutableStateOf<BatchResult?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var elapsedSeconds by remember { mutableLongStateOf(0L) }
    var startedAt by remember { mutableLongStateOf(0L) }
    var pendingStart by remember { mutableStateOf(false) }
    var lastResumeAttempt by remember { mutableLongStateOf(0L) }
    var fileMessage by remember { mutableStateOf<String?>(null) }
    var profileLine by remember { mutableStateOf("8256 x 6192 -> 7833 x 6216 | 215 deg HFOV") }
    val diagnosticsMetadata = remember(profileLine) { loadDiagnosticMetadata(context, profileLine) }

    LaunchedEffect(Unit) {
        runCatching {
            val json = JSONObject(NativeCore.profileJson())
            val sourceW = json.optInt("sourceWidth")
            val sourceH = json.optInt("sourceHeight")
            val outputW = json.optInt("outputWidth")
            val outputH = json.optInt("outputHeight")
            val hfov = json.optString("outputHfovDeg")
            profileLine = "$sourceW x $sourceH -> $outputW x $outputH | $hfov deg HFOV"
        }
    }

    LaunchedEffect(Unit) {
        val loaded = withContext(Dispatchers.IO) { BatchStore.readState(context) }
        if (loaded != null) {
            if (loaded.isActive) {
                val plan = withContext(Dispatchers.IO) { BatchStore.readPlan(context) }
                if (plan == null) {
                    error = "The previous batch could not be resumed."
                    phase = ScreenPhase.FINISHED
                } else {
                    phase = ScreenPhase.PROCESSING
                    startedAt = loaded.startedAtMs
                    progress = ProgressInfo(
                        total = loaded.total,
                        processed = loaded.processed,
                        succeeded = loaded.succeeded,
                        skipped = loaded.skipped,
                        failed = loaded.failed,
                        current = loaded.current,
                        phase = loaded.phase,
                    )
                    if (!BatchService.isActive()) {
                        runCatching { BatchService.start(context) }
                    }
                }
            } else {
                phase = ScreenPhase.FINISHED
                result = loaded.result
                error = loaded.error
                loaded.finishedAtMs?.let { finished ->
                    if (loaded.startedAtMs > 0L) {
                        elapsedSeconds = ((finished - loaded.startedAtMs).coerceAtLeast(0L) / 1000L)
                    }
                }
            }
        }
    }

    LaunchedEffect(outputTree) {
        outputLabel = outputTree
            ?.let { uri -> runCatching { DocumentFile.fromTreeUri(context, uri)?.name }.getOrNull() }
            ?.takeIf { !it.isNullOrBlank() }
            ?: "Choose output folder"
    }

    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) {
            scope.launch {
                val outcome = withContext(Dispatchers.IO) {
                    val existingUris = inputs.map { it.uri }.toMutableSet()
                    val existingNames = inputs.map { it.displayName.lowercase() }.toMutableSet()
                    val accepted = mutableListOf<InputSelection>()
                    val rejected = mutableListOf<String>()
                    for (uri in uris) {
                        currentCoroutineContext().ensureActive()
                        val name = BatchRunner.queryDisplayName(context, uri) ?: "input.tif"
                        when {
                            !BatchRunner.isTiffName(name) -> rejected += "$name: not a TIFF file"
                            !existingUris.add(uri) -> rejected += "$name: duplicate URI skipped"
                            !existingNames.add(name.lowercase()) -> rejected += "$name: duplicate file name skipped"
                            else -> {
                                runCatching {
                                    context.contentResolver.takePersistableUriPermission(
                                        uri,
                                        Intent.FLAG_GRANT_READ_URI_PERMISSION,
                                    )
                                }
                                accepted += InputSelection(uri, name)
                            }
                        }
                    }
                    accepted to rejected
                }
                inputs = inputs + outcome.first
                fileMessage = when {
                    outcome.first.isNotEmpty() && outcome.second.isNotEmpty() ->
                        "Added ${outcome.first.size} file(s); ${outcome.second.size} rejected"
                    outcome.first.isNotEmpty() -> "Added ${outcome.first.size} file(s)"
                    outcome.second.isNotEmpty() -> outcome.second.joinToString("\n")
                    else -> null
                }
            }
        }
    }

    val pickOutput = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri != null) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
                )
            }
            outputTree = uri
            prefs.edit().putString("output_tree", uri.toString()).apply()
            fileMessage = null
        }
    }

    fun beginBatch() {
        val tree = outputTree ?: return
        if (inputs.isEmpty()) return
        val plan = BatchPlan(
            id = UUID.randomUUID().toString(),
            inputs = inputs.toList(),
            outputTreeUri = tree,
            overwrite = overwrite,
        )
        val now = System.currentTimeMillis()
        val state = BatchState(
            phase = "preparing",
            planId = plan.id,
            total = inputs.size,
            current = "Preparing files...",
            startedAtMs = now,
        )
        try {
            BatchStore.writePlan(context, plan)
            BatchStore.writeState(context, state)
        } catch (failure: Throwable) {
            fileMessage = "Could not start the batch: ${failure.message}"
            return
        }
        result = null
        error = null
        progress = ProgressInfo(total = inputs.size, phase = "preparing", current = "Preparing files...")
        startedAt = now
        elapsedSeconds = 0L
        lastResumeAttempt = 0L
        phase = ScreenPhase.PROCESSING
        runCatching { BatchService.start(context) }.onFailure { failure ->
            val message = failure.message ?: failure.toString()
            runCatching {
                BatchStore.writeState(
                    context,
                    state.copy(phase = "error", error = message, finishedAtMs = System.currentTimeMillis()),
                )
            }
            error = message
            phase = ScreenPhase.FINISHED
        }
    }

    val notificationPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission(),
    ) { _ ->
        if (pendingStart) {
            pendingStart = false
            beginBatch()
        }
    }

    fun startBatch() {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            pendingStart = true
            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            beginBatch()
        }
    }

    LaunchedEffect(phase) {
        if (phase != ScreenPhase.PROCESSING) return@LaunchedEffect
        while (phase == ScreenPhase.PROCESSING) {
            val state = withContext(Dispatchers.IO) { BatchStore.readState(context) }
            if (state != null) {
                startedAt = state.startedAtMs.takeIf { it > 0 } ?: startedAt
                if (state.isActive) {
                    progress = ProgressInfo(
                        total = state.total,
                        processed = state.processed,
                        succeeded = state.succeeded,
                        skipped = state.skipped,
                        failed = state.failed,
                        current = state.current,
                        phase = state.phase,
                    )
                } else {
                    result = state.result
                    error = state.error
                    state.finishedAtMs?.let { finished ->
                        if (state.startedAtMs > 0L) {
                            elapsedSeconds = ((finished - state.startedAtMs).coerceAtLeast(0L) / 1000L)
                        }
                    }
                    phase = ScreenPhase.FINISHED
                    break
                }
            }
            elapsedSeconds = ((System.currentTimeMillis() - startedAt).coerceAtLeast(0L) / 1000L)
            val now = System.currentTimeMillis()
            if (!BatchService.isActive() && now - lastResumeAttempt > 3000L) {
                lastResumeAttempt = now
                val planExists = withContext(Dispatchers.IO) { BatchStore.readPlan(context) != null }
                if (planExists) {
                    runCatching { BatchService.start(context) }.onFailure { failure ->
                        error = failure.message ?: failure.toString()
                        phase = ScreenPhase.FINISHED
                    }
                } else {
                    error = "The batch could not be resumed."
                    phase = ScreenPhase.FINISHED
                }
                if (phase != ScreenPhase.PROCESSING) break
            }
            delay(400L)
        }
    }

    fun cancelBatch() {
        runCatching { BatchService.cancel(context) }
    }

    fun openSource() {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(SOURCE_URL))) }
            .onFailure { fileMessage = "No browser is available" }
    }

    fun openOutput(uri: Uri) {
        val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, "image/jpeg")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        runCatching { context.startActivity(intent) }
            .onFailure { fileMessage = "No image viewer is available for finished files" }
    }

    val diagnosticsReport = remember(result, error, elapsedSeconds, diagnosticsMetadata) {
        buildDiagnosticReport(diagnosticsMetadata, elapsedSeconds, error, result)
    }

    fun copyDiagnostics() {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        clipboard.setPrimaryClip(ClipData.newPlainText("GPanoR diagnostics", diagnosticsReport))
        Toast.makeText(context, "Diagnostics copied", Toast.LENGTH_SHORT).show()
    }

    Box(Modifier.fillMaxSize().background(Black)) {
        when (phase) {
            ScreenPhase.SETUP -> SetupScreen(
                inputs = inputs,
                outputLabel = outputLabel,
                canStart = inputs.isNotEmpty() && outputTree != null,
                overwrite = overwrite,
                fileMessage = fileMessage,
                profileLine = profileLine,
                onAddFiles = { pickFiles.launch(arrayOf("*/*")) },
                onRemove = { item -> inputs = inputs.filterNot { it == item } },
                onChooseOutput = { pickOutput.launch(null) },
                onOverwriteChange = { overwrite = it },
                onStart = ::startBatch,
                onOpenSource = ::openSource,
            )
            ScreenPhase.PROCESSING -> ProcessingScreen(
                progress = progress,
                elapsedSeconds = elapsedSeconds,
                onCancel = ::cancelBatch,
            )
            ScreenPhase.FINISHED -> FinishedScreen(
                result = result,
                error = error,
                diagnosticsText = diagnosticsReport,
                onCopyDiagnostics = ::copyDiagnostics,
                onOpen = ::openOutput,
                onNewBatch = {
                    runCatching { BatchStore.clearState(context) }
                    phase = ScreenPhase.SETUP
                    result = null
                    error = null
                    inputs = emptyList()
                    progress = ProgressInfo()
                    startedAt = 0L
                    elapsedSeconds = 0L
                    pendingStart = false
                    fileMessage = null
                },
            )
        }
    }
}

@Composable
private fun SetupScreen(
    inputs: List<InputSelection>,
    outputLabel: String,
    canStart: Boolean,
    overwrite: Boolean,
    fileMessage: String?,
    profileLine: String,
    onAddFiles: () -> Unit,
    onRemove: (InputSelection) -> Unit,
    onChooseOutput: () -> Unit,
    onOverwriteChange: (Boolean) -> Unit,
    onStart: () -> Unit,
    onOpenSource: () -> Unit,
) {
    Column(Modifier.fillMaxSize().padding(20.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Column {
            Text("GPanoR", color = Color.White, style = MaterialTheme.typography.headlineLarge, fontWeight = FontWeight.Bold)
            Text(
                "Fujifilm GFX 50S + Laowa 8-15mm @ 15mm | fixed v0 profile",
                color = Teal,
                style = MaterialTheme.typography.labelLarge,
            )
        }
        Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Card(
                modifier = Modifier.weight(1.15f).fillMaxHeight(),
                colors = CardDefaults.cardColors(containerColor = Panel),
                shape = RoundedCornerShape(16.dp),
            ) {
                Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text("Input TIFFs", color = Color.White, style = MaterialTheme.typography.titleMedium)
                    Text(profileLine, color = Muted, style = MaterialTheme.typography.bodySmall)
                    if (inputs.isEmpty()) {
                        Text(
                            "No TIFFs selected. Add the Lightroom-exported 16-bit TIFF files.",
                            color = Muted,
                            style = MaterialTheme.typography.bodySmall,
                        )
                    } else {
                        LazyColumn(Modifier.fillMaxWidth().weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            items(inputs) { item ->
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(
                                        item.displayName,
                                        color = Color.White,
                                        style = MaterialTheme.typography.bodySmall,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    IconButton(onClick = { onRemove(item) }) {
                                        Icon(Icons.Default.Close, contentDescription = "Remove file", tint = Muted)
                                    }
                                }
                            }
                        }
                    }
                    Button(onClick = onAddFiles) {
                        Icon(Icons.Default.Add, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Add TIFF files")
                    }
                    TextButton(onClick = onOpenSource) {
                        Text("GPL-3.0 source & licences", color = Muted, style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
            Card(
                modifier = Modifier.weight(0.85f).fillMaxHeight(),
                colors = CardDefaults.cardColors(containerColor = Panel),
                shape = RoundedCornerShape(16.dp),
            ) {
                Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Output", color = Color.White, style = MaterialTheme.typography.titleMedium)
                    Text(outputLabel, color = Color.White, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    OutlinedButton(onClick = onChooseOutput) {
                        Icon(Icons.Default.FolderOpen, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Choose output folder")
                    }
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text("Overwrite existing outputs", color = Color.White, style = MaterialTheme.typography.bodyMedium)
                            Text("Off: existing files in the output folder are skipped.", color = Muted, style = MaterialTheme.typography.bodySmall)
                        }
                        Switch(checked = overwrite, onCheckedChange = onOverwriteChange)
                    }
                    if (fileMessage != null) {
                        Text(fileMessage, color = Muted, style = MaterialTheme.typography.bodySmall, maxLines = 4, overflow = TextOverflow.Ellipsis)
                    }
                    Spacer(Modifier.weight(1f))
                    Button(
                        onClick = onStart,
                        enabled = canStart,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (inputs.isEmpty()) "Process" else "Process ${inputs.size} file(s)")
                    }
                }
            }
        }
    }
}

@Composable
private fun ProcessingScreen(
    progress: ProgressInfo,
    elapsedSeconds: Long,
    onCancel: () -> Unit,
) {
    val determinate = progress.phase != "copying" && progress.total > 0
    Column(
        modifier = Modifier.fillMaxSize().padding(28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Card(
            modifier = Modifier.fillMaxWidth(0.7f),
            colors = CardDefaults.cardColors(containerColor = Panel),
            shape = RoundedCornerShape(18.dp),
        ) {
            Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Processing", color = Color.White, style = MaterialTheme.typography.headlineSmall)
                Text(
                    when (progress.phase) {
                        "preparing" -> "Preparing input files..."
                        "copying" -> "Saving finished files..."
                        else -> "Rendering with the GPanoR core..."
                    },
                    color = Teal,
                    style = MaterialTheme.typography.labelLarge,
                )
                if (determinate) {
                    LinearProgressIndicator(
                        progress = { (progress.processed.toFloat() / progress.total.toFloat()).coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth(),
                        color = Teal,
                    )
                } else {
                    LinearProgressIndicator(Modifier.fillMaxWidth(), color = Teal)
                }
                Text(
                    if (determinate) "${progress.processed} / ${progress.total} | ${formatDuration(elapsedSeconds)}"
                    else "${formatDuration(elapsedSeconds)}",
                    color = Muted,
                    style = MaterialTheme.typography.bodySmall,
                )
                if (progress.current.isNotBlank()) {
                    Text(progress.current, color = Color.White, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                Text(
                    "You can leave GPanoR; the batch continues with a notification.",
                    color = Muted,
                    style = MaterialTheme.typography.bodySmall,
                )
                Button(onClick = onCancel, modifier = Modifier.fillMaxWidth()) {
                    Icon(Icons.Default.Close, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Cancel batch")
                }
            }
        }
    }
}

@Composable
private fun FinishedScreen(
    result: BatchResult?,
    error: String?,
    diagnosticsText: String,
    onCopyDiagnostics: () -> Unit,
    onOpen: (Uri) -> Unit,
    onNewBatch: () -> Unit,
) {
    var showDiagnostics by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(
                    when {
                        error != null -> "Batch failed"
                        result?.cancelled == true -> "Batch stopped"
                        else -> "Batch completed"
                    },
                    color = Color.White,
                    style = MaterialTheme.typography.headlineSmall,
                )
                Text(
                    when {
                        error != null -> "The batch could not be started or completed."
                        result?.cancelled == true -> "Completed outputs were kept; unfinished files were cancelled."
                        else -> "Processing run summary"
                    },
                    color = Muted,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            OutlinedButton(onClick = { showDiagnostics = true }) {
                Icon(Icons.Default.Info, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text("Diagnostics")
            }
        }
        if (error != null) {
            Card(colors = CardDefaults.cardColors(containerColor = Panel)) {
                Text(error, color = ErrorRed, modifier = Modifier.padding(16.dp), style = MaterialTheme.typography.bodyMedium)
            }
        }
        if (result != null) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                SummaryCard("Total", result.total)
                SummaryCard("Saved", result.succeeded)
                SummaryCard("Skipped", result.skipped)
                SummaryCard("Failed", result.failed)
            }
            val engineSummary = buildString {
                backendSummary(result)?.let { append("Backend: ").append(it) }
                result.coreDurationMs?.let { duration ->
                    if (isNotEmpty()) append(" | ")
                    append("Core: ").append(formatMilliseconds(duration))
                }
            }
            if (engineSummary.isNotBlank()) {
                Text(engineSummary, color = Teal, style = MaterialTheme.typography.labelLarge)
            }
            fallbackSummary(result)?.let { fallback ->
                Text(
                    "Fallback: $fallback",
                    color = Muted,
                    style = MaterialTheme.typography.bodySmall,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            LazyColumn(Modifier.fillMaxWidth().weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                items(result.outcomes) { outcome ->
                    Card(colors = CardDefaults.cardColors(containerColor = Panel)) {
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = if (outcome.status == "success") Icons.Default.CheckCircle else Icons.Default.Error,
                                contentDescription = null,
                                tint = if (outcome.status == "success") Teal else ErrorRed,
                                modifier = Modifier.size(20.dp),
                            )
                            Column(Modifier.weight(1f)) {
                                Text(outcome.outputName, color = Color.White, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(
                                    outcome.message ?: "${outcome.inputName} | ${outcome.status}",
                                    color = Muted,
                                    style = MaterialTheme.typography.bodySmall,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            if (outcome.uri != null) {
                                TextButton(onClick = { onOpen(outcome.uri) }) { Text("Open") }
                            }
                        }
                    }
                }
            }
        } else {
            Spacer(Modifier.weight(1f))
        }
        Button(onClick = onNewBatch, modifier = Modifier.fillMaxWidth()) {
            Text("New batch")
        }
    }
    if (showDiagnostics) {
        AlertDialog(
            onDismissRequest = { showDiagnostics = false },
            title = { Text("Batch diagnostics") },
            text = {
                SelectionContainer {
                    Text(
                        text = diagnosticsText,
                        color = Color.White,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier
                            .heightIn(max = 420.dp)
                            .verticalScroll(rememberScrollState()),
                    )
                }
            },
            confirmButton = {
                TextButton(onClick = { showDiagnostics = false }) { Text("Close") }
            },
            dismissButton = {
                TextButton(onClick = onCopyDiagnostics) { Text("Copy report") }
            },
            containerColor = PanelRaised,
        )
    }
}

@Composable
private fun SummaryCard(label: String, value: Int) {
    Card(colors = CardDefaults.cardColors(containerColor = PanelRaised)) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
            Text(label, color = Muted, style = MaterialTheme.typography.labelSmall)
            Text(value.toString(), color = Color.White, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
        }
    }
}

private fun formatDuration(seconds: Long): String {
    val minutes = seconds / 60
    val remaining = seconds % 60
    return if (minutes > 0) "${minutes}m ${remaining}s" else "${remaining}s"
}

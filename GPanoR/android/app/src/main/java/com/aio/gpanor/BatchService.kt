package com.aio.gpanor

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import com.aio.gpanor.core.NativeCore
import java.util.concurrent.atomic.AtomicBoolean

/** Runs one long batch in the foreground so backgrounding the UI is safe. */
class BatchService : Service() {
    private val cancelToken = AtomicBoolean(false)
    @Volatile private var lastState: BatchState? = null

    override fun onCreate() {
        super.onCreate()
        createChannel()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_CANCEL) {
            if (workerActive.get()) {
                cancelToken.set(true)
                NativeCore.cancel()
            } else {
                val state = BatchStore.readState(this)
                if (state != null && state.isActive) {
                    runCatching {
                        BatchStore.writeState(
                            this,
                            state.copy(
                                phase = "cancelled",
                                finishedAtMs = System.currentTimeMillis(),
                                cancelled = true,
                                current = "",
                                result = BatchResult(
                                    total = state.total,
                                    succeeded = state.succeeded,
                                    skipped = state.skipped,
                                    failed = state.failed,
                                    cancelled = true,
                                    outcomes = emptyList(),
                                ),
                            ),
                        )
                        BatchStore.clearPlan(this)
                    }
                }
                stopSelf()
            }
            return START_STICKY
        }

        val plan = BatchStore.readPlan(this)
        val state = BatchStore.readState(this)
        lastState = state
        startForegroundCompat(buildNotification(state, plan))
        if (plan == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (workerActive.compareAndSet(false, true)) {
            cancelToken.set(false)
            launchWorker(plan, state?.startedAtMs ?: System.currentTimeMillis())
        }
        return START_STICKY
    }

    private fun launchWorker(plan: BatchPlan, startedAtMs: Long) {
        val power = getSystemService(Context.POWER_SERVICE) as PowerManager
        val wake = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "gpanor:batch")
        wake.setReferenceCounted(false)
        wake.acquire()
        Thread({
            var result: BatchResult? = null
            var failure: String? = null
            try {
                result = BatchRunner.run(applicationContext, plan, cancelToken) { progress ->
                    val state = BatchState(
                        phase = progress.phase,
                        planId = plan.id,
                        total = progress.total,
                        processed = progress.processed,
                        succeeded = progress.succeeded,
                        skipped = progress.skipped,
                        failed = progress.failed,
                        current = progress.current,
                        startedAtMs = startedAtMs,
                    )
                    persistProgress(state)
                }
            } catch (error: Throwable) {
                failure = error.message ?: error.toString()
            } finally {
                finishBatch(plan, startedAtMs, result, failure)
                runCatching { wake.release() }
                workerActive.set(false)
                ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }, "gpanor-batch-service").start()
    }

    @Synchronized
    private fun persistProgress(state: BatchState) {
        val previous = lastState
        if (previous == null ||
            previous.phase != state.phase ||
            previous.total != state.total ||
            previous.processed != state.processed ||
            previous.succeeded != state.succeeded ||
            previous.skipped != state.skipped ||
            previous.failed != state.failed ||
            previous.current != state.current
        ) {
            runCatching { BatchStore.writeState(this, state) }
            lastState = state
            runCatching { updateNotification(buildNotification(state, null)) }
        }
    }

    private fun finishBatch(
        plan: BatchPlan,
        startedAtMs: Long,
        result: BatchResult?,
        failure: String?,
    ) {
        val finishedAt = System.currentTimeMillis()
        val state = if (result != null) {
            BatchState(
                phase = if (result.cancelled) "cancelled" else "done",
                planId = plan.id,
                total = result.total,
                processed = result.total,
                succeeded = result.succeeded,
                skipped = result.skipped,
                failed = result.failed,
                current = "",
                startedAtMs = startedAtMs,
                finishedAtMs = finishedAt,
                cancelled = result.cancelled,
                result = result,
            )
        } else {
            BatchState(
                phase = "error",
                planId = plan.id,
                total = plan.inputs.size,
                current = "",
                startedAtMs = startedAtMs,
                finishedAtMs = finishedAt,
                error = failure ?: "Unknown batch failure",
            )
        }
        runCatching {
            BatchStore.writeState(this, state)
            BatchStore.clearPlan(this)
        }
    }

    private fun startForegroundCompat(notification: Notification) {
        ServiceCompat.startForeground(
            this,
            NOTIFICATION_ID,
            notification,
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
        )
    }

    private fun updateNotification(notification: Notification) {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.notify(NOTIFICATION_ID, notification)
    }

    private fun buildNotification(state: BatchState?, plan: BatchPlan?): Notification {
        val phase = state?.phase
        val title = when (phase) {
            "processing" -> "Processing panorama batch"
            "copying" -> "Saving finished JPEGs"
            "preparing" -> "Preparing TIFF files"
            else -> "GPanoR batch"
        }
        val fallbackTotal = plan?.inputs?.size ?: 0
        val total = state?.total ?: fallbackTotal
        val processed = state?.processed ?: 0
        val current = state?.current.orEmpty()
        val text = when {
            current.isNotBlank() -> current
            phase == "preparing" -> "Copying inputs into the app workspace"
            phase == "copying" -> "Writing results to the selected output folder"
            else -> if (total > 0) "$processed of $total files" else "Starting..."
        }
        val preparingOrCopying = phase == "preparing" || phase == "copying" || phase == null
        val percent = if (total > 0) ((processed.coerceAtMost(total) * 100) / total) else 0
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val cancelIntent = Intent(this, BatchService::class.java).setAction(ACTION_CANCEL)
        val cancelPending = PendingIntent.getService(
            this,
            1,
            cancelIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_gpanor)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(openPending)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setProgress(100, percent, preparingOrCopying)
            .addAction(0, "Cancel", cancelPending)
            .build()
    }

    private fun createChannel() {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        val channel = NotificationChannel(
            CHANNEL_ID,
            "GPanoR processing",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Progress for a running GPanoR batch"
            setShowBadge(false)
        }
        manager.createNotificationChannel(channel)
    }

    companion object {
        const val ACTION_RUN = "com.aio.gpanor.action.RUN"
        const val ACTION_CANCEL = "com.aio.gpanor.action.CANCEL"
        private const val CHANNEL_ID = "gpanor_batch"
        private const val NOTIFICATION_ID = 4101
        private val workerActive = AtomicBoolean(false)

        fun isActive(): Boolean = workerActive.get()

        fun start(context: Context) {
            val intent = Intent(context, BatchService::class.java).setAction(ACTION_RUN)
            ContextCompat.startForegroundService(context, intent)
        }

        fun cancel(context: Context) {
            val intent = Intent(context, BatchService::class.java).setAction(ACTION_CANCEL)
            context.startService(intent)
        }
    }
}

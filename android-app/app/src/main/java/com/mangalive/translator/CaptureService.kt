package com.mangalive.translator

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.view.WindowManager
import com.mangalive.translator.bench.Bench
import com.mangalive.translator.core.CorePort
import com.mangalive.translator.core.FakeCore
import com.mangalive.translator.gl.FrameListener
import com.mangalive.translator.gl.GpuFrameReader
import com.mangalive.translator.overlay.OverlayController
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Yakalama hattı (SPEC.md §4): MediaProjection → GPU küçültme → on_scroll_tick → (gerekirse) ROI → on_keyframe,
 * yanında overlay çizimi. Statik ekranda kare gelmediği için son kareden [IDLE_TICK_MS] sonra tek bir
 * "boşta tick" gönderilir (çekirdeğin şerit boşaltması / yerleşme tespiti için).
 */
class CaptureService : Service() {

    companion object {
        const val ACTION_STOP = "com.mangalive.translator.STOP"
        const val EXTRA_RESULT_CODE = "result_code"
        const val EXTRA_DATA = "data"
        private const val CHANNEL_ID = "capture"
        private const val NOTIF_ID = 1
        private const val IDLE_TICK_MS = 120L
    }

    private val bench = Bench()
    private val core: CorePort = FakeCore()   // TODO: UniFFI adaptörü ile değiştirilecek
    private var projection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var reader: GpuFrameReader? = null
    private var overlay: OverlayController? = null
    private val keyframeExec = Executors.newSingleThreadExecutor()
    private val keyframeBusy = AtomicBoolean(false)
    private var lastFrameNs = 0L

    private val idleTick = Runnable {
        reader?.let { processFrame(it, it.lastFrameId, System.nanoTime() / 1_000_000L, fromIdle = true) }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (projection != null) return START_NOT_STICKY

        startInForeground()   // Android 14+: getMediaProjection'dan ÖNCE, mediaProjection türüyle
        val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, 0)
        val data = intent.getParcelableExtra(EXTRA_DATA, Intent::class.java)
        if (data == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        startCapture(resultCode, data)
        return START_NOT_STICKY
    }

    private fun startCapture(resultCode: Int, data: Intent) {
        val mpm = getSystemService(MediaProjectionManager::class.java)
        val proj = mpm.getMediaProjection(resultCode, data)
        proj.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() { stopSelf() }
        }, Handler(Looper.getMainLooper()))   // Android 14+: createVirtualDisplay'den önce zorunlu
        projection = proj

        val bounds = getSystemService(WindowManager::class.java).maximumWindowMetrics.bounds
        val w = bounds.width()
        val h = bounds.height()

        val r = GpuFrameReader(w, h, FrameListener { rd, id, ts -> processFrame(rd, id, ts, fromIdle = false) })
        reader = r
        val surface = r.start()
        virtualDisplay = proj.createVirtualDisplay(
            "manga-capture", w, h, resources.displayMetrics.densityDpi,
            DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, null,
        )

        overlay = OverlayController(this, core, bench).also { it.show() }
    }

    /** GL thread'inde çalışır. */
    private fun processFrame(r: GpuFrameReader, frameId: Long, tsMs: Long, fromIdle: Boolean) {
        if (!fromIdle) {
            val now = System.nanoTime()
            if (lastFrameNs != 0L) bench.record("frame_interval_ms", (now - lastFrameNs) / 1e6)
            lastFrameNs = now
        }

        val thumb = bench.time("thumb_gpu_ms") { r.readThumb() }
        val tick = bench.time("tick_ms") { core.onScrollTick(thumb, r.thumbW, r.thumbH, tsMs) }

        val roi = tick.keyframeRoi
        if (tick.needsKeyframe && roi != null) {
            if (keyframeBusy.compareAndSet(false, true)) {
                val px = bench.time("roi_read_ms") { r.readRoi(roi) }
                keyframeExec.execute {
                    try {
                        bench.time("keyframe_ms") { core.onKeyframe(frameId, tsMs, px.rect, px.rgba) }
                    } finally {
                        keyframeBusy.set(false)
                    }
                }
            } else {
                // TODO(SPEC §4.4): çekirdek, onKeyframe çağrılana kadar ROI'yi birleştirerek yeniden istemeli.
                bench.count("keyframes_dropped")
            }
        }
        bench.maybeReport()

        if (!fromIdle) {
            r.handler.removeCallbacks(idleTick)
            r.handler.postDelayed(idleTick, IDLE_TICK_MS)
        }
    }

    private fun startInForeground() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL_ID, "Ekran çevirisi", NotificationManager.IMPORTANCE_LOW))
        val stopPi = PendingIntent.getService(
            this, 0, Intent(this, CaptureService::class.java).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        val stopAction = Notification.Action.Builder(
            Icon.createWithResource(this, android.R.drawable.ic_menu_close_clear_cancel), "Durdur", stopPi,
        ).build()
        val n = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_menu_view)
            .setContentTitle("Manga çevirisi çalışıyor")
            .setOngoing(true)
            .addAction(stopAction)
            .build()
        startForeground(NOTIF_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
    }

    override fun onDestroy() {
        reader?.handler?.removeCallbacks(idleTick)
        overlay?.hide()
        virtualDisplay?.release()
        reader?.stop()
        projection?.stop()
        keyframeExec.shutdownNow()
        core.shutdown()
        super.onDestroy()
    }
}

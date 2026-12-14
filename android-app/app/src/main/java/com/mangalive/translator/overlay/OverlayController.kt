package com.mangalive.translator.overlay

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.PorterDuff
import android.graphics.RectF
import android.graphics.Typeface
import android.view.Choreographer
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import com.mangalive.translator.bench.Bench
import com.mangalive.translator.core.CorePort
import com.mangalive.translator.core.RenderCommand

/**
 * Dokunmayı geçiren şeffaf overlay: SurfaceView + Choreographer döngüsü (SPEC.md §3).
 * Komut listesi değişmediyse çizim atlanır (boşta yük için). Ana thread'den kullanılmalıdır.
 */
class OverlayController(
    context: Context,
    private val core: CorePort,
    private val bench: Bench,
) : SurfaceHolder.Callback, Choreographer.FrameCallback {

    private val wm = context.getSystemService(WindowManager::class.java)
    private val view = SurfaceView(context)
    private val fill = Paint()
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply { textAlign = Paint.Align.CENTER }
    private val rect = RectF()
    private val typefaces = HashMap<String, Typeface>()
    private var surfaceReady = false
    private var running = false
    private var lastCommands: List<RenderCommand>? = null

    fun show() {
        view.setZOrderOnTop(true)
        view.holder.setFormat(PixelFormat.TRANSLUCENT)
        view.holder.addCallback(this)
        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        )
        wm.addView(view, lp)
        running = true
        Choreographer.getInstance().postFrameCallback(this)
    }

    fun hide() {
        running = false
        Choreographer.getInstance().removeFrameCallback(this)
        view.holder.removeCallback(this)
        wm.removeView(view)
    }

    override fun surfaceCreated(holder: SurfaceHolder) { surfaceReady = true; lastCommands = null }
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) { lastCommands = null }
    override fun surfaceDestroyed(holder: SurfaceHolder) { surfaceReady = false }

    override fun doFrame(frameTimeNanos: Long) {
        if (!running) return
        Choreographer.getInstance().postFrameCallback(this)
        if (!surfaceReady) return

        val t0 = System.nanoTime()
        val cmds = core.renderCommands(frameTimeNanos / 1_000_000L)
        if (cmds == lastCommands) return
        lastCommands = cmds

        val canvas = view.holder.surface.lockHardwareCanvas()
        try {
            canvas.drawColor(0, PorterDuff.Mode.CLEAR)
            for (c in cmds) drawCommand(canvas, c)
        } finally {
            view.holder.surface.unlockCanvasAndPost(canvas)
        }
        bench.record("overlay_ms", (System.nanoTime() - t0) / 1e6)
    }

    /** Sistem yazı tipleriyle geçici eşleme (Aşama 6'da paketlenmiş fontlar; ç ğ ı İ ö ş ü desteği şart, SPEC §8). */
    private fun typefaceFor(fontId: String): Typeface = typefaces.getOrPut(fontId) {
        when (fontId) {
            "comic_shout" -> Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            "narration" -> Typeface.create(Typeface.SERIF, Typeface.ITALIC)
            "handwritten" -> Typeface.create("cursive", Typeface.NORMAL)
            else -> Typeface.DEFAULT
        }
    }

    private fun drawCommand(canvas: Canvas, cmd: RenderCommand) {
        val b = cmd.bbox
        rect.set(b.x, b.y, b.x + b.w, b.y + b.h)
        // TODO(Aşama 6): FEATHERED_FILL ve INPAINT; şimdilik hepsi düz doldurma.
        fill.color = 0xFF000000.toInt() or cmd.eraseRgb
        val r = minOf(b.w, b.h) * 0.12f
        canvas.drawRoundRect(rect, r, r, fill)

        text.color = 0xFF000000.toInt() or cmd.textRgb
        text.typeface = typefaceFor(cmd.fontId)
        text.textSize = cmd.sizePx
        val fm = text.fontMetrics
        val lineH = fm.descent - fm.ascent
        var y = rect.centerY() - lineH * cmd.lines.size / 2f - fm.ascent
        for (line in cmd.lines) {
            canvas.drawText(line, rect.centerX(), y, text)
            y += lineH
        }
    }
}

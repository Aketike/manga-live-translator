package com.mangalive.translator.core

/**
 * Rust çekirdeği yokken hattı (yakalama → küçük görüntü → tick → ROI → overlay) ölçmek için sahte çekirdek.
 * Kaydırma takibi yapmaz (dy = 0); belirli aralıkla alt şeritten keyframe ister; sabit sahte balonlar çizdirir.
 */
class FakeCore(
    private val thumbScale: Int = 8,
    private val keyframeEveryTicks: Int = 60,
) : CorePort {

    private var ticks = 0L
    @Volatile private var screenW = 0f
    @Volatile private var screenH = 0f

    override fun onScrollTick(grayThumb: ByteArray, w: Int, h: Int, timestampMs: Long): TickResult {
        screenW = w * thumbScale.toFloat()
        screenH = h * thumbScale.toFloat()
        ticks++
        val need = ticks % keyframeEveryTicks == 0L
        val roi = if (need) Rect(0f, screenH * 0.7f, screenW, screenH * 0.3f) else null
        return TickResult(0f, 0f, 1f, false, false, need, roi)
    }

    override fun onKeyframe(frameId: Long, timestampMs: Long, roi: Rect, roiRgba: ByteArray) = KeyframeResult(0)

    override fun renderCommands(nowMs: Long): List<RenderCommand> {
        val w = screenW
        val h = screenH
        if (w == 0f) return emptyList()
        fun bubble(id: String, fx: Float, fy: Float, fw: Float, fh: Float, vararg lines: String) = RenderCommand(
            regionId = id,
            bbox = Rect(w * fx, h * fy, w * fw, h * fh),
            eraseMode = EraseMode.FILL,
            eraseRgb = 0xFFFFFF,
            lines = lines.toList(),
            fontId = "comic_normal",
            textRgb = 0x000000,
            sizePx = 42f,
        )
        return listOf(
            bubble("fake_1", 0.10f, 0.15f, 0.55f, 0.10f, "Merhaba! Bu sahte", "bir çeviridir."),
            bubble("fake_2", 0.35f, 0.45f, 0.55f, 0.10f, "Yazı balona", "sığmalı."),
            bubble("fake_3", 0.10f, 0.75f, 0.60f, 0.08f, "ç ğ ı İ ö ş ü"),
        )
    }

    override fun shutdown() {}
}

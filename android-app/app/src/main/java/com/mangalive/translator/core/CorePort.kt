package com.mangalive.translator.core

/**
 * Rust çekirdeğinin Kotlin tarafındaki sözleşmesi (SPEC.md §6).
 * Aşama 2'de [FakeCore] uygular; UniFFI bağlayıcıları hazır olunca bir adaptör bunu uygular.
 */
interface CorePort {
    /** Her karede. grayThumb: 1/8 ölçek, 1 bayt/piksel; çağrı dönene kadar geçerlidir (yeniden kullanılır). */
    fun onScrollTick(grayThumb: ByteArray, w: Int, h: Int, timestampMs: Long): TickResult

    /** Yalnızca needsKeyframe iken, yalnızca istenen ROI. Bloklayıcı; çalışan thread'den çağrılır. */
    fun onKeyframe(frameId: Long, timestampMs: Long, roi: Rect, roiRgba: ByteArray): KeyframeResult

    /** Render döngüsü çağırır; bbox'lar güncel kameradan türetilmiş ekran koordinatıdır. */
    fun renderCommands(nowMs: Long): List<RenderCommand>

    fun shutdown()
}

package com.mangalive.translator.core

// SPEC.md §5 ile birebir (rust-core/src/lib.rs tipleri). Ekran koordinatı: piksel, sol-üst orijin.

data class Rect(val x: Float, val y: Float, val w: Float, val h: Float)

data class TickResult(
    val dx: Float,
    val dy: Float,
    val confidence: Float,
    val isPageTurn: Boolean,
    val lostTrack: Boolean,
    val needsKeyframe: Boolean,
    val keyframeRoi: Rect?,
)

data class KeyframeResult(val newRegionCount: Int)

enum class EraseMode { FILL, FEATHERED_FILL, INPAINT }

data class RenderCommand(
    val regionId: String,
    val bbox: Rect,
    val eraseMode: EraseMode,
    val eraseRgb: Int,
    val lines: List<String>,
    val fontId: String,
    val textRgb: Int,
    val sizePx: Float,
)

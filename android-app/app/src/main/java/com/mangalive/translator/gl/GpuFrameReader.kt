package com.mangalive.translator.gl

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES30
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import com.mangalive.translator.core.Rect
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import kotlin.math.ceil
import kotlin.math.floor

class RoiPixels(val rect: Rect, val rgba: ByteArray)

fun interface FrameListener {
    /** GL thread'inde çağrılır; reader.readThumb()/readRoi() bu çağrı içinde güvenle kullanılabilir. */
    fun onFrame(reader: GpuFrameReader, frameId: Long, timestampMs: Long)
}

/**
 * MediaProjection yüzeyini (SurfaceTexture) GPU'da okur (SPEC.md §3):
 *  - readThumb(): ekranın üst (thumbW*scale) x (thumbH*scale) bölgesini 4x4 kutu süzgeçle 1/scale küçültür, gri döner.
 *    Bölge scale'in tam katı seçildiği için ölçek iki eksende de tam `scale`'dir (tracker dy = dy_thumb * scale).
 *  - readRoi(): istenen şeridi tam çözünürlükte RGBA döner.
 * Tam kare CPU'ya hiç okunmaz.
 */
class GpuFrameReader(
    val screenW: Int,
    val screenH: Int,
    private val listener: FrameListener,
    val thumbScale: Int = 8,
) {
    val thumbW = screenW / thumbScale
    val thumbH = screenH / thumbScale

    private val thread = HandlerThread("gl-capture").also { it.start() }
    val handler = Handler(thread.looper)

    @Volatile var lastFrameId = 0L
        private set

    private lateinit var surface: Surface
    private lateinit var st: SurfaceTexture
    private var display: EGLDisplay = EGL14.EGL_NO_DISPLAY
    private var context: EGLContext = EGL14.EGL_NO_CONTEXT
    private var pbuffer: EGLSurface = EGL14.EGL_NO_SURFACE
    private var oesTex = 0
    private var program = 0
    private var vbo = 0
    private var thumbFbo = 0
    private var roiFbo = 0
    private var uTex = 0
    private var uRect = 0
    private var uTexMatrix = 0
    private var uTapStep = 0
    private var uMode = 0
    private val texMatrix = FloatArray(16)

    private val thumbBuf = ByteBuffer.allocateDirect(thumbW * thumbH * 4).order(ByteOrder.nativeOrder())
    private val roiBuf = ByteBuffer.allocateDirect(screenW * screenH * 4).order(ByteOrder.nativeOrder())
    private val thumbOut = ByteArray(thumbW * thumbH)

    /** VirtualDisplay'in hedef yüzeyini döndürür (bloklar). */
    fun start(): Surface {
        val latch = CountDownLatch(1)
        handler.post { initGl(); latch.countDown() }
        latch.await()
        return surface
    }

    fun stop() {
        handler.post {
            st.release()
            surface.release()
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            EGL14.eglDestroySurface(display, pbuffer)
            EGL14.eglDestroyContext(display, context)
            EGL14.eglTerminate(display)
            thread.quitSafely()
        }
    }

    /** Dönen dizi bir sonraki çağrıya kadar geçerlidir (yeniden kullanılır). GL thread'inde çağrılmalı. */
    fun readThumb(): ByteArray {
        val rect = floatArrayOf(
            0f, 0f,
            thumbW * thumbScale / screenW.toFloat(),
            thumbH * thumbScale / screenH.toFloat(),
        )
        draw(thumbFbo, thumbW, thumbH, rect, mode = 0)
        thumbBuf.clear()
        GLES30.glReadPixels(0, 0, thumbW, thumbH, GLES30.GL_RGBA, GLES30.GL_UNSIGNED_BYTE, thumbBuf)
        for (i in thumbOut.indices) thumbOut[i] = thumbBuf.get(i * 4)
        return thumbOut
    }

    /** ROI ekran koordinatındadır; ekran sınırına kırpılır, gerçek dikdörtgen sonuçta döner. GL thread'inde çağrılmalı. */
    fun readRoi(roi: Rect): RoiPixels {
        val x0 = floor(roi.x).toInt().coerceIn(0, screenW - 1)
        val y0 = floor(roi.y).toInt().coerceIn(0, screenH - 1)
        val x1 = ceil(roi.x + roi.w).toInt().coerceIn(x0 + 1, screenW)
        val y1 = ceil(roi.y + roi.h).toInt().coerceIn(y0 + 1, screenH)
        val w = x1 - x0
        val h = y1 - y0
        val rect = floatArrayOf(x0 / screenW.toFloat(), y0 / screenH.toFloat(), w / screenW.toFloat(), h / screenH.toFloat())
        draw(roiFbo, w, h, rect, mode = 1)
        roiBuf.clear()
        GLES30.glReadPixels(0, 0, w, h, GLES30.GL_RGBA, GLES30.GL_UNSIGNED_BYTE, roiBuf)
        val out = ByteArray(w * h * 4)
        roiBuf.position(0)
        roiBuf.get(out)
        return RoiPixels(Rect(x0.toFloat(), y0.toFloat(), w.toFloat(), h.toFloat()), out)
    }

    // ---- GL kurulumu -------------------------------------------------------------------------

    private fun initGl() {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        val ver = IntArray(2)
        check(EGL14.eglInitialize(display, ver, 0, ver, 1)) { "eglInitialize" }
        val cfgAttrs = intArrayOf(
            EGL14.EGL_RENDERABLE_TYPE, EGLExt.EGL_OPENGL_ES3_BIT_KHR,
            EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT,
            EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8, EGL14.EGL_ALPHA_SIZE, 8,
            EGL14.EGL_NONE,
        )
        val cfgs = arrayOfNulls<EGLConfig>(1)
        val num = IntArray(1)
        check(EGL14.eglChooseConfig(display, cfgAttrs, 0, cfgs, 0, 1, num, 0) && num[0] > 0) { "eglChooseConfig" }
        context = EGL14.eglCreateContext(
            display, cfgs[0], EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 3, EGL14.EGL_NONE), 0,
        )
        pbuffer = EGL14.eglCreatePbufferSurface(
            display, cfgs[0], intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0,
        )
        check(EGL14.eglMakeCurrent(display, pbuffer, pbuffer, context)) { "eglMakeCurrent" }

        val tex = IntArray(1)
        GLES30.glGenTextures(1, tex, 0)
        oesTex = tex[0]
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTex)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE)

        st = SurfaceTexture(oesTex)
        st.setDefaultBufferSize(screenW, screenH)
        surface = Surface(st)

        program = linkProgram(VERTEX_SRC, FRAGMENT_SRC)
        uTex = GLES30.glGetUniformLocation(program, "uTex")
        uRect = GLES30.glGetUniformLocation(program, "uRect")
        uTexMatrix = GLES30.glGetUniformLocation(program, "uTexMatrix")
        uTapStep = GLES30.glGetUniformLocation(program, "uTapStep")
        uMode = GLES30.glGetUniformLocation(program, "uMode")

        val quad = floatArrayOf(0f, 0f, 1f, 0f, 0f, 1f, 1f, 1f)
        val qb = ByteBuffer.allocateDirect(quad.size * 4).order(ByteOrder.nativeOrder())
        qb.asFloatBuffer().put(quad)
        val vb = IntArray(1)
        GLES30.glGenBuffers(1, vb, 0)
        vbo = vb[0]
        GLES30.glBindBuffer(GLES30.GL_ARRAY_BUFFER, vbo)
        GLES30.glBufferData(GLES30.GL_ARRAY_BUFFER, quad.size * 4, qb, GLES30.GL_STATIC_DRAW)

        thumbFbo = makeFbo(thumbW, thumbH)
        roiFbo = makeFbo(screenW, screenH)

        st.setOnFrameAvailableListener({ t ->
            t.updateTexImage()
            t.getTransformMatrix(texMatrix)
            lastFrameId++
            listener.onFrame(this, lastFrameId, t.timestamp / 1_000_000L)
        }, handler)
    }

    private fun draw(fbo: Int, outW: Int, outH: Int, rect: FloatArray, mode: Int) {
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, fbo)
        GLES30.glViewport(0, 0, outW, outH)
        GLES30.glUseProgram(program)
        GLES30.glActiveTexture(GLES30.GL_TEXTURE0)
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTex)
        GLES30.glUniform1i(uTex, 0)
        GLES30.glUniform4f(uRect, rect[0], rect[1], rect[2], rect[3])
        GLES30.glUniformMatrix4fv(uTexMatrix, 1, false, texMatrix, 0)
        // 4x4 kutu süzgeç: blok boyutunun dörtte biri adımla (doku uzayında)
        GLES30.glUniform2f(uTapStep, thumbScale / 4f / screenW, thumbScale / 4f / screenH)
        GLES30.glUniform1i(uMode, mode)
        GLES30.glBindBuffer(GLES30.GL_ARRAY_BUFFER, vbo)
        GLES30.glEnableVertexAttribArray(0)
        GLES30.glVertexAttribPointer(0, 2, GLES30.GL_FLOAT, false, 0, 0)
        GLES30.glDrawArrays(GLES30.GL_TRIANGLE_STRIP, 0, 4)
    }

    private fun makeFbo(w: Int, h: Int): Int {
        val tex = IntArray(1)
        GLES30.glGenTextures(1, tex, 0)
        GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, tex[0])
        GLES30.glTexImage2D(GLES30.GL_TEXTURE_2D, 0, GLES30.GL_RGBA8, w, h, 0, GLES30.GL_RGBA, GLES30.GL_UNSIGNED_BYTE, null)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_NEAREST)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_2D, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_NEAREST)
        val fb = IntArray(1)
        GLES30.glGenFramebuffers(1, fb, 0)
        GLES30.glBindFramebuffer(GLES30.GL_FRAMEBUFFER, fb[0])
        GLES30.glFramebufferTexture2D(GLES30.GL_FRAMEBUFFER, GLES30.GL_COLOR_ATTACHMENT0, GLES30.GL_TEXTURE_2D, tex[0], 0)
        check(GLES30.glCheckFramebufferStatus(GLES30.GL_FRAMEBUFFER) == GLES30.GL_FRAMEBUFFER_COMPLETE) { "FBO eksik" }
        return fb[0]
    }

    private fun compile(type: Int, src: String): Int {
        val s = GLES30.glCreateShader(type)
        GLES30.glShaderSource(s, src)
        GLES30.glCompileShader(s)
        val ok = IntArray(1)
        GLES30.glGetShaderiv(s, GLES30.GL_COMPILE_STATUS, ok, 0)
        check(ok[0] != 0) { GLES30.glGetShaderInfoLog(s) }
        return s
    }

    private fun linkProgram(vs: String, fs: String): Int {
        val p = GLES30.glCreateProgram()
        GLES30.glAttachShader(p, compile(GLES30.GL_VERTEX_SHADER, vs))
        GLES30.glAttachShader(p, compile(GLES30.GL_FRAGMENT_SHADER, fs))
        GLES30.glLinkProgram(p)
        val ok = IntArray(1)
        GLES30.glGetProgramiv(p, GLES30.GL_LINK_STATUS, ok, 0)
        check(ok[0] != 0) { GLES30.glGetProgramInfoLog(p) }
        return p
    }

    private companion object {
        // Çıkış satır 0 = ekranın üstü olacak şekilde: t=0 -> FBO'nun alt satırı (glReadPixels ilk okuduğu).
        const val VERTEX_SRC = """#version 300 es
layout(location = 0) in vec2 aST;
uniform vec4 uRect;
uniform mat4 uTexMatrix;
out vec2 vTex;
void main() {
    vec2 src = vec2(uRect.x + aST.x * uRect.z, uRect.y + aST.y * uRect.w);
    vTex = (uTexMatrix * vec4(src.x, 1.0 - src.y, 0.0, 1.0)).xy;
    gl_Position = vec4(aST.x * 2.0 - 1.0, aST.y * 2.0 - 1.0, 0.0, 1.0);
}
"""
        const val FRAGMENT_SRC = """#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES uTex;
uniform vec2 uTapStep;
uniform int uMode;
in vec2 vTex;
out vec4 outColor;
void main() {
    if (uMode == 1) { outColor = texture(uTex, vTex); return; }
    float g = 0.0;
    for (int i = 0; i < 4; i++) {
        for (int j = 0; j < 4; j++) {
            vec3 c = texture(uTex, vTex + vec2(float(i) - 1.5, float(j) - 1.5) * uTapStep).rgb;
            g += dot(c, vec3(0.299, 0.587, 0.114));
        }
    }
    g /= 16.0;
    outColor = vec4(g, g, g, 1.0);
}
"""
    }
}

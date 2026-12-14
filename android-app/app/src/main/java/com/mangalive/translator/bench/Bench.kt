package com.mangalive.translator.bench

import android.os.SystemClock
import android.util.Log
import java.util.Locale

/**
 * Aşama başına süre ölçümü (SPEC.md §2, §10). Her `reportEveryMs`'de p50/p95'i JSON satırı olarak
 * Logcat'e yazar:  adb logcat -s bench
 */
class Bench(private val reportEveryMs: Long = 2000L) {
    private class Series { val v = DoubleArray(4096); var n = 0 }

    private val series = LinkedHashMap<String, Series>()
    private val counters = LinkedHashMap<String, Long>()
    private var lastReport = SystemClock.elapsedRealtime()

    @Synchronized fun record(stage: String, ms: Double) {
        val s = series.getOrPut(stage) { Series() }
        if (s.n < s.v.size) s.v[s.n++] = ms
    }

    @Synchronized fun count(name: String) {
        counters[name] = (counters[name] ?: 0L) + 1L
    }

    inline fun <T> time(stage: String, block: () -> T): T {
        val t0 = System.nanoTime()
        val r = block()
        record(stage, (System.nanoTime() - t0) / 1e6)
        return r
    }

    @Synchronized fun maybeReport() {
        val now = SystemClock.elapsedRealtime()
        if (now - lastReport < reportEveryMs) return
        lastReport = now
        val sb = StringBuilder("{\"schema_version\":2,\"stages\":{")
        var first = true
        for ((name, s) in series) {
            if (s.n == 0) continue
            val sorted = s.v.copyOf(s.n).also { it.sort() }
            fun pct(p: Double) = sorted[minOf(sorted.size - 1, (sorted.size * p).toInt())]
            if (!first) sb.append(',')
            first = false
            sb.append(String.format(Locale.US, "\"%s\":{\"n\":%d,\"p50\":%.3f,\"p95\":%.3f}", name, s.n, pct(0.5), pct(0.95)))
            s.n = 0
        }
        sb.append("},\"counters\":{")
        sb.append(counters.entries.joinToString(",") { "\"${it.key}\":${it.value}" })
        sb.append("}}")
        Log.i("bench", sb.toString())
    }
}

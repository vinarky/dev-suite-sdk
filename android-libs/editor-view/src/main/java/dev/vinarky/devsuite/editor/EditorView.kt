package dev.vinarky.devsuite.editor

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.util.AttributeSet
import android.util.TypedValue
import android.view.View
import dev.vinarky.devsuite.core.EditorNativeHandle

class EditorView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs), AutoCloseable {
    private val editor = EditorNativeHandle.create()
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.DKGRAY
        textSize = TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_SP,
            14f,
            resources.displayMetrics,
        )
    }

    var text: String = ""
        private set

    var highlights: List<SyntaxHighlightSpan> = emptyList()
        private set

    fun setText(source: String): Boolean {
        if (!editor.setText(source)) return false

        syncFromNative()
        return true
    }

    fun replaceText(startUtf16: Int, endUtf16: Int, replacement: String): Boolean {
        if (!editor.replaceUtf16(startUtf16, endUtf16, replacement)) {
            return false
        }

        syncFromNative()
        return true
    }

    fun undo(): Boolean {
        if (!editor.undo()) return false

        syncFromNative()
        return true
    }

    fun redo(): Boolean {
        if (!editor.redo()) return false

        syncFromNative()
        return true
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)

        val lineHeight = textPaint.textSize * 1.4f
        var lineStart = 0
        var baseline = paddingTop + textPaint.textSize
        while (lineStart <= text.length) {
            val newline = text.indexOf('\n', lineStart)
            val lineEnd = if (newline == -1) text.length else newline
            drawLine(canvas, lineStart, lineEnd, baseline)
            if (newline == -1) break
            lineStart = newline + 1
            baseline += lineHeight
        }
    }

    override fun close() {
        editor.close()
    }

    private fun syncFromNative() {
        text = editor.getText()
        updateHighlights()
        invalidate()
    }

    private fun updateHighlights() {
        val values = editor.highlights()
        highlights = values.asList()
            .chunked(3)
            .filter { it.size == 3 && it[0] >= 0 && it[1] >= it[0] && it[1] <= text.length }
            .mapNotNull { values ->
                SyntaxHighlightKind.fromNative(values[2])?.let {
                    SyntaxHighlightSpan(values[0], values[1], it)
                }
            }
    }

    private fun drawLine(canvas: Canvas, start: Int, end: Int, baseline: Float) {
        var cursor = start
        var x = paddingLeft.toFloat()
        for (span in highlights) {
            if (span.end <= start) continue
            if (span.start >= end) break

            val spanStart = maxOf(start, span.start)
            val spanEnd = minOf(end, span.end)
            if (spanStart > cursor) {
                canvas.drawText(text, cursor, spanStart, x, baseline, textPaint)
                x += textPaint.measureText(text, cursor, spanStart)
            }

            val originalColor = textPaint.color
            textPaint.color = span.kind.color
            canvas.drawText(text, spanStart, spanEnd, x, baseline, textPaint)
            x += textPaint.measureText(text, spanStart, spanEnd)
            textPaint.color = originalColor
            cursor = spanEnd
        }

        if (cursor < end) {
            canvas.drawText(text, cursor, end, x, baseline, textPaint)
        }
    }
}

data class SyntaxHighlightSpan(val start: Int, val end: Int, val kind: SyntaxHighlightKind)

enum class SyntaxHighlightKind(val nativeValue: Int, val color: Int) {
    KEY(1, Color.rgb(156, 39, 176)),
    STRING(2, Color.rgb(46, 125, 50)),
    NUMBER(3, Color.rgb(21, 101, 192)),
    CONSTANT(4, Color.rgb(198, 40, 40)),
    COMMENT(5, Color.GRAY),
    ;

    companion object {
        fun fromNative(value: Int): SyntaxHighlightKind? =
            entries.firstOrNull { it.nativeValue == value }
    }
}

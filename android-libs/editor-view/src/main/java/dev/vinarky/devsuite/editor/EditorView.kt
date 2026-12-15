package dev.vinarky.devsuite.editor

import android.content.Context
import android.text.InputType
import android.util.AttributeSet
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.OverScroller
import dev.vinarky.devsuite.core.EditorNativeHandle

class EditorView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : SurfaceView(context, attrs), SurfaceHolder.Callback, AutoCloseable {

    private val editor = EditorNativeHandle.create()
    private val scroller = OverScroller(context)
    private var lastFlingX = 0
    private var lastFlingY = 0
    private var composingStartUtf16 = -1
    private var composingEndUtf16 = -1

    private val gestureDetector = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent): Boolean {
                if (!scroller.isFinished) {
                    scroller.abortAnimation()
                }
                return true
            }

            override fun onSingleTapUp(e: MotionEvent): Boolean {
                clearComposingRange()
                editor.tapAt(e.x, e.y)
                requestFocus()
                showSoftInput()
                return true
            }

            override fun onScroll(
                e1: MotionEvent?,
                e2: MotionEvent,
                distanceX: Float,
                distanceY: Float,
            ): Boolean {
                editor.scrollBy(distanceX, distanceY)
                return true
            }

            override fun onFling(
                e1: MotionEvent?,
                e2: MotionEvent,
                velocityX: Float,
                velocityY: Float,
            ): Boolean {
                lastFlingX = 0
                lastFlingY = 0
                scroller.fling(
                    0,
                    0,
                    (-velocityX).toInt(),
                    (-velocityY).toInt(),
                    -50_000,
                    50_000,
                    -200_000,
                    200_000,
                )
                postOnAnimation(flingRunnable)
                return true
            }
        },
    )

    private val flingRunnable = object : Runnable {
        override fun run() {
            if (!scroller.computeScrollOffset()) return
            val dx = (scroller.currX - lastFlingX).toFloat()
            val dy = (scroller.currY - lastFlingY).toFloat()
            lastFlingX = scroller.currX
            lastFlingY = scroller.currY
            if (dx != 0f || dy != 0f) {
                editor.scrollBy(dx, dy)
            }
            if (!scroller.isFinished) {
                postOnAnimation(this)
            }
        }
    }

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        holder.addCallback(this)
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        val width = width.coerceAtLeast(1)
        val height = height.coerceAtLeast(1)
        editor.attachSurface(holder.surface, width, height, resources.displayMetrics.density)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        editor.resizeSurface(width, height)
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        removeCallbacks(flingRunnable)
        scroller.abortAnimation()
        editor.detachSurface()
    }

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or
            InputType.TYPE_TEXT_FLAG_MULTI_LINE or
            InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        return NativeInputConnection()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        return gestureDetector.onTouchEvent(event) || super.onTouchEvent(event)
    }

    fun nativeHandle(): EditorNativeHandle = editor

    fun setTheme(themeName: String): Boolean = editor.setTheme(themeName)

    fun replaceAll(pattern: String, replacement: String, useRegex: Boolean = false): Int {
        clearComposingRange()
        return editor.replaceAll(pattern, replacement, useRegex)
    }

    fun setLanguage(languageName: String): Boolean {
        clearComposingRange()
        return editor.setLanguage(languageName)
    }

    fun loadLanguagePackDir(packDir: String): Boolean {
        clearComposingRange()
        return editor.loadLanguagePackDir(packDir)
    }

    fun loadDynamicLanguage(
        name: String,
        libraryPath: String,
        symbolName: String = "",
        highlightsScm: String,
    ): Boolean {
        clearComposingRange()
        return editor.loadDynamicLanguage(name, libraryPath, symbolName, highlightsScm)
    }

    fun setText(source: String): Boolean {
        clearComposingRange()
        return editor.setText(source)
    }

    fun replaceText(startUtf16: Int, endUtf16: Int, replacement: String): Boolean {
        clearComposingRange()
        return editor.replaceUtf16(startUtf16, endUtf16, replacement)
    }

    fun undo(): Boolean {
        clearComposingRange()
        return editor.undo()
    }

    fun redo(): Boolean {
        clearComposingRange()
        return editor.redo()
    }

    override fun close() {
        removeCallbacks(flingRunnable)
        editor.close()
    }

    private fun clearComposingRange() {
        composingStartUtf16 = -1
        composingEndUtf16 = -1
    }

    private fun showSoftInput() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    private inner class NativeInputConnection : BaseInputConnection(this, true) {
        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val committed = text?.toString().orEmpty()
            val start = if (composingStartUtf16 >= 0) composingStartUtf16 else editor.getCursorUtf16()
            val end = if (composingEndUtf16 >= start) composingEndUtf16 else start
            clearComposingRange()
            return editor.replaceUtf16(start, end, committed)
        }

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val composing = text?.toString().orEmpty()
            val start = if (composingStartUtf16 >= 0) composingStartUtf16 else editor.getCursorUtf16()
            val end = if (composingEndUtf16 >= start) composingEndUtf16 else start
            if (!editor.replaceUtf16(start, end, composing)) return false
            if (composing.isEmpty()) {
                clearComposingRange()
            } else {
                composingStartUtf16 = start
                composingEndUtf16 = start + composing.length
            }
            return true
        }

        override fun finishComposingText(): Boolean {
            clearComposingRange()
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            clearComposingRange()
            return editor.deleteSurroundingUtf16(
                beforeLength.coerceAtLeast(0),
                afterLength.coerceAtLeast(0),
            )
        }

        override fun getTextBeforeCursor(n: Int, flags: Int): CharSequence =
            editor.getTextBeforeCursor(n.coerceIn(0, 1024))

        override fun getTextAfterCursor(n: Int, flags: Int): CharSequence =
            editor.getTextAfterCursor(n.coerceIn(0, 1024))

        override fun getSelectedText(flags: Int): CharSequence? =
            editor.getSelectedText().ifEmpty { null }

        override fun setSelection(start: Int, end: Int): Boolean {
            clearComposingRange()
            return editor.setSelectionUtf16(start, end)
        }

        override fun getExtractedText(request: ExtractedTextRequest?, flags: Int): ExtractedText {
            val before = editor.getTextBeforeCursor(256)
            val after = editor.getTextAfterCursor(256)
            return ExtractedText().apply {
                text = before + after
                startOffset = 0
                selectionStart = before.length
                selectionEnd = before.length
            }
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN) {
                when (event.keyCode) {
                    KeyEvent.KEYCODE_DEL -> return deleteSurroundingText(1, 0)
                    KeyEvent.KEYCODE_ENTER -> return commitText("\n", 1)
                    else -> {
                        val unicode = event.unicodeChar
                        if (unicode > 0) {
                            return commitText(String(Character.toChars(unicode)), 1)
                        }
                    }
                }
            }
            return super.sendKeyEvent(event)
        }
    }
}

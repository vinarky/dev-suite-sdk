package com.vinarky.devsuite.editor

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Color
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.text.InputType
import android.util.AttributeSet
import android.view.ActionMode
import android.view.GestureDetector
import android.view.HapticFeedbackConstants
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.ExtractedText
import android.view.inputmethod.ExtractedTextRequest
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.ArrayAdapter
import android.widget.FrameLayout
import android.widget.ListPopupWindow
import android.widget.Magnifier
import android.widget.OverScroller
import com.vinarky.devsuite.core.EditorNativeHandle

class EditorView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    private var useTextureView: Boolean = true,
) : FrameLayout(context, attrs), AutoCloseable {

    private val editor = EditorNativeHandle.create()
    private val scroller = OverScroller(context)
    private var lastFlingX = 0
    private var lastFlingY = 0
    private var composingStartUtf16 = -1
    private var composingEndUtf16 = -1
    private var isSelectingByDrag = false
    private var selectionActionMode: ActionMode? = null
    private var lastTouchX = 0f
    private var lastTouchY = 0f
    private var fontScale = 1.0f
    private var renderSurfaceHost: View? = null
    private var textureSurface: Surface? = null
    private var magnifier: Magnifier? = null
    private val handleSizePx = (24f * resources.displayMetrics.density).toInt().coerceAtLeast(36)
    private val startHandle = createSelectionHandleView(isStart = true)
    private val endHandle = createSelectionHandleView(isStart = false)

    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(detector: ScaleGestureDetector): Boolean {
                fontScale = (fontScale * detector.scaleFactor).coerceIn(0.6f, 2.5f)
                editor.setFontScale(fontScale)
                return true
            }
        },
    )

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
                dismissActionMode()
                if (editor.toggleFoldAtPoint(e.x, e.y)) {
                    updateSelectionHandles()
                    return true
                }
                editor.tapAt(e.x, e.y)
                updateSelectionHandles()
                if (!hasFocus()) {
                    requestFocus()
                }
                showSoftInput()
                return true
            }

            override fun onSingleTapConfirmed(e: MotionEvent): Boolean = true

            override fun onDoubleTap(e: MotionEvent): Boolean {
                clearComposingRange()
                lastTouchX = e.x
                lastTouchY = e.y
                editor.selectWordAt(e.x, e.y)
                updateSelectionHandles()
                requestFocus()
                showSoftInput()
                showSelectionActionMode()
                return true
            }

            override fun onLongPress(e: MotionEvent) {
                clearComposingRange()
                lastTouchX = e.x
                lastTouchY = e.y
                isSelectingByDrag = true
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                editor.selectWordAt(e.x, e.y)
                updateSelectionHandles()
                showMagnifierAt(e.x, e.y)
                requestFocus()
                showSelectionActionMode()
            }

            override fun onScroll(
                e1: MotionEvent?,
                e2: MotionEvent,
                distanceX: Float,
                distanceY: Float,
            ): Boolean {
                editor.scrollBy(distanceX, distanceY)
                updateSelectionHandles()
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
                updateSelectionHandles()
            }
            if (!scroller.isFinished) {
                postOnAnimation(this)
            }
        }
    }

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        }
        val isNight = (resources.configuration.uiMode and
            android.content.res.Configuration.UI_MODE_NIGHT_MASK) ==
            android.content.res.Configuration.UI_MODE_NIGHT_YES
        editor.setTheme(if (isNight) "one_dark" else "one_light")
        val typedValue = android.util.TypedValue()
        val surfaceAttrId = context.resources.getIdentifier("colorSurface", "attr", context.packageName)
        if (surfaceAttrId != 0 && context.theme.resolveAttribute(surfaceAttrId, typedValue, true)) {
            val surfaceArgb = if (typedValue.resourceId != 0) {
                context.getColor(typedValue.resourceId)
            } else {
                typedValue.data
            }
            if (background == null) {
                setBackgroundColor(surfaceArgb)
            }
        } else if (background == null) {
            setBackgroundColor(editor.getThemeBackgroundArgb())
        }
        installRenderSurface()
        addView(startHandle, LayoutParams(handleSizePx, handleSizePx))
        addView(endHandle, LayoutParams(handleSizePx, handleSizePx))
    }

    fun setUseTextureView(enabled: Boolean) {
        if (useTextureView == enabled) return
        useTextureView = enabled
        installRenderSurface()
    }

    private fun installRenderSurface() {
        renderSurfaceHost?.let { removeView(it) }
        textureSurface?.release()
        textureSurface = null
        val surfaceView: View = if (useTextureView) {
            TextureView(context).apply {
                isOpaque = true
                surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                    override fun onSurfaceTextureAvailable(
                        surfaceTexture: SurfaceTexture,
                        w: Int,
                        h: Int,
                    ) {
                        textureSurface?.release()
                        val s = Surface(surfaceTexture)
                        textureSurface = s
                        editor.attachSurface(
                            s,
                            w.coerceAtLeast(1),
                            h.coerceAtLeast(1),
                            resources.displayMetrics.density,
                        )
                        editor.setFocused(hasFocus())
                    }

                    override fun onSurfaceTextureSizeChanged(
                        surfaceTexture: SurfaceTexture,
                        w: Int,
                        h: Int,
                    ) {
                        editor.resizeSurface(w.coerceAtLeast(1), h.coerceAtLeast(1))
                        updateSelectionHandles()
                    }

                    override fun onSurfaceTextureDestroyed(surfaceTexture: SurfaceTexture): Boolean {
                        dismissMagnifier()
                        dismissActionMode()
                        removeCallbacks(flingRunnable)
                        scroller.abortAnimation()
                        editor.detachSurface()
                        textureSurface?.release()
                        textureSurface = null
                        return true
                    }

                    override fun onSurfaceTextureUpdated(surfaceTexture: SurfaceTexture) = Unit
                }
            }
        } else {
            SurfaceView(context).apply {
                holder.addCallback(
                    object : SurfaceHolder.Callback {
                        override fun surfaceCreated(holder: SurfaceHolder) {
                            val w = width.coerceAtLeast(1)
                            val h = height.coerceAtLeast(1)
                            editor.attachSurface(
                                holder.surface,
                                w,
                                h,
                                resources.displayMetrics.density,
                            )
                            editor.setFocused(hasFocus())
                        }

                        override fun surfaceChanged(
                            holder: SurfaceHolder,
                            format: Int,
                            width: Int,
                            height: Int,
                        ) {
                            editor.resizeSurface(width.coerceAtLeast(1), height.coerceAtLeast(1))
                            updateSelectionHandles()
                        }

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            dismissMagnifier()
                            dismissActionMode()
                            removeCallbacks(flingRunnable)
                            scroller.abortAnimation()
                            editor.detachSurface()
                        }
                    },
                )
            }
        }
        renderSurfaceHost = surfaceView
        addView(
            surfaceView,
            0,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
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
        scaleDetector.onTouchEvent(event)
        if (scaleDetector.isInProgress) {
            return true
        }
        if (isSelectingByDrag) {
            when (event.actionMasked) {
                MotionEvent.ACTION_MOVE -> {
                    lastTouchX = event.x
                    lastTouchY = event.y
                    editor.extendSelectionAt(event.x, event.y)
                    updateSelectionHandles()
                    showMagnifierAt(event.x, event.y)
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    isSelectingByDrag = false
                    dismissMagnifier()
                    showSelectionActionMode()
                    return true
                }
            }
        }
        return gestureDetector.onTouchEvent(event) || super.onTouchEvent(event)
    }

    override fun onFocusChanged(
        gainFocus: Boolean,
        direction: Int,
        previouslyFocusedRect: Rect?,
    ) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        editor.setFocused(gainFocus)
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        // Restore cursor blink/visibility after floating window, split-screen, or config switches.
        if (hasWindowFocus) {
            editor.setFocused(hasFocus() || isFocused)
        } else {
            editor.setFocused(false)
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (handleEditorKeyEvent(event)) return true
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_TAB) return true
        return super.onKeyUp(keyCode, event)
    }

    private fun handleEditorKeyEvent(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN) return false
        if (!hasFocus()) {
            requestFocus()
            editor.setFocused(true)
        }
        val shift = event.isShiftPressed
        val ctrl = event.isCtrlPressed
        when (event.keyCode) {
            KeyEvent.KEYCODE_DPAD_LEFT -> {
                clearComposingRange()
                editor.moveCursor(0, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_DPAD_RIGHT -> {
                clearComposingRange()
                editor.moveCursor(1, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_DPAD_UP -> {
                clearComposingRange()
                editor.moveCursor(2, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_DPAD_DOWN -> {
                clearComposingRange()
                editor.moveCursor(3, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_MOVE_HOME -> {
                clearComposingRange()
                editor.moveCursor(4, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_MOVE_END -> {
                clearComposingRange()
                editor.moveCursor(5, shift)
                if (!shift) dismissActionMode()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_A -> if (ctrl) {
                selectAll()
                updateSelectionHandles()
                return true
            }
            KeyEvent.KEYCODE_C -> if (ctrl) return copySelection()
            KeyEvent.KEYCODE_X -> if (ctrl) {
                val ok = cutSelection()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_V -> if (ctrl) {
                val ok = pasteFromClipboard()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_Z -> if (ctrl) {
                val ok = undo()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_Y -> if (ctrl) {
                val ok = redo()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_DEL -> {
                clearComposingRange()
                dismissActionMode()
                val ok = editor.deleteSurroundingUtf16(1, 0)
                if (ok) notifyTextChanged()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_ENTER -> {
                clearComposingRange()
                dismissActionMode()
                val ok = editor.commitText("\n")
                if (ok) notifyTextChanged()
                updateSelectionHandles()
                return ok
            }
            KeyEvent.KEYCODE_TAB -> {
                clearComposingRange()
                dismissActionMode()
                val ok = editor.commitText("  ")
                if (ok) notifyTextChanged()
                updateSelectionHandles()
                return ok
            }
        }
        if (!ctrl) {
            val unicode = event.unicodeChar
            if (unicode > 0) {
                clearComposingRange()
                dismissActionMode()
                val ok = editor.commitText(String(Character.toChars(unicode)))
                if (ok) notifyTextChanged()
                updateSelectionHandles()
                return ok
            }
        }
        return false
    }

    fun nativeHandle(): EditorNativeHandle = editor

    fun setTheme(themeName: String): Boolean {
        val ok = editor.setTheme(themeName)
        if (ok) setBackgroundColor(editor.getThemeBackgroundArgb())
        return ok
    }

    fun setThemeJson(json: String): Boolean {
        val ok = editor.setThemeJson(json)
        if (ok) {
            setBackgroundColor(editor.getThemeBackgroundArgb())
            val cursorMatch = Regex(""""cursor"\s*:\s*"#([0-9A-Fa-f]{6,8})"""").find(json)
            if (cursorMatch != null) {
                val hex = cursorMatch.groupValues[1]
                val parsed = if (hex.length == 8) {
                    runCatching {
                        val r = hex.substring(0, 2).toInt(16)
                        val g = hex.substring(2, 4).toInt(16)
                        val b = hex.substring(4, 6).toInt(16)
                        Color.argb(255, r, g, b)
                    }.getOrNull()
                } else {
                    runCatching { Color.parseColor("#$hex") }.getOrNull()
                }
                if (parsed != null) {
                    (startHandle.background as? GradientDrawable)?.setColor(parsed)
                    (endHandle.background as? GradientDrawable)?.setColor(parsed)
                }
            }
        }
        return ok
    }

    fun createTab(text: String = "", languageName: String = "plaintext"): Int {
        clearComposingRange()
        dismissActionMode()
        return editor.createTab(text, languageName)
    }

    fun switchTab(tabId: Int): Boolean {
        clearComposingRange()
        dismissActionMode()
        return editor.switchTab(tabId)
    }

    fun closeTab(tabId: Int): Boolean {
        clearComposingRange()
        dismissActionMode()
        return editor.closeTab(tabId)
    }

    fun setSoftWrap(enabled: Boolean) {
        editor.setSoftWrap(enabled)
    }

    fun toggleFoldAtLine(line: Int): Boolean {
        val ok = editor.toggleFoldAtLine(line)
        updateSelectionHandles()
        return ok
    }

    fun addFoldRange(startLine: Int, endLine: Int) {
        editor.addFoldRange(startLine, endLine)
    }

    fun clearCustomFolds() {
        editor.clearCustomFolds()
    }

    fun getSelectionCoords(): FloatArray = editor.getSelectionCoords()

    private fun resolveHandleAccentColor(): Int {
        val tv = android.util.TypedValue()
        return if (context.theme.resolveAttribute(android.R.attr.colorAccent, tv, true)) {
            tv.data
        } else {
            Color.parseColor("#00695C")
        }
    }

    private fun createSelectionHandleView(isStart: Boolean): View {
        val density = resources.displayMetrics.density
        val r = handleSizePx * 0.5f
        val drawable = GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadii = if (isStart) {
                // Teardrop pointing to top-right (selection start edge)
                floatArrayOf(r, r, 0f, 0f, r, r, r, r)
            } else {
                // Teardrop pointing to top-left (selection end edge)
                floatArrayOf(0f, 0f, r, r, r, r, r, r)
            }
            setColor(resolveHandleAccentColor())
            setStroke((1.5f * density).toInt().coerceAtLeast(2), Color.WHITE)
        }
        return View(context).apply {
            background = drawable
            visibility = View.GONE
            setOnTouchListener { _, event ->
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        parent?.requestDisallowInterceptTouchEvent(true)
                        performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                        dismissActionMode()
                        true
                    }
                    MotionEvent.ACTION_MOVE -> {
                        val loc = IntArray(2)
                        this@EditorView.getLocationOnScreen(loc)
                        val x = (event.rawX - loc[0]).coerceIn(0f, this@EditorView.width.toFloat())
                        val y = (event.rawY - loc[1]).coerceIn(0f, this@EditorView.height.toFloat())
                        lastTouchX = x
                        lastTouchY = y
                        editor.moveSelectionEndpoint(isStart, x, y)
                        updateSelectionHandles()
                        showMagnifierAt(x, y)
                        true
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        parent?.requestDisallowInterceptTouchEvent(false)
                        dismissMagnifier()
                        showSelectionActionMode()
                        true
                    }
                    else -> false
                }
            }
        }
    }

    private fun updateSelectionHandles() {
        val coords = editor.getSelectionCoords()
        if (coords.size < 5 || coords[0] < 0.5f) {
            startHandle.visibility = View.GONE
            endHandle.visibility = View.GONE
            return
        }
        val half = handleSizePx * 0.5f
        startHandle.visibility = View.VISIBLE
        endHandle.visibility = View.VISIBLE
        startHandle.translationX = coords[1] - half
        startHandle.translationY = coords[2]
        endHandle.translationX = coords[3] - half
        endHandle.translationY = coords[4]
    }

    private fun showMagnifierAt(x: Float, y: Float) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return
        val target = renderSurfaceHost ?: this
        val mag = magnifier ?: if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            Magnifier.Builder(target).build()
        } else {
            @Suppress("DEPRECATION")
            Magnifier(target)
        }.also { magnifier = it }
        mag.show(x.coerceIn(0f, width.toFloat()), y.coerceIn(0f, height.toFloat()))
    }

    private fun dismissMagnifier() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            magnifier?.dismiss()
            magnifier = null
        }
    }

    fun setDiagnostic(line: Int, startCol: Int, endCol: Int, isError: Boolean) {
        editor.setDiagnostic(line, startCol, endCol, isError)
    }

    fun clearDiagnostics() {
        editor.clearDiagnostics()
    }

    data class CompletionCandidate(
        val label: String,
        val insertText: String = label,
        val cursorOffset: Int = insertText.length,
    )

    fun interface CompletionProvider {
        fun getCompletions(prefix: String): List<CompletionCandidate>
    }

    private var onTextChangedListener: (() -> Unit)? = null
    private var completionProvider: CompletionProvider? = null
    private var activeAutocompletePopup: ListPopupWindow? = null
    private var activeAutocompleteAdapter: ArrayAdapter<CompletionCandidate>? = null
    private var activeAutocompleteItems: MutableList<CompletionCandidate> = mutableListOf()
    private var activeAutocompletePrefix: String = ""

    fun setOnTextChangedListener(listener: (() -> Unit)?) {
        onTextChangedListener = listener
    }

    fun setCompletionProvider(provider: CompletionProvider?) {
        completionProvider = provider
    }

    private fun notifyTextChanged() {
        onTextChangedListener?.invoke()
        maybeAutoTriggerAutocomplete()
    }

    private fun maybeAutoTriggerAutocomplete() {
        if (completionProvider == null) return
        val before = editor.getTextBeforeCursor(32)
        val prefix = before.takeLastWhile { it.isLetterOrDigit() || it == '_' || it == '\\' }
        if (prefix.startsWith("\\") && prefix.isNotEmpty()) {
            showAutocompletePopup(modal = false)
        } else {
            dismissAutocompletePopup()
        }
    }

    private fun dismissAutocompletePopup() {
        activeAutocompletePopup?.dismiss()
        activeAutocompletePopup = null
        activeAutocompleteAdapter = null
        activeAutocompleteItems.clear()
        activeAutocompletePrefix = ""
    }

    fun getCursorScreenRect(): FloatArray = editor.getCursorScreenRect()

    fun getText(): String = editor.getText()

    fun getEditorScrollY(): Float = editor.getScrollY()

    fun setEditorScrollY(y: Float) {
        editor.setScrollY(y)
    }

    fun setBottomPaddingPx(bottomPx: Float) {
        editor.setBottomPaddingPx(bottomPx)
    }

    fun setTextSizeSp(sp: Float) {
        editor.setFontScale((sp / 14f).coerceIn(0.5f, 3.0f))
    }

    fun insertTextAtCursor(text: String): Boolean {
        clearComposingRange()
        val ok = editor.commitText(text)
        if (ok) notifyTextChanged()
        return ok
    }

    fun findNext(pattern: String, useRegex: Boolean = false): Boolean {
        clearComposingRange()
        return editor.findNext(pattern, useRegex, forward = true)
    }

    fun findPrev(pattern: String, useRegex: Boolean = false): Boolean {
        clearComposingRange()
        return editor.findNext(pattern, useRegex, forward = false)
    }

    fun countMatches(pattern: String, useRegex: Boolean = false): Int {
        return editor.countMatches(pattern, useRegex)
    }

    fun setSearchQuery(pattern: String, useRegex: Boolean = false) {
        editor.setSearchQuery(pattern, useRegex)
    }

    fun getSearchStatus(): IntArray = editor.getSearchStatus()

    fun replaceCurrentMatch(replacement: String): Boolean {
        clearComposingRange()
        val ok = editor.replaceCurrentMatch(replacement)
        if (ok) notifyTextChanged()
        return ok
    }

    fun clearSearch() {
        editor.clearSearchQuery()
        val cursor = editor.getCursorUtf16()
        editor.setSelectionUtf16(cursor, cursor)
    }

    fun showAutocompletePopup(modal: Boolean = true): Boolean {
        val before = editor.getTextBeforeCursor(64)
        val prefix = before.takeLastWhile { it.isLetterOrDigit() || it == '_' || it == '\\' }
        val customItems = completionProvider?.getCompletions(prefix).orEmpty()
        val nativeItems = editor.getCompletions(prefix).map { CompletionCandidate(it, it) }
        val merged = (customItems + nativeItems).distinctBy { it.label }
        if (merged.isEmpty()) {
            dismissAutocompletePopup()
            return false
        }
        val density = resources.displayMetrics.density
        val bgArgb = editor.getThemeBackgroundArgb()
        val bgLum = (0.299f * android.graphics.Color.red(bgArgb) +
            0.587f * android.graphics.Color.green(bgArgb) +
            0.114f * android.graphics.Color.blue(bgArgb))
        val isDarkSurface = bgLum < 128f
        val cardBg = if (isDarkSurface) {
            android.graphics.Color.rgb(38, 41, 48)
        } else {
            android.graphics.Color.rgb(252, 252, 254)
        }
        val strokeColor = if (isDarkSurface) {
            android.graphics.Color.argb(60, 255, 255, 255)
        } else {
            android.graphics.Color.argb(38, 0, 0, 0)
        }
        val textColor = if (isDarkSurface) {
            android.graphics.Color.rgb(230, 232, 238)
        } else {
            android.graphics.Color.rgb(32, 36, 44)
        }
        val subTextColor = if (isDarkSurface) {
            android.graphics.Color.rgb(156, 163, 175)
        } else {
            android.graphics.Color.rgb(100, 108, 122)
        }
        val popupBg = android.graphics.drawable.GradientDrawable().apply {
            shape = android.graphics.drawable.GradientDrawable.RECTANGLE
            cornerRadius = 10f * density
            setColor(cardBg)
            setStroke((1f * density).toInt().coerceAtLeast(1), strokeColor)
        }

        val itemHeightPx = (32f * density).toInt()
        val maxPopupH = (160f * density).toInt()
        val popupH = (merged.size * itemHeightPx).coerceAtMost(maxPopupH).coerceAtLeast(itemHeightPx)
        val maxPopupW = (260f * density).toInt()
        val sideMarginPx = (12f * density).toInt()
        val availW = (this@EditorView.width - sideMarginPx * 2).coerceAtLeast((180f * density).toInt())
        val popupW = availW.coerceAtMost(maxPopupW)

        // Position near the actual rendered caret (falls back to improved approximation)
        val effDensity = (resources.displayMetrics.density * fontScale).coerceAtLeast(1f)
        val fontSizePx = 14f * effDensity
        val caretRect = editor.getCursorScreenRect()
        val useNativeCaret = caretRect.size >= 4 && caretRect[0] == 1f && caretRect[3] > 0f
        val lineHeightPx: Float
        val cursorYOnView: Float
        val approxCursorX: Float
        if (useNativeCaret) {
            approxCursorX = caretRect[1]
            cursorYOnView = caretRect[2]
            lineHeightPx = caretRect[3]
        } else {
            val lineCol = editor.getCursorLineCol()
            val curLine = lineCol.getOrElse(0) { 0 }
            val charCol = before.substringAfterLast('\n').length
            lineHeightPx = fontSizePx * 1.45f
            cursorYOnView = curLine * lineHeightPx - editor.getScrollY()
            approxCursorX = fontSizePx * 3.5f + charCol * fontSizePx * 0.6f
        }
        val spaceBelow = this@EditorView.height - (cursorYOnView + lineHeightPx)
        val desiredTop = if (spaceBelow >= popupH + 8f * density || cursorYOnView < popupH) {
            (cursorYOnView + lineHeightPx + 4f * density)
        } else {
            (cursorYOnView - popupH - 4f * density)
        }.coerceIn(0f, (this@EditorView.height - popupH).coerceAtLeast(0).toFloat())
        // ListPopupWindow anchors relative to bottom edge of anchorView
        val vOffset = (desiredTop - this@EditorView.height).toInt()
        val hOffset = approxCursorX.toInt().coerceIn(sideMarginPx, (this@EditorView.width - popupW - sideMarginPx).coerceAtLeast(sideMarginPx))

        activeAutocompletePrefix = prefix
        val existingPopup = activeAutocompletePopup
        val existingAdapter = activeAutocompleteAdapter
        if (existingPopup != null && existingPopup.isShowing && existingAdapter != null) {
            existingAdapter.setNotifyOnChange(false)
            existingAdapter.clear()
            existingAdapter.addAll(merged)
            existingAdapter.notifyDataSetChanged()
            existingPopup.width = popupW
            existingPopup.height = popupH
            existingPopup.horizontalOffset = hOffset
            existingPopup.verticalOffset = vOffset
            existingPopup.show()
            return true
        }

        activeAutocompleteItems = merged.toMutableList()
        val adapter = object : ArrayAdapter<CompletionCandidate>(context, 0, activeAutocompleteItems) {
            override fun getView(
                position: Int,
                convertView: View?,
                parent: android.view.ViewGroup,
            ): View {
                val item = getItem(position) ?: CompletionCandidate("", "")
                val row = (convertView as? android.widget.LinearLayout) ?: android.widget.LinearLayout(context).apply {
                    orientation = android.widget.LinearLayout.HORIZONTAL
                    gravity = android.view.Gravity.CENTER_VERTICAL
                    val hPad = (10f * density).toInt()
                    val vPad = (4f * density).toInt()
                    setPadding(hPad, vPad, hPad, vPad)
                    layoutParams = android.widget.AbsListView.LayoutParams(
                        android.widget.AbsListView.LayoutParams.MATCH_PARENT,
                        itemHeightPx,
                    )
                    val tvLabel = android.widget.TextView(context).apply {
                        id = android.R.id.text1
                        typeface = android.graphics.Typeface.MONOSPACE
                        textSize = 12.5f
                        setSingleLine(true)
                        ellipsize = android.text.TextUtils.TruncateAt.END
                    }
                    addView(
                        tvLabel,
                        android.widget.LinearLayout.LayoutParams(
                            0,
                            android.widget.LinearLayout.LayoutParams.WRAP_CONTENT,
                            1f,
                        ),
                    )
                    val tvKind = android.widget.TextView(context).apply {
                        id = android.R.id.text2
                        textSize = 11f
                        setPadding((8f * density).toInt(), 0, 0, 0)
                    }
                    addView(
                        tvKind,
                        android.widget.LinearLayout.LayoutParams(
                            android.widget.LinearLayout.LayoutParams.WRAP_CONTENT,
                            android.widget.LinearLayout.LayoutParams.WRAP_CONTENT,
                        ),
                    )
                }
                val tvLabel = row.findViewById<android.widget.TextView>(android.R.id.text1)
                val tvKind = row.findViewById<android.widget.TextView>(android.R.id.text2)
                tvLabel.text = item.label
                tvLabel.setTextColor(textColor)
                val badge = when {
                    item.insertText.startsWith("\\begin{") -> "env"
                    item.label.startsWith("\\") -> "cmd"
                    else -> ""
                }
                tvKind.text = badge
                tvKind.setTextColor(subTextColor)
                tvKind.visibility = if (badge.isEmpty()) View.GONE else View.VISIBLE
                return row
            }
        }

        val popup = ListPopupWindow(context).apply {
            anchorView = this@EditorView
            setBackgroundDrawable(popupBg)
            setAdapter(adapter)
            width = popupW
            height = popupH
            horizontalOffset = hOffset
            verticalOffset = vOffset
            isModal = modal
            setOnItemClickListener { _, _, position, _ ->
                val chosen = activeAutocompleteItems.getOrNull(position) ?: return@setOnItemClickListener
                val usedPrefix = activeAutocompletePrefix
                val cursorBefore = editor.getCursorUtf16()
                val start = (cursorBefore - usedPrefix.length).coerceAtLeast(0)
                val ok = if (chosen.insertText.startsWith(usedPrefix)) {
                    val suffix = chosen.insertText.removePrefix(usedPrefix)
                    if (suffix.isNotEmpty()) editor.commitText(suffix) else true
                } else {
                    editor.replaceUtf16(start, cursorBefore, chosen.insertText)
                }
                if (ok) {
                    val targetCursor = start + chosen.cursorOffset.coerceIn(0, chosen.insertText.length)
                    editor.setSelectionUtf16(targetCursor, targetCursor)
                    notifyTextChanged()
                }
                dismissAutocompletePopup()
            }
            setOnDismissListener {
                if (activeAutocompletePopup === this) {
                    activeAutocompletePopup = null
                    activeAutocompleteAdapter = null
                    activeAutocompleteItems.clear()
                    activeAutocompletePrefix = ""
                }
            }
        }
        activeAutocompleteAdapter = adapter
        activeAutocompletePopup = popup
        popup.show()
        return true
    }

    fun selectAll() {
        clearComposingRange()
        editor.selectAll()
        showSelectionActionMode()
    }

    fun copySelection(): Boolean {
        val selected = editor.getSelectedText()
        if (selected.isEmpty()) return false
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: return false
        return try {
            clipboard.setPrimaryClip(ClipData.newPlainText("devsuite-editor", selected))
            true
        } catch (_: Exception) {
            android.widget.Toast.makeText(
                context,
                "Text is too large to copy to clipboard",
                android.widget.Toast.LENGTH_SHORT,
            ).show()
            false
        }
    }

    fun cutSelection(): Boolean {
        if (!copySelection()) return false
        clearComposingRange()
        dismissActionMode()
        val ok = editor.commitText("")
        if (ok) notifyTextChanged()
        return ok
    }

    fun pasteFromClipboard(): Boolean {
        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: return false
        val text = clipboard.primaryClip
            ?.takeIf { it.itemCount > 0 }
            ?.getItemAt(0)
            ?.coerceToText(context)
            ?.toString()
            ?: return false
        clearComposingRange()
        dismissActionMode()
        val ok = editor.commitText(text)
        if (ok) notifyTextChanged()
        return ok
    }

    fun replaceAll(pattern: String, replacement: String, useRegex: Boolean = false): Int {
        clearComposingRange()
        val count = editor.replaceAll(pattern, replacement, useRegex)
        if (count > 0) notifyTextChanged()
        return count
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
        val ok = editor.replaceUtf16(startUtf16, endUtf16, replacement)
        if (ok) notifyTextChanged()
        return ok
    }

    fun canUndo(): Boolean = editor.canUndo()

    fun canRedo(): Boolean = editor.canRedo()

    fun undo(): Boolean {
        clearComposingRange()
        val ok = editor.undo()
        if (ok) notifyTextChanged()
        return ok
    }

    fun redo(): Boolean {
        clearComposingRange()
        val ok = editor.redo()
        if (ok) notifyTextChanged()
        return ok
    }

    fun loadFontBytes(bytes: ByteArray): Boolean = editor.loadFontBytes(bytes)

    fun goToLine(lineZeroBased: Int): Boolean = editor.goToLine(lineZeroBased)

    fun getCursorLineCol(): IntArray = editor.getCursorLineCol()

    fun toggleLineComment(prefix: String): Boolean {
        clearComposingRange()
        val ok = editor.toggleLineComment(prefix)
        if (ok) notifyTextChanged()
        return ok
    }

    fun insertPairedOrWrap(open: String, close: String): Boolean {
        clearComposingRange()
        val ok = editor.insertPairedOrWrap(open, close)
        if (ok) notifyTextChanged()
        return ok
    }

    fun getOutlineJson(): String = editor.getOutlineJson()

    fun getLabelsJson(): String = editor.getLabelsJson()

    override fun close() {
        dismissMagnifier()
        dismissActionMode()
        removeCallbacks(flingRunnable)
        textureSurface?.release()
        textureSurface = null
        editor.close()
    }

    private fun dismissActionMode() {
        selectionActionMode?.finish()
        selectionActionMode = null
    }

    private fun showSelectionActionMode() {
        if (editor.getSelectedText().isEmpty()) return
        dismissActionMode()
        selectionActionMode = startActionMode(
            object : ActionMode.Callback2() {
                override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
                    menu.add(0, android.R.id.copy, 0, android.R.string.copy)
                    menu.add(0, android.R.id.cut, 1, android.R.string.cut)
                    menu.add(0, android.R.id.paste, 2, android.R.string.paste)
                    menu.add(0, android.R.id.selectAll, 3, android.R.string.selectAll)
                    return true
                }

                override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean = false

                override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
                    val handled = when (item.itemId) {
                        android.R.id.copy -> {
                            copySelection()
                            mode.finish()
                            true
                        }
                        android.R.id.cut -> cutSelection()
                        android.R.id.paste -> pasteFromClipboard()
                        android.R.id.selectAll -> {
                            editor.selectAll()
                            mode.invalidate()
                            true
                        }
                        else -> false
                    }
                    return handled
                }

                override fun onDestroyActionMode(mode: ActionMode) {
                    if (selectionActionMode === mode) {
                        selectionActionMode = null
                    }
                }

                override fun onGetContentRect(mode: ActionMode, view: View, outRect: Rect) {
                    val x = lastTouchX.toInt().coerceIn(0, width.coerceAtLeast(1))
                    val y = lastTouchY.toInt().coerceIn(0, height.coerceAtLeast(1))
                    outRect.set(x, (y - 48).coerceAtLeast(0), x + 1, y + 48)
                }
            },
            ActionMode.TYPE_FLOATING,
        )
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
            if (!hasFocus()) {
                requestFocus()
                editor.setFocused(true)
            }
            val committed = text?.toString().orEmpty()
            dismissActionMode()
            val ok = if (composingStartUtf16 >= 0 && composingEndUtf16 >= composingStartUtf16) {
                val start = composingStartUtf16
                val end = composingEndUtf16
                clearComposingRange()
                editor.replaceUtf16(start, end, committed)
            } else {
                clearComposingRange()
                editor.commitText(committed)
            }
            if (ok) notifyTextChanged()
            return ok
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
            notifyTextChanged()
            return true
        }

        override fun finishComposingText(): Boolean {
            clearComposingRange()
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            clearComposingRange()
            val ok = editor.deleteSurroundingUtf16(
                beforeLength.coerceAtLeast(0),
                afterLength.coerceAtLeast(0),
            )
            if (ok) notifyTextChanged()
            return ok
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
            if (handleEditorKeyEvent(event)) return true
            return super.sendKeyEvent(event)
        }
    }
}

package com.vinarky.devsuite.core

import android.view.Surface
import java.util.concurrent.atomic.AtomicLong

interface NativeHandle : AutoCloseable {
    val pointer: Long
}

object EditorLanguageRegistry {
    fun languageNameForExtension(extension: String): String =
        when (extension.trimStart('.').lowercase()) {
            "json" -> "json"
            "rs" -> "rust"
            "py" -> "python"
            "java" -> "java"
            "html", "htm" -> "html"
            "css" -> "css"
            "js", "mjs", "cjs" -> "javascript"
            "ts", "tsx" -> "typescript"
            "tex", "sty", "cls", "ltx" -> "latex"
            "bib" -> "bibtex"
            "toml" -> "toml"
            "m" -> "matlab"
            "r" -> "r"
            else -> "plaintext"
        }
}

class EditorNativeHandle private constructor() : NativeHandle {
    private val nativePointer = AtomicLong(nativeCreate())

    override val pointer: Long
        get() = nativePointer.get()

    @Synchronized
    fun attachSurface(surface: Surface, width: Int, height: Int, density: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeAttachSurface(handle, surface, width, height, density)
        }
    }

    @Synchronized
    fun resizeSurface(width: Int, height: Int) {
        val handle = pointer
        if (handle != 0L) {
            nativeResizeSurface(handle, width, height)
        }
    }

    @Synchronized
    fun detachSurface() {
        val handle = pointer
        if (handle != 0L) {
            nativeDetachSurface(handle)
        }
    }

    @Synchronized
    fun createTab(text: String = "", languageName: String = "plaintext"): Int {
        val handle = pointer
        return if (handle == 0L) 0 else nativeCreateTab(handle, text, languageName)
    }

    @Synchronized
    fun switchTab(tabId: Int): Boolean {
        val handle = pointer
        return handle != 0L && nativeSwitchTab(handle, tabId)
    }

    @Synchronized
    fun closeTab(tabId: Int): Boolean {
        val handle = pointer
        return handle != 0L && nativeCloseTab(handle, tabId)
    }

    @Synchronized
    fun setFontScale(scale: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeSetFontScale(handle, scale)
        }
    }

    @Synchronized
    fun setSoftWrap(enabled: Boolean) {
        val handle = pointer
        if (handle != 0L) {
            nativeSetSoftWrap(handle, enabled)
        }
    }

    @Synchronized
    fun toggleFoldAtLine(line: Int): Boolean {
        val handle = pointer
        return handle != 0L && nativeToggleFoldAtLine(handle, line)
    }

    @Synchronized
    fun toggleFoldAtPoint(x: Float, y: Float): Boolean {
        val handle = pointer
        return handle != 0L && nativeToggleFoldAtPoint(handle, x, y)
    }

    @Synchronized
    fun addFoldRange(startLine: Int, endLine: Int) {
        val handle = pointer
        if (handle != 0L) {
            nativeAddFoldRange(handle, startLine, endLine)
        }
    }

    @Synchronized
    fun clearCustomFolds() {
        val handle = pointer
        if (handle != 0L) {
            nativeClearCustomFolds(handle)
        }
    }

    @Synchronized
    fun moveSelectionEndpoint(isStart: Boolean, x: Float, y: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeMoveSelectionEndpoint(handle, isStart, x, y)
        }
    }

    @Synchronized
    fun getThemeBackgroundArgb(): Int {
        val handle = pointer
        return if (handle == 0L) 0xFF282C34.toInt() else nativeGetThemeBackgroundArgb(handle)
    }

    @Synchronized
    fun getSelectionCoords(): FloatArray {
        val handle = pointer
        return if (handle == 0L) floatArrayOf(0f, 0f, 0f, 0f, 0f) else nativeGetSelectionCoords(handle)
    }

    @Synchronized
    fun getCursorScreenRect(): FloatArray {
        val handle = pointer
        return if (handle == 0L) floatArrayOf(0f, 0f, 0f, 0f) else nativeGetCursorScreenRect(handle)
    }

    @Synchronized
    fun getCompletions(prefix: String): List<String> {
        val handle = pointer
        if (handle == 0L) return emptyList()
        val raw = nativeGetCompletions(handle, prefix).orEmpty()
        return if (raw.isEmpty()) emptyList() else raw.split('\n').filter { it.isNotEmpty() }
    }

    @Synchronized
    fun setDiagnostic(line: Int, startCol: Int, endCol: Int, isError: Boolean) {
        val handle = pointer
        if (handle != 0L) {
            nativeSetDiagnostic(handle, line, startCol, endCol, isError)
        }
    }

    @Synchronized
    fun clearDiagnostics() {
        val handle = pointer
        if (handle != 0L) {
            nativeClearDiagnostics(handle)
        }
    }

    @Synchronized
    fun setFocused(focused: Boolean) {
        val handle = pointer
        if (handle != 0L) {
            nativeSetFocused(handle, focused)
        }
    }

    @Synchronized
    fun setTheme(themeName: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeSetTheme(handle, themeName)
    }

    @Synchronized
    fun setThemeJson(json: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeSetThemeJson(handle, json)
    }

    @Synchronized
    fun commitText(text: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeCommitText(handle, text)
    }

    @Synchronized
    fun replaceAll(pattern: String, replacement: String, useRegex: Boolean = false): Int {
        val handle = pointer
        return if (handle == 0L) 0 else nativeReplaceAll(handle, pattern, replacement, useRegex)
    }

    @Synchronized
    fun setLanguage(languageName: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeSetLanguage(handle, languageName)
    }

    @Synchronized
    fun loadLanguagePackDir(packDir: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeLoadLanguagePackDir(handle, packDir)
    }

    @Synchronized
    fun loadDynamicLanguage(
        name: String,
        libraryPath: String,
        symbolName: String = "",
        highlightsScm: String,
    ): Boolean {
        val handle = pointer
        return handle != 0L &&
            nativeLoadDynamicLanguage(handle, name, libraryPath, symbolName, highlightsScm)
    }

    @Synchronized
    fun setText(text: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeSetText(handle, text)
    }

    @Synchronized
    fun replaceUtf16(startUtf16: Int, endUtf16: Int, replacement: String): Boolean {
        val handle = pointer
        return handle != 0L &&
            startUtf16 >= 0 &&
            endUtf16 >= startUtf16 &&
            nativeReplaceUtf16(handle, startUtf16, endUtf16, replacement)
    }

    @Synchronized
    fun deleteSurroundingUtf16(beforeUtf16: Int, afterUtf16: Int): Boolean {
        val handle = pointer
        return handle != 0L &&
            beforeUtf16 >= 0 &&
            afterUtf16 >= 0 &&
            nativeDeleteSurroundingUtf16(handle, beforeUtf16, afterUtf16)
    }

    @Synchronized
    fun canUndo(): Boolean {
        val handle = pointer
        return handle != 0L && nativeCanUndo(handle)
    }

    @Synchronized
    fun canRedo(): Boolean {
        val handle = pointer
        return handle != 0L && nativeCanRedo(handle)
    }

    @Synchronized
    fun undo(): Boolean {
        val handle = pointer
        return handle != 0L && nativeUndo(handle)
    }

    @Synchronized
    fun redo(): Boolean {
        val handle = pointer
        return handle != 0L && nativeRedo(handle)
    }

    @Synchronized
    fun getCursorUtf16(): Int {
        val handle = pointer
        return if (handle == 0L) 0 else nativeGetCursorUtf16(handle)
    }

    @Synchronized
    fun setSelectionUtf16(anchorUtf16: Int, cursorUtf16: Int): Boolean {
        val handle = pointer
        return handle != 0L &&
            anchorUtf16 >= 0 &&
            cursorUtf16 >= 0 &&
            nativeSetSelectionUtf16(handle, anchorUtf16, cursorUtf16)
    }

    @Synchronized
    fun getTextBeforeCursor(maxChars: Int): String {
        val handle = pointer
        return if (handle == 0L) "" else nativeGetTextBeforeCursor(handle, maxChars).orEmpty()
    }

    @Synchronized
    fun getTextAfterCursor(maxChars: Int): String {
        val handle = pointer
        return if (handle == 0L) "" else nativeGetTextAfterCursor(handle, maxChars).orEmpty()
    }

    @Synchronized
    fun getText(): String {
        val ptr = pointer
        return if (ptr == 0L) "" else nativeGetText(ptr).orEmpty()
    }

    @Synchronized
    fun findNext(pattern: String, useRegex: Boolean = false, forward: Boolean = true): Boolean {
        val ptr = pointer
        return ptr != 0L && nativeFindNext(ptr, pattern, useRegex, forward)
    }

    @Synchronized
    fun countMatches(pattern: String, useRegex: Boolean = false): Int {
        val ptr = pointer
        return if (ptr == 0L) 0 else nativeCountMatches(ptr, pattern, useRegex)
    }

    @Synchronized
    fun setSearchQuery(pattern: String, useRegex: Boolean = false) {
        val ptr = pointer
        if (ptr != 0L) nativeSetSearchQuery(ptr, pattern, useRegex)
    }

    @Synchronized
    fun clearSearchQuery() {
        val ptr = pointer
        if (ptr != 0L) nativeClearSearch(ptr)
    }

    @Synchronized
    fun getSearchStatus(): IntArray {
        val ptr = pointer
        return if (ptr == 0L) intArrayOf(0, 0) else (nativeGetSearchStatus(ptr) ?: intArrayOf(0, 0))
    }

    @Synchronized
    fun replaceCurrentMatch(replacement: String): Boolean {
        val ptr = pointer
        return ptr != 0L && nativeReplaceCurrentMatch(ptr, replacement)
    }

    @Synchronized
    fun getScrollY(): Float {
        val ptr = pointer
        return if (ptr == 0L) 0f else nativeGetScrollY(ptr)
    }

    @Synchronized
    fun setScrollY(y: Float) {
        val ptr = pointer
        if (ptr != 0L) nativeSetScrollY(ptr, y)
    }

    @Synchronized
    fun setBottomPaddingPx(bottomPx: Float) {
        val ptr = pointer
        if (ptr != 0L) nativeSetBottomPaddingPx(ptr, bottomPx)
    }

    @Synchronized
    fun getSelectedText(): String {
        val handle = pointer
        return if (handle == 0L) "" else nativeGetSelectedText(handle).orEmpty()
    }

    @Synchronized
    fun scrollBy(dx: Float, dy: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeScrollBy(handle, dx, dy)
        }
    }

    @Synchronized
    fun loadFontBytes(bytes: ByteArray): Boolean {
        val handle = pointer
        return handle != 0L && nativeLoadFontBytes(handle, bytes)
    }

    @Synchronized
    fun goToLine(lineZeroBased: Int): Boolean {
        val handle = pointer
        return handle != 0L && nativeGoToLine(handle, lineZeroBased)
    }

    @Synchronized
    fun getCursorLineCol(): IntArray {
        val handle = pointer
        return if (handle == 0L) intArrayOf(0, 0) else (nativeGetCursorLineCol(handle) ?: intArrayOf(0, 0))
    }

    @Synchronized
    fun toggleLineComment(prefix: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeToggleLineComment(handle, prefix)
    }

    @Synchronized
    fun insertPairedOrWrap(open: String, close: String): Boolean {
        val handle = pointer
        return handle != 0L && nativeInsertPairedOrWrap(handle, open, close)
    }

    @Synchronized
    fun getOutlineJson(): String {
        val handle = pointer
        return if (handle == 0L) "[]" else nativeGetOutlineJson(handle) ?: "[]"
    }

    @Synchronized
    fun getLabelsJson(): String {
        val handle = pointer
        return if (handle == 0L) "[]" else nativeGetLabelsJson(handle) ?: "[]"
    }

    @Synchronized
    fun tapAt(x: Float, y: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeTapAt(handle, x, y)
        }
    }

    @Synchronized
    fun moveCursor(direction: Int, extendSelection: Boolean) {
        val handle = pointer
        if (handle != 0L) {
            nativeMoveCursor(handle, direction, extendSelection)
        }
    }

    @Synchronized
    fun selectAll() {
        val handle = pointer
        if (handle != 0L) {
            nativeSelectAll(handle)
        }
    }

    @Synchronized
    fun selectWordAt(x: Float, y: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeSelectWordAt(handle, x, y)
        }
    }

    @Synchronized
    fun extendSelectionAt(x: Float, y: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeExtendSelectionAt(handle, x, y)
        }
    }

    @Synchronized
    override fun close() {
        val handle = nativePointer.getAndSet(0L)
        if (handle != 0L) {
            nativeDetachSurface(handle)
            nativeDestroy(handle)
        }
    }

    private external fun nativeCreate(): Long
    private external fun nativeDestroy(pointer: Long)
    private external fun nativeAttachSurface(
        pointer: Long,
        surface: Surface,
        width: Int,
        height: Int,
        density: Float,
    )
    private external fun nativeResizeSurface(pointer: Long, width: Int, height: Int)
    private external fun nativeDetachSurface(pointer: Long)
    private external fun nativeCreateTab(pointer: Long, text: String, languageName: String): Int
    private external fun nativeSwitchTab(pointer: Long, tabId: Int): Boolean
    private external fun nativeCloseTab(pointer: Long, tabId: Int): Boolean
    private external fun nativeSetFontScale(pointer: Long, scale: Float)
    private external fun nativeSetSoftWrap(pointer: Long, enabled: Boolean)
    private external fun nativeToggleFoldAtLine(pointer: Long, line: Int): Boolean
    private external fun nativeToggleFoldAtPoint(pointer: Long, x: Float, y: Float): Boolean
    private external fun nativeAddFoldRange(pointer: Long, startLine: Int, endLine: Int)
    private external fun nativeClearCustomFolds(pointer: Long)
    private external fun nativeMoveSelectionEndpoint(
        pointer: Long,
        isStart: Boolean,
        x: Float,
        y: Float,
    )
    private external fun nativeGetThemeBackgroundArgb(pointer: Long): Int
    private external fun nativeGetSelectionCoords(pointer: Long): FloatArray
    private external fun nativeGetCursorScreenRect(pointer: Long): FloatArray
    private external fun nativeGetCompletions(pointer: Long, prefix: String): String?
    private external fun nativeSetDiagnostic(
        pointer: Long,
        line: Int,
        startCol: Int,
        endCol: Int,
        isError: Boolean,
    )
    private external fun nativeClearDiagnostics(pointer: Long)
    private external fun nativeSetFocused(pointer: Long, focused: Boolean)
    private external fun nativeSetTheme(pointer: Long, themeName: String): Boolean
    private external fun nativeSetThemeJson(pointer: Long, json: String): Boolean
    private external fun nativeCommitText(pointer: Long, text: String): Boolean
    private external fun nativeReplaceAll(
        pointer: Long,
        pattern: String,
        replacement: String,
        useRegex: Boolean,
    ): Int
    private external fun nativeSetLanguage(pointer: Long, languageName: String): Boolean
    private external fun nativeLoadLanguagePackDir(pointer: Long, packDir: String): Boolean
    private external fun nativeLoadDynamicLanguage(
        pointer: Long,
        name: String,
        libraryPath: String,
        symbolName: String,
        highlightsScm: String,
    ): Boolean
    private external fun nativeSetText(pointer: Long, text: String): Boolean
    private external fun nativeReplaceUtf16(
        pointer: Long,
        startUtf16: Int,
        endUtf16: Int,
        replacement: String,
    ): Boolean
    private external fun nativeDeleteSurroundingUtf16(
        pointer: Long,
        beforeUtf16: Int,
        afterUtf16: Int,
    ): Boolean
    private external fun nativeCanUndo(pointer: Long): Boolean
    private external fun nativeCanRedo(pointer: Long): Boolean
    private external fun nativeUndo(pointer: Long): Boolean
    private external fun nativeRedo(pointer: Long): Boolean
    private external fun nativeGetCursorUtf16(pointer: Long): Int
    private external fun nativeSetSelectionUtf16(
        pointer: Long,
        anchorUtf16: Int,
        cursorUtf16: Int,
    ): Boolean
    private external fun nativeGetTextBeforeCursor(pointer: Long, maxChars: Int): String?
    private external fun nativeGetTextAfterCursor(pointer: Long, maxChars: Int): String?
    private external fun nativeGetText(pointer: Long): String?
    private external fun nativeFindNext(
        pointer: Long,
        pattern: String,
        useRegex: Boolean,
        forward: Boolean,
    ): Boolean
    private external fun nativeCountMatches(
        pointer: Long,
        pattern: String,
        useRegex: Boolean,
    ): Int
    private external fun nativeSetSearchQuery(
        pointer: Long,
        pattern: String,
        useRegex: Boolean,
    )
    private external fun nativeClearSearch(pointer: Long)
    private external fun nativeGetSearchStatus(pointer: Long): IntArray?
    private external fun nativeReplaceCurrentMatch(pointer: Long, replacement: String): Boolean
    private external fun nativeGetScrollY(pointer: Long): Float
    private external fun nativeSetScrollY(pointer: Long, y: Float)
    private external fun nativeSetBottomPaddingPx(pointer: Long, bottomPx: Float)
    private external fun nativeGetSelectedText(pointer: Long): String?
    private external fun nativeScrollBy(pointer: Long, dx: Float, dy: Float)
    private external fun nativeLoadFontBytes(pointer: Long, bytes: ByteArray): Boolean
    private external fun nativeGoToLine(pointer: Long, line: Int): Boolean
    private external fun nativeGetCursorLineCol(pointer: Long): IntArray?
    private external fun nativeToggleLineComment(pointer: Long, prefix: String): Boolean
    private external fun nativeInsertPairedOrWrap(pointer: Long, open: String, close: String): Boolean
    private external fun nativeGetOutlineJson(pointer: Long): String?
    private external fun nativeGetLabelsJson(pointer: Long): String?
    private external fun nativeTapAt(pointer: Long, x: Float, y: Float)
    private external fun nativeMoveCursor(pointer: Long, direction: Int, extendSelection: Boolean)
    private external fun nativeSelectAll(pointer: Long)
    private external fun nativeSelectWordAt(pointer: Long, x: Float, y: Float)
    private external fun nativeExtendSelectionAt(pointer: Long, x: Float, y: Float)

    companion object {
        init {
            System.loadLibrary("devsuite")
        }

        fun create(): EditorNativeHandle {
            val editor = EditorNativeHandle()
            check(editor.pointer != 0L) { "Unable to create native editor" }
            return editor
        }
    }
}

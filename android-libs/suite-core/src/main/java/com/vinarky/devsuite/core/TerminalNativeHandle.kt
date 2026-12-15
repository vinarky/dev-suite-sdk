package com.vinarky.devsuite.core

import android.view.Surface
import java.util.concurrent.atomic.AtomicLong

class TerminalNativeHandle private constructor(
    initialPointer: Long,
) : NativeHandle {
    private val nativePointer = AtomicLong(initialPointer)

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
    fun setFontScale(scale: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeSetFontScale(handle, scale)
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
    fun writeBytes(data: ByteArray): Boolean {
        val handle = pointer
        return handle != 0L && nativeWriteBytes(handle, data)
    }

    @Synchronized
    fun scrollBy(dy: Float) {
        val handle = pointer
        if (handle != 0L) {
            nativeScrollBy(handle, dy)
        }
    }

    @Synchronized
    fun tapAt(x: Float, y: Float): Boolean {
        val handle = pointer
        return handle != 0L && nativeTapAt(handle, x, y)
    }

    @Synchronized
    fun dispatchToEditor(editor: EditorNativeHandle): Boolean {
        val handle = pointer
        val editorHandle = editor.pointer
        return handle != 0L && editorHandle != 0L && nativeDispatchToEditor(handle, editorHandle)
    }

    @Synchronized
    fun runEditorSelection(editor: EditorNativeHandle): Boolean {
        val handle = pointer
        val editorHandle = editor.pointer
        return handle != 0L && editorHandle != 0L && nativeRunEditorSelection(editorHandle, handle)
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
    private external fun nativeCreateInDir(workingDir: String): Long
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
    private external fun nativeSetFontScale(pointer: Long, scale: Float)
    private external fun nativeSetFocused(pointer: Long, focused: Boolean)
    private external fun nativeSetTheme(pointer: Long, themeName: String): Boolean
    private external fun nativeSetThemeJson(pointer: Long, json: String): Boolean
    private external fun nativeWriteBytes(pointer: Long, data: ByteArray): Boolean
    private external fun nativeScrollBy(pointer: Long, dy: Float)
    private external fun nativeTapAt(pointer: Long, x: Float, y: Float): Boolean
    private external fun nativeDispatchToEditor(terminalPointer: Long, editorPointer: Long): Boolean
    private external fun nativeRunEditorSelection(editorPointer: Long, terminalPointer: Long): Boolean

    companion object {
        init {
            System.loadLibrary("devsuite")
        }

        fun create(workingDir: String? = null): TerminalNativeHandle {
            val probe = TerminalNativeHandle(0L)
            val ptr = if (workingDir.isNullOrEmpty()) {
                probe.nativeCreate()
            } else {
                probe.nativeCreateInDir(workingDir)
            }
            check(ptr != 0L) { "Unable to create native terminal" }
            return TerminalNativeHandle(ptr)
        }
    }
}

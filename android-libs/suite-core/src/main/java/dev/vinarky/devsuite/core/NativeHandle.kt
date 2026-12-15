package dev.vinarky.devsuite.core

import java.util.concurrent.atomic.AtomicLong

interface NativeHandle : AutoCloseable {
    val pointer: Long
}

class EditorNativeHandle private constructor() : NativeHandle {
    private val nativePointer = AtomicLong(nativeCreate())

    override val pointer: Long
        get() = nativePointer.get()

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
    fun getText(): String {
        val handle = pointer
        return if (handle == 0L) "" else nativeGetText(handle).orEmpty()
    }

    @Synchronized
    fun highlights(): IntArray {
        val handle = pointer
        return if (handle == 0L) intArrayOf() else nativeHighlights(handle)
    }

    @Synchronized
    override fun close() {
        val handle = nativePointer.getAndSet(0L)
        if (handle != 0L) {
            nativeDestroy(handle)
        }
    }

    private external fun nativeDestroy(pointer: Long)

    private external fun nativeCreate(): Long

    private external fun nativeSetText(pointer: Long, text: String): Boolean

    private external fun nativeReplaceUtf16(
        pointer: Long,
        startUtf16: Int,
        endUtf16: Int,
        replacement: String,
    ): Boolean

    private external fun nativeUndo(pointer: Long): Boolean

    private external fun nativeRedo(pointer: Long): Boolean

    private external fun nativeGetText(pointer: Long): String?

    private external fun nativeHighlights(pointer: Long): IntArray

    companion object {
        init {
            System.loadLibrary("editor")
        }

        fun create(): EditorNativeHandle {
            val editor = EditorNativeHandle()
            check(editor.pointer != 0L) { "Unable to create native editor" }
            return editor
        }
    }
}

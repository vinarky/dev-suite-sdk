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
    fun replace(startByte: Int, endByte: Int, replacement: String): Boolean {
        val handle = pointer
        return handle != 0L &&
            startByte >= 0 &&
            endByte >= startByte &&
            nativeReplace(handle, startByte.toLong(), endByte.toLong(), replacement)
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

    private external fun nativeReplace(
        pointer: Long,
        startByte: Long,
        endByte: Long,
        replacement: String,
    ): Boolean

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

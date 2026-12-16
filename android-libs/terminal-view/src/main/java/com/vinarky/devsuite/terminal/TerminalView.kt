package com.vinarky.devsuite.terminal

import android.content.ClipboardManager
import android.content.Context
import android.graphics.Rect
import android.graphics.SurfaceTexture
import android.os.Build
import android.text.InputType
import android.util.AttributeSet
import android.view.GestureDetector
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import com.vinarky.devsuite.core.EditorNativeHandle
import com.vinarky.devsuite.core.TerminalNativeHandle

class TerminalView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    workingDir: String? = context.filesDir?.absolutePath,
    private var useTextureView: Boolean = false,
) : FrameLayout(context, attrs), AutoCloseable {

    private val terminal = TerminalNativeHandle.create(workingDir)
    private var linkedEditor: EditorNativeHandle? = null
    private var fontScale = 1.0f
    private var renderSurfaceHost: View? = null
    private var textureSurface: Surface? = null

    private val scaleDetector = ScaleGestureDetector(
        context,
        object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(detector: ScaleGestureDetector): Boolean {
                fontScale = (fontScale * detector.scaleFactor).coerceIn(0.6f, 2.5f)
                terminal.setFontScale(fontScale)
                return true
            }
        },
    )

    private val gestureDetector = GestureDetector(
        context,
        object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent): Boolean = true

            override fun onSingleTapUp(e: MotionEvent): Boolean {
                val matchedLocation = terminal.tapAt(e.x, e.y)
                if (matchedLocation) {
                    linkedEditor?.let { terminal.dispatchToEditor(it) }
                }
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
                terminal.scrollBy(-distanceY)
                return true
            }
        },
    )

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO
        }
        setBackgroundColor(0xFF282C34.toInt())
        installRenderSurface()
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
                        terminal.attachSurface(
                            s,
                            w.coerceAtLeast(1),
                            h.coerceAtLeast(1),
                            resources.displayMetrics.density,
                        )
                        terminal.setFocused(hasFocus())
                    }

                    override fun onSurfaceTextureSizeChanged(
                        surfaceTexture: SurfaceTexture,
                        w: Int,
                        h: Int,
                    ) {
                        terminal.resizeSurface(w.coerceAtLeast(1), h.coerceAtLeast(1))
                    }

                    override fun onSurfaceTextureDestroyed(surfaceTexture: SurfaceTexture): Boolean {
                        terminal.detachSurface()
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
                            terminal.attachSurface(
                                holder.surface,
                                width.coerceAtLeast(1),
                                height.coerceAtLeast(1),
                                resources.displayMetrics.density,
                            )
                            terminal.setFocused(hasFocus())
                        }

                        override fun surfaceChanged(
                            holder: SurfaceHolder,
                            format: Int,
                            width: Int,
                            height: Int,
                        ) {
                            terminal.resizeSurface(width.coerceAtLeast(1), height.coerceAtLeast(1))
                        }

                        override fun surfaceDestroyed(holder: SurfaceHolder) {
                            terminal.detachSurface()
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

    fun linkEditor(editorHandle: EditorNativeHandle) {
        linkedEditor = editorHandle
    }

    fun setTheme(themeName: String): Boolean = terminal.setTheme(themeName)

    fun setThemeJson(json: String): Boolean = terminal.setThemeJson(json)

    fun sendCommand(command: String): Boolean =
        terminal.writeBytes((command + "\n").toByteArray(Charsets.UTF_8))

    fun sendRawBytes(bytes: ByteArray): Boolean = terminal.writeBytes(bytes)

    fun runLinkedEditorSelection(): Boolean =
        linkedEditor?.let { terminal.runEditorSelection(it) } ?: false

    override fun onCheckIsTextEditor(): Boolean = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_NULL
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_ACTION_NONE
        return TerminalInputConnection()
    }

    override fun onFocusChanged(
        gainFocus: Boolean,
        direction: Int,
        previouslyFocusedRect: Rect?,
    ) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        terminal.setFocused(gainFocus)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (handleTerminalKeyEvent(event)) return true
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (keyCode == KeyEvent.KEYCODE_TAB) return true
        return super.onKeyUp(keyCode, event)
    }

    private fun handleTerminalKeyEvent(event: KeyEvent): Boolean {
        if (event.action != KeyEvent.ACTION_DOWN) return false
        if (event.isCtrlPressed && event.isShiftPressed && event.keyCode == KeyEvent.KEYCODE_V) {
            val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                ?: return false
            val text = clipboard.primaryClip
                ?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)
                ?.coerceToText(context)
                ?.toString()
                ?: return false
            return terminal.writeBytes(text.toByteArray(Charsets.UTF_8))
        }
        if (event.isCtrlPressed && event.keyCode in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z) {
            val ctrlByte = (event.keyCode - KeyEvent.KEYCODE_A + 1).toByte()
            return terminal.writeBytes(byteArrayOf(ctrlByte))
        }
        val seq: ByteArray? = when (event.keyCode) {
            KeyEvent.KEYCODE_ENTER -> byteArrayOf('\r'.code.toByte())
            KeyEvent.KEYCODE_DEL -> byteArrayOf(0x7f)
            KeyEvent.KEYCODE_TAB -> byteArrayOf('\t'.code.toByte())
            KeyEvent.KEYCODE_ESCAPE -> byteArrayOf(0x1b)
            KeyEvent.KEYCODE_DPAD_UP -> "\u001b[A".toByteArray()
            KeyEvent.KEYCODE_DPAD_DOWN -> "\u001b[B".toByteArray()
            KeyEvent.KEYCODE_DPAD_RIGHT -> "\u001b[C".toByteArray()
            KeyEvent.KEYCODE_DPAD_LEFT -> "\u001b[D".toByteArray()
            else -> {
                val ch = event.unicodeChar
                if (ch > 0) String(Character.toChars(ch)).toByteArray(Charsets.UTF_8) else null
            }
        }
        return seq != null && terminal.writeBytes(seq)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        scaleDetector.onTouchEvent(event)
        if (scaleDetector.isInProgress) return true
        return gestureDetector.onTouchEvent(event) || super.onTouchEvent(event)
    }

    override fun close() {
        textureSurface?.release()
        textureSurface = null
        terminal.close()
    }

    private fun showSoftInput() {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    private inner class TerminalInputConnection : BaseInputConnection(this, false) {
        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            val payload = text?.toString().orEmpty()
            if (payload.isEmpty()) return true
            return terminal.writeBytes(payload.toByteArray(Charsets.UTF_8))
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            if (beforeLength > 0) {
                return terminal.writeBytes(ByteArray(beforeLength) { 0x7f })
            }
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (handleTerminalKeyEvent(event)) return true
            return super.sendKeyEvent(event)
        }
    }
}

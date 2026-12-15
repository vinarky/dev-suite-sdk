package dev.vinarky.devsuite.sample

import android.app.Activity
import android.os.Bundle
import android.widget.Button
import android.widget.LinearLayout
import dev.vinarky.devsuite.editor.EditorView
import dev.vinarky.devsuite.terminal.TerminalView

class MainActivity : Activity() {
    private lateinit var editorView: EditorView
    private lateinit var terminalView: TerminalView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        editorView = EditorView(this).apply {
            setText(
                """
                {
                  "sdk": "dev-suite-sdk",
                  "engine": "rust",
                  "phase": 6,
                  "terminal": true
                }
                """.trimIndent(),
            )
        }

        terminalView = TerminalView(this).apply {
            linkEditor(editorView.nativeHandle())
        }

        val editButton = Button(this).apply {
            text = "Edit"
            setOnClickListener {
                editorView.replaceText(2, 2, "\n  \"gpu\": \"rust\",")
            }
        }
        val undoButton = Button(this).apply {
            text = "Undo"
            setOnClickListener { editorView.undo() }
        }
        val redoButton = Button(this).apply {
            text = "Redo"
            setOnClickListener { editorView.redo() }
        }
        val runButton = Button(this).apply {
            text = "Pwd"
            setOnClickListener { terminalView.sendCommand("pwd && ls -la") }
        }
        val ctrlCButton = Button(this).apply {
            text = "Ctrl+C"
            setOnClickListener { terminalView.sendRawBytes(byteArrayOf(0x03)) }
        }

        val toolbar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(editButton)
            addView(undoButton)
            addView(redoButton)
            addView(runButton)
            addView(ctrlCButton)
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(toolbar)
            addView(
                editorView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    0,
                    1f,
                ),
            )
            addView(
                terminalView,
                LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    0,
                    1f,
                ),
            )
        }

        setContentView(root)
    }

    override fun onDestroy() {
        terminalView.close()
        editorView.close()
        super.onDestroy()
    }
}

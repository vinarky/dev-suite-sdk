package dev.vinarky.devsuite.sample

import android.app.Activity
import android.os.Bundle
import android.widget.Button
import android.widget.LinearLayout
import dev.vinarky.devsuite.editor.EditorView

class MainActivity : Activity() {
    private lateinit var editorView: EditorView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        editorView = EditorView(this).apply {
            setPadding(32, 32, 32, 32)
            setText(
                """
                {
                  "sdk": "dev-suite-sdk",
                  "engine": "rust",
                  "phase": 4,
                  "active": true
                }
                """.trimIndent(),
            )
        }

        val undoButton = Button(this).apply {
            text = "Undo"
            setOnClickListener { editorView.undo() }
        }
        val redoButton = Button(this).apply {
            text = "Redo"
            setOnClickListener { editorView.redo() }
        }
        val editButton = Button(this).apply {
            text = "Sample Edit"
            setOnClickListener {
                val target = "\"phase\": 4"
                val index = editorView.text.indexOf(target)
                if (index >= 0) {
                    editorView.replaceText(index, index + target.length, "\"phase\": 5")
                }
            }
        }

        val toolbar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(editButton)
            addView(undoButton)
            addView(redoButton)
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
        }

        setContentView(root)
    }

    override fun onDestroy() {
        editorView.close()
        super.onDestroy()
    }
}

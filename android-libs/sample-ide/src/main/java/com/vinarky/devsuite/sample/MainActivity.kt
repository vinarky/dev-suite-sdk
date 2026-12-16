package com.vinarky.devsuite.sample

import android.app.Activity
import android.app.AlertDialog
import android.graphics.Color
import android.os.Bundle
import android.view.KeyEvent
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.Toast
import com.vinarky.devsuite.core.WorkspaceNativeHandle
import com.vinarky.devsuite.editor.EditorView
import com.vinarky.devsuite.terminal.TerminalView
import java.io.File

class MainActivity : Activity() {
    private lateinit var editorView: EditorView
    private lateinit var terminalView: TerminalView
    private lateinit var tabBarLayout: LinearLayout
    private lateinit var findBar: LinearLayout

    private val tabs = mutableListOf<Pair<Int, String>>()
    private var activeTabId = 1
    private var isNordTheme = false
    private var isSoftWrap = false
    private var hasSampleDiag = false

    private val sampleSnippets = mapOf(
        "plaintext" to "Welcome to dev-suite-sdk!\nZero built-in grammars in libdevsuite.so.\nSelect a dynamic language pack from [Lang] or edit freely.",
        "json" to "{\n  \"sdk\": \"dev-suite-sdk\",\n  \"engine\": \"rust-gpu\",\n  \"zeroBuiltinGrammar\": true,\n  \"features\": [\"ropey\", \"tree-sitter\", \"wgpu\"]\n}",
        "rust" to "fn main() {\n    let message = \"Hello from Rust!\";\n    println!(\"{message}\");\n}",
        "python" to "def fibonacci(n: int) -> int:\n    if n <= 1:\n        return n\n    return fibonacci(n - 1) + fibonacci(n - 2)\n",
        "javascript" to "export function greet(name) {\n  const msg = `Hello, \${name}!`;\n  return msg;\n}\n",
        "html" to "<!DOCTYPE html>\n<html>\n  <head><title>DevSuite</title></head>\n  <body><h1>Hello Web</h1></body>\n</html>\n",
        "css" to ".editor {\n  background-color: #1e222a;\n  font-family: monospace;\n  line-height: 1.45;\n}\n",
        "latex" to "\\documentclass{article}\n\\begin{document}\n\\section{Euler}\n\$e^{i\\pi} + 1 = 0\$\n\\end{document}\n",
        "r" to "x <- c(1, 2, 3, 4, 5)\nmean_val <- mean(x)\nprint(mean_val)\n",
        "matlab" to "function y = square_sum(a, b)\n  % Compute sum of squares\n  y = a.^2 + b.^2;\nend\n",
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        editorView = EditorView(this)
        terminalView = TerminalView(this).apply {
            linkEditor(editorView.nativeHandle())
        }

        val initialTabId = editorView.createTab(sampleSnippets.getValue("plaintext"), "plaintext")
        activeTabId = if (initialTabId > 0) initialTabId else 1
        tabs.add(activeTabId to "notes.txt")

        tabBarLayout = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(Color.rgb(24, 28, 35))
        }
        rebuildTabBar()

        val findInput = EditText(this).apply {
            hint = "Find..."
            setTextColor(Color.WHITE)
            setHintTextColor(Color.GRAY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val replaceInput = EditText(this).apply {
            hint = "Replace..."
            setTextColor(Color.WHITE)
            setHintTextColor(Color.GRAY)
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
        }
        val replaceAllBtn = Button(this).apply {
            text = "Replace All"
            setOnClickListener {
                val count = editorView.replaceAll(
                    findInput.text.toString(),
                    replaceInput.text.toString(),
                )
                Toast.makeText(this@MainActivity, "Replaced $count match(es)", Toast.LENGTH_SHORT).show()
            }
        }
        findBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            visibility = View.GONE
            setBackgroundColor(Color.rgb(34, 38, 46))
            addView(findInput)
            addView(replaceInput)
            addView(replaceAllBtn)
        }

        val editorToolbar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            addView(compactBtn("+Tab") {
                val idx = tabs.size + 1
                val id = editorView.createTab("// Tab $idx\n", "plaintext")
                if (id > 0) {
                    activeTabId = id
                    tabs.add(id to "tab_$idx.txt")
                    rebuildTabBar()
                }
            })
            addView(compactBtn("Lang") { showLanguagePicker() })
            addView(compactBtn("Theme") {
                isNordTheme = !isNordTheme
                val theme = if (isNordTheme) "nord" else "one_dark"
                editorView.setTheme(theme)
                terminalView.setTheme(theme)
            })
            addView(compactBtn("Find") {
                findBar.visibility = if (findBar.visibility == View.GONE) View.VISIBLE else View.GONE
            })
            addView(compactBtn("Wrap") {
                isSoftWrap = !isSoftWrap
                editorView.setSoftWrap(isSoftWrap)
            })
            addView(compactBtn("Undo") { editorView.undo() })
            addView(compactBtn("Redo") { editorView.redo() })
            addView(compactBtn("Compl") {
                if (!editorView.showAutocompletePopup()) {
                    Toast.makeText(this@MainActivity, "No completions at cursor", Toast.LENGTH_SHORT).show()
                }
            })
            addView(compactBtn("Diag") {
                hasSampleDiag = !hasSampleDiag
                if (hasSampleDiag) {
                    editorView.setDiagnostic(0, 0, 7, true)
                } else {
                    editorView.clearDiagnostics()
                }
            })
            addView(compactBtn("Files") { showWorkspaceFiles() })
        }

        val terminalBar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setBackgroundColor(Color.rgb(24, 28, 35))
            addView(compactBtn("Esc") { terminalView.sendRawBytes(byteArrayOf(0x1b)) })
            addView(compactBtn("Tab") { terminalView.sendRawBytes(byteArrayOf('\t'.code.toByte())) })
            addView(compactBtn("Ctrl+C") { terminalView.sendRawBytes(byteArrayOf(0x03)) })
            addView(compactBtn("↑") { terminalView.sendRawBytes("\u001b[A".toByteArray()) })
            addView(compactBtn("↓") { terminalView.sendRawBytes("\u001b[B".toByteArray()) })
            addView(compactBtn("←") { terminalView.sendRawBytes("\u001b[D".toByteArray()) })
            addView(compactBtn("→") { terminalView.sendRawBytes("\u001b[C".toByteArray()) })
            addView(compactBtn("Pwd") { terminalView.sendCommand("pwd && ls -la") })
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(HorizontalScrollView(this@MainActivity).apply { addView(tabBarLayout) })
            addView(HorizontalScrollView(this@MainActivity).apply { addView(editorToolbar) })
            addView(findBar)
            addView(editorView, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1.15f))
            addView(HorizontalScrollView(this@MainActivity).apply { addView(terminalBar) })
            addView(terminalView, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 0.85f))
        }

        setContentView(root)
    }

    private fun compactBtn(label: String, onClick: () -> Unit): Button =
        Button(this).apply {
            text = label
            isAllCaps = false
            setPadding(20, 8, 20, 8)
            setOnClickListener { onClick() }
        }

    private fun rebuildTabBar() {
        tabBarLayout.removeAllViews()
        for ((id, title) in tabs) {
            val btn = Button(this).apply {
                text = if (id == activeTabId) "[$title]" else title
                isAllCaps = false
                setTextColor(if (id == activeTabId) Color.CYAN else Color.LTGRAY)
                setBackgroundColor(Color.TRANSPARENT)
                setOnClickListener {
                    if (editorView.switchTab(id)) {
                        activeTabId = id
                        rebuildTabBar()
                    }
                }
                setOnLongClickListener {
                    if (tabs.size > 1 && editorView.closeTab(id)) {
                        tabs.removeAll { it.first == id }
                        activeTabId = tabs.first().first
                        editorView.switchTab(activeTabId)
                        rebuildTabBar()
                    }
                    true
                }
            }
            tabBarLayout.addView(btn)
        }
    }

    private fun showLanguagePicker() {
        val availablePacks = (assets.list("language-packs")?.toList().orEmpty() + listOf("plaintext"))
            .distinct()
            .sorted()
            .toTypedArray()

        AlertDialog.Builder(this)
            .setTitle("Select Language Pack")
            .setItems(availablePacks) { _, which ->
                val lang = availablePacks[which]
                if (lang == "plaintext") {
                    editorView.setLanguage("plaintext")
                    editorView.setText(sampleSnippets.getValue("plaintext"))
                    return@setItems
                }
                val loaded = tryLoadPackFromAssets(lang)
                sampleSnippets[lang]?.let { editorView.setText(it) }
                val msg = if (loaded) "Loaded dynamic pack: $lang" else "No .so binary for $lang (loaded sample text)"
                Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
            }
            .show()
    }

    private fun tryLoadPackFromAssets(lang: String): Boolean {
        val scmPath = "language-packs/$lang/highlights.scm"
        val scm = runCatching { assets.open(scmPath).bufferedReader().readText() }.getOrNull()
            ?: return false
        val soFile = File(applicationInfo.nativeLibraryDir, "libtree_sitter_$lang.so")
        val libraryPath = if (soFile.exists()) {
            soFile.absolutePath
        } else {
            "libtree_sitter_$lang.so"
        }
        return editorView.loadDynamicLanguage(
            name = lang,
            libraryPath = libraryPath,
            symbolName = "tree_sitter_$lang",
            highlightsScm = scm,
        )
    }

    private fun showWorkspaceFiles() {
        val files = WorkspaceNativeHandle.fuzzyFindFiles(filesDir.absolutePath, "", 30)
        val items = if (files.isEmpty()) arrayOf("(filesDir is empty)") else files.toTypedArray()
        AlertDialog.Builder(this)
            .setTitle("Workspace Files (filesDir)")
            .setItems(items, null)
            .show()
    }

    override fun onDestroy() {
        terminalView.close()
        editorView.close()
        super.onDestroy()
    }
}

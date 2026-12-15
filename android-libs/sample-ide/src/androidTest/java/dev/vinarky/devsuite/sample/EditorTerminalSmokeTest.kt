package dev.vinarky.devsuite.sample

import android.app.Instrumentation
import android.content.Context
import dev.vinarky.devsuite.core.EditorLanguage
import dev.vinarky.devsuite.editor.EditorView
import dev.vinarky.devsuite.terminal.TerminalView
import org.junit.Assert.assertTrue
import org.junit.Test

class EditorTerminalSmokeTest {
    @Test
    fun editorAndTerminalNativeHandlesWorkOnDevice() {
        val context: Context = Instrumentation().targetContext ?: return
        val editor = EditorView(context)
        val terminal = TerminalView(context)
        try {
            assertTrue(editor.setLanguage(EditorLanguage.RUST))
            assertTrue(editor.setText("fn main() {}\n"))
            assertTrue(editor.replaceText(10, 10, "let x = 1;"))
            assertTrue(editor.undo())
            assertTrue(editor.redo())
            terminal.linkEditor(editor.nativeHandle())
            assertTrue(terminal.sendCommand("echo ok"))
        } finally {
            terminal.close()
            editor.close()
        }
    }
}

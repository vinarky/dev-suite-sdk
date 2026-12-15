package dev.vinarky.devsuite.core

import org.junit.Assert.assertEquals
import org.junit.Test

class EditorLanguageTest {
    @Test
    fun mapsFileExtensionsToEditorLanguage() {
        assertEquals(EditorLanguage.JSON, EditorLanguage.fromExtension("json"))
        assertEquals(EditorLanguage.RUST, EditorLanguage.fromExtension(".rs"))
        assertEquals(EditorLanguage.PYTHON, EditorLanguage.fromExtension("PY"))
        assertEquals(EditorLanguage.JAVA, EditorLanguage.fromExtension(".java"))
        assertEquals(EditorLanguage.PLAIN_TEXT, EditorLanguage.fromExtension("txt"))
    }

    @Test
    fun preservesStableNativeIds() {
        assertEquals(0, EditorLanguage.PLAIN_TEXT.nativeId)
        assertEquals(1, EditorLanguage.JSON.nativeId)
        assertEquals(2, EditorLanguage.RUST.nativeId)
        assertEquals(3, EditorLanguage.PYTHON.nativeId)
        assertEquals(4, EditorLanguage.JAVA.nativeId)
    }
}

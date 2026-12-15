package com.vinarky.devsuite.core

import org.junit.Assert.assertEquals
import org.junit.Test

class EditorLanguageTest {
    @Test
    fun mapsFileExtensionsToStandardLanguageNames() {
        assertEquals("json", EditorLanguageRegistry.languageNameForExtension("json"))
        assertEquals("rust", EditorLanguageRegistry.languageNameForExtension(".rs"))
        assertEquals("python", EditorLanguageRegistry.languageNameForExtension("PY"))
        assertEquals("java", EditorLanguageRegistry.languageNameForExtension(".java"))
        assertEquals("html", EditorLanguageRegistry.languageNameForExtension("html"))
        assertEquals("css", EditorLanguageRegistry.languageNameForExtension(".css"))
        assertEquals("javascript", EditorLanguageRegistry.languageNameForExtension("js"))
        assertEquals("typescript", EditorLanguageRegistry.languageNameForExtension(".tsx"))
        assertEquals("latex", EditorLanguageRegistry.languageNameForExtension("tex"))
        assertEquals("matlab", EditorLanguageRegistry.languageNameForExtension(".m"))
        assertEquals("r", EditorLanguageRegistry.languageNameForExtension("R"))
        assertEquals("plaintext", EditorLanguageRegistry.languageNameForExtension("txt"))
    }
}

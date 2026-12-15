package com.vinarky.devsuite.core

object WorkspaceNativeHandle {
    init {
        System.loadLibrary("devsuite")
    }

    fun fuzzyFindFiles(rootDir: String, query: String, limit: Int = 50): List<String> {
        val raw = nativeFuzzyFindFiles(rootDir, query, limit).orEmpty()
        return if (raw.isEmpty()) emptyList() else raw.split('\n').filter { it.isNotEmpty() }
    }

    fun searchInProject(rootDir: String, query: String, limit: Int = 50): List<String> {
        val raw = nativeSearchInProject(rootDir, query, limit).orEmpty()
        return if (raw.isEmpty()) emptyList() else raw.split('\n').filter { it.isNotEmpty() }
    }

    private external fun nativeFuzzyFindFiles(rootDir: String, query: String, limit: Int): String?
    private external fun nativeSearchInProject(rootDir: String, query: String, limit: Int): String?
}

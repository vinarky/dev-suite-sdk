package com.vinarky.devsuite.core

import java.io.Closeable

class PdfNativeHandle private constructor(pdfPath: String, pdfiumLibPath: String) : Closeable {
    private var pointer: Long = nativeOpen(pdfPath, pdfiumLibPath)

    enum class ColorMode(val value: Int) {
        NORMAL(0),
        INVERTED(1),
        SEPIA(2),
    }

    @Synchronized
    fun pageCount(): Int {
        val ptr = pointer
        return if (ptr == 0L) 0 else nativeGetPageCount(ptr)
    }

    @Synchronized
    fun pageSizePt(pageIndex: Int): FloatArray? {
        val ptr = pointer
        return if (ptr == 0L) null else nativeGetPageSizePt(ptr, pageIndex)
    }

    @Synchronized
    fun renderPageRgba(
        pageIndex: Int,
        widthPx: Int,
        heightPx: Int,
        colorMode: ColorMode = ColorMode.NORMAL,
    ): ByteArray? {
        val ptr = pointer
        return if (ptr == 0L) null else nativeRenderPageRgba(ptr, pageIndex, widthPx, heightPx, colorMode.value)
    }

    @Synchronized
    fun renderTileRgba(
        pageIndex: Int,
        fullWidthPx: Int,
        fullHeightPx: Int,
        tileXPx: Int,
        tileYPx: Int,
        tileWidthPx: Int,
        tileHeightPx: Int,
        colorMode: ColorMode = ColorMode.NORMAL,
    ): ByteArray? {
        val ptr = pointer
        return if (ptr == 0L) {
            null
        } else {
            nativeRenderTileRgba(
                ptr,
                pageIndex,
                fullWidthPx,
                fullHeightPx,
                tileXPx,
                tileYPx,
                tileWidthPx,
                tileHeightPx,
                colorMode.value,
            )
        }
    }

    @Synchronized
    fun selectTextRangeJson(
        pageIndex: Int,
        x1Pt: Float,
        y1Pt: Float,
        x2Pt: Float,
        y2Pt: Float,
    ): String {
        val ptr = pointer
        return if (ptr == 0L) {
            "{\"text\":\"\",\"rects\":[]}"
        } else {
            nativeSelectTextRangeJson(ptr, pageIndex, x1Pt, y1Pt, x2Pt, y2Pt) ?: "{\"text\":\"\",\"rects\":[]}"
        }
    }

    @Synchronized
    fun extractPageText(pageIndex: Int): String {
        val ptr = pointer
        return if (ptr == 0L) "" else nativeExtractPageText(ptr, pageIndex).orEmpty()
    }

    @Synchronized
    fun extractTextInRect(
        pageIndex: Int,
        xPt: Float,
        yPt: Float,
        widthPt: Float,
        heightPt: Float,
    ): String {
        val ptr = pointer
        return if (ptr == 0L) "" else nativeExtractTextInRect(ptr, pageIndex, xPt, yPt, widthPt, heightPt).orEmpty()
    }

    @Synchronized
    fun searchJson(query: String, caseSensitive: Boolean = false): String {
        val ptr = pointer
        return if (ptr == 0L) "[]" else nativeSearchJson(ptr, query, caseSensitive) ?: "[]"
    }

    @Synchronized
    fun pageLinksJson(pageIndex: Int): String {
        val ptr = pointer
        return if (ptr == 0L) "[]" else nativeGetPageLinksJson(ptr, pageIndex) ?: "[]"
    }

    @Synchronized
    fun outlineJson(): String {
        val ptr = pointer
        return if (ptr == 0L) "[]" else nativeGetOutlineJson(ptr) ?: "[]"
    }

    @Synchronized
    fun synctexInverseJson(page1Based: Int, xPt: Float, yPt: Float): String? {
        val ptr = pointer
        return if (ptr == 0L) null else nativeSyncTexInverseJson(ptr, page1Based, xPt, yPt)
    }

    @Synchronized
    fun synctexForwardJson(fileQuery: String, line1Based: Int): String? {
        val ptr = pointer
        return if (ptr == 0L) null else nativeSyncTexForwardJson(ptr, fileQuery, line1Based)
    }

    @Synchronized
    fun reloadSyncTex(synctexPath: String): Boolean {
        val ptr = pointer
        return ptr != 0L && nativeReloadSyncTex(ptr, synctexPath)
    }

    @Synchronized
    override fun close() {
        val ptr = pointer
        if (ptr != 0L) {
            pointer = 0L
            nativeClose(ptr)
        }
    }

    private external fun nativeOpen(pdfPath: String, pdfiumLibPath: String): Long
    private external fun nativeClose(pointer: Long)
    private external fun nativeGetPageCount(pointer: Long): Int
    private external fun nativeGetPageSizePt(pointer: Long, pageIndex: Int): FloatArray?
    private external fun nativeRenderPageRgba(
        pointer: Long,
        pageIndex: Int,
        widthPx: Int,
        heightPx: Int,
        colorMode: Int,
    ): ByteArray?
    private external fun nativeRenderTileRgba(
        pointer: Long,
        pageIndex: Int,
        fullWidthPx: Int,
        fullHeightPx: Int,
        tileXPx: Int,
        tileYPx: Int,
        tileWidthPx: Int,
        tileHeightPx: Int,
        colorMode: Int,
    ): ByteArray?
    private external fun nativeSelectTextRangeJson(
        pointer: Long,
        pageIndex: Int,
        x1Pt: Float,
        y1Pt: Float,
        x2Pt: Float,
        y2Pt: Float,
    ): String?
    private external fun nativeExtractPageText(pointer: Long, pageIndex: Int): String?
    private external fun nativeExtractTextInRect(
        pointer: Long,
        pageIndex: Int,
        xPt: Float,
        yPt: Float,
        wPt: Float,
        hPt: Float,
    ): String?
    private external fun nativeSearchJson(pointer: Long, query: String, caseSensitive: Boolean): String?
    private external fun nativeGetPageLinksJson(pointer: Long, pageIndex: Int): String?
    private external fun nativeGetOutlineJson(pointer: Long): String?
    private external fun nativeSyncTexInverseJson(pointer: Long, page1Based: Int, xPt: Float, yPt: Float): String?
    private external fun nativeSyncTexForwardJson(pointer: Long, fileQuery: String, line1Based: Int): String?
    private external fun nativeReloadSyncTex(pointer: Long, synctexPath: String): Boolean

    companion object {
        init {
            System.loadLibrary("devsuite")
        }

        fun open(pdfPath: String, pdfiumLibPath: String): PdfNativeHandle? {
            val handle = PdfNativeHandle(pdfPath, pdfiumLibPath)
            return if (handle.pointer == 0L) null else handle
        }
    }
}

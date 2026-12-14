package dev.vinarky.devsuite.core

interface NativeHandle : AutoCloseable {
    val pointer: Long
}

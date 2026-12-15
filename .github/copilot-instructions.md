# Copilot Instructions — `dev-suite-sdk`

> **Authoritative Architecture & Roadmap:** Always read [`docs/ARCHITECTURE_PLAN.md`](../docs/ARCHITECTURE_PLAN.md) before making architectural or cross-module changes.

## Project Architecture

`dev-suite-sdk` is a modular monorepo combining native Rust cores (`rust-core/`) and Kotlin Android Library modules (`android-libs/`, packaged as `.aar`).

### Core Architectural Decisions (Option A — Rust-First)
- **Single Source of Truth in Rust:** All document state (`Rope`), syntax trees, cursors, selections, scroll/viewport state, PTY sessions, and terminal grids live in Rust. Kotlin must **not** duplicate text buffers or highlight lists.
- **Full Rust GPU Rendering:** Text and terminal rendering are performed in Rust via `ANativeWindow` (`render-core`), with Kotlin `SurfaceView` acting only as a thin OS shell for `Surface`, touch events, and Android `InputConnection` (IME).
- **Direct Native Inter-Module Communication:** `editor-core` and `terminal-core` communicate directly in Rust via `shared-abi` channels/events—never by round-tripping payloads through Kotlin/JNI.

### Modules

1. **Shared Contract Layer**
   - `rust-core/shared-abi` (Rust) & `android-libs/suite-core` (Kotlin/Android)
   - Serve as lightweight communication contracts defining `NativeHandle` abstractions, native event-bus/channel types, and Kotlin lifecycle interfaces.
   - **Rule:** Keep `shared-abi` and `suite-core` free of heavy dependencies (no `ropey`, `tree-sitter`, `wgpu`, `vte`, `jni`, UI toolkits, etc.).

2. **Shared GPU Renderer**
   - `rust-core/render-core` (Rust)
   - Owns `ANativeWindow` surface lifecycle, GPU pipeline (`wgpu` / OpenGL ES), and text shaping / glyph atlas (`cosmic-text`), shared by both editor and terminal.

3. **Editor Stack**
   - `rust-core/editor-core` (pure Rust: `ropey` Rope buffer, `tree-sitter` incremental parsing, cursor/selection, viewport state).
   - `android-libs/editor-view` (Kotlin/Android): thin `SurfaceView` shell forwarding `Surface`, touch/fling gestures, and `InputConnection` (IME/Gboard compatibility, *composing text*, on-demand cursor-slice queries) to Rust—with **no** `Canvas.onDraw` text rendering and **no** Kotlin-side copy of the document text.

4. **Terminal Stack**
   - `rust-core/terminal-core` (pure Rust: PTY management, VT100/ANSI state-machine parser following `alacritty_terminal` patterns, grid & scrollback).
   - `android-libs/terminal-view` (Kotlin/Android): thin `SurfaceView` shell forwarding `Surface`, touch, and terminal `InputConnection` (including `Ctrl`/`Alt`/`Esc`/`Tab`/arrow keys) to Rust.

5. **Unified JNI Entry Point**
   - `rust-core/suite-jni`: compiles to unified `libdevsuite.so` so `editor-core`, `terminal-core`, and `render-core` share one GPU context and glyph atlas (`editor-jni` is only a temporary Phase 4 bridge before merging into `suite-jni` in Phase 5).

6. **Sample Application**
   - `android-libs/sample-ide`: integration/demo Android app consuming the `.aar` modules.

## Critical Engineering & Safety Rules

- **UTF-8 Boundary Safety (Anti-Panic):** Every character/line/byte index operation crossing between Kotlin (UTF-16 `CharSequence` / `String`) and Rust (UTF-8 `&str` / `Rope`) **must** safely validate UTF-8 byte offsets and character boundaries. Never slice or index Rust strings at unvalidated byte offsets; return explicit errors or clamp safely to avoid panics across FFI/JNI boundaries.
- **FFI / JNI Lifetime Safety:** All native pointers exposed via `NativeHandle` must have explicit ownership, null checks, and deterministic release/close paths.
- **Separation of Concerns:** Core logic and state belong in `*-core` crates; JNI marshaling belongs in `*-jni` crates; Android UI/IME/View logic belongs in `android-libs/*`.

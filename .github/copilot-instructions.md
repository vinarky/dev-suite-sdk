# Copilot Instructions — `dev-suite-sdk`

## Project Architecture

`dev-suite-sdk` is a modular monorepo combining native Rust cores (`rust-core/`) and Kotlin Android Library modules (`android-libs/`, packaged as `.aar`).

### Modules

1. **Shared Contract Layer**
   - `rust-core/shared-abi` (Rust) & `android-libs/suite-core` (Kotlin/Android)
   - Serve as lightweight communication contracts defining C-ABI pointers / `NativeHandle` abstractions and Kotlin interfaces.
   - **Rule:** Keep `shared-abi` and `suite-core` free of heavy dependencies (no `ropey`, `tree-sitter`, UI toolkits, etc.).

2. **Editor Stack**
   - `rust-core/editor-core` + `rust-core/editor-jni` → compiles to `libeditor.so`.
   - Uses `ropey` (Rope text buffer) and `tree-sitter` for incremental syntax parsing.
   - `android-libs/editor-view` (Kotlin/Android) **must** adapt `InputConnection`, *composing text*, *selection handle*, and *fling physics* patterns from `sora-editor` to ensure full compatibility with Android IMEs (such as Gboard).

3. **Terminal Stack**
   - `rust-core/terminal-core` + `rust-core/terminal-jni` → compiles to `libterminal.so`.
   - Built around PTY management and a VT100/ANSI state-machine parser following `alacritty_terminal` patterns.
   - `android-libs/terminal-view` renders and interacts with the native terminal session on Android.

4. **Sample Application**
   - `android-libs/sample-ide`: integration/demo Android app consuming the `.aar` modules.

## Critical Engineering & Safety Rules

- **UTF-8 Boundary Safety (Anti-Panic):** Every character/line/byte index operation crossing between Kotlin (UTF-16 `CharSequence` / `String`) and Rust (UTF-8 `&str` / `Rope`) **must** safely validate UTF-8 byte offsets and character boundaries. Never slice or index Rust strings at unvalidated byte offsets; return explicit errors or clamp safely to avoid panics across FFI/JNI boundaries.
- **FFI / JNI Lifetime Safety:** All native pointers exposed via `NativeHandle` must have explicit ownership, null checks, and deterministic release/close paths.
- **Separation of Concerns:** Core logic and state belong in `*-core` crates; JNI marshaling belongs in `*-jni` crates; Android UI/IME/View logic belongs in `android-libs/*`.

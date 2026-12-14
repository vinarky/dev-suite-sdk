# dev-suite-sdk

Modular monorepo combining native Rust cores (`rust-core`) and Kotlin Android Library `.aar` modules (`android-libs`) for high-performance code editing and terminal emulation on Android.

## Workspace Structure

```text
dev-suite-sdk/
├── rust-core/
│   ├── shared-abi/      # Lightweight C-ABI / NativeHandle contract (no heavy deps)
│   ├── editor-core/     # Rope buffer (ropey) & syntax engine (tree-sitter)
│   ├── editor-jni/      # JNI bindings producing libeditor.so
│   ├── terminal-core/   # PTY & VT100/ANSI parser (alacritty_terminal pattern)
│   └── terminal-jni/    # JNI bindings producing libterminal.so
├── android-libs/
│   ├── suite-core/      # Lightweight Kotlin contracts & NativeHandle interfaces
│   ├── editor-view/     # Android code editor view (InputConnection, IME, fling)
│   ├── terminal-view/   # Android terminal emulator view
│   └── sample-ide/      # Sample Android app integrating the SDK modules
└── .github/
    ├── copilot-instructions.md
    ├── copilot-setup-steps.yml
    └── workflows/ci.yml
```

## Editor syntax highlighting

The editor currently bundles the Tree-sitter JSON grammar. `EditorView.setText`
sets the source, and `replaceText` accepts UTF-16 offsets while validating
surrogate boundaries before applying incremental native edits. Call `close()`
when the view is no longer needed to release its native editor handle.

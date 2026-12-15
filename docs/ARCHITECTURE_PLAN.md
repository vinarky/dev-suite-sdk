# Architecture & Execution Plan — `dev-suite-sdk`

> **Single Source of Truth (Kitab Suci Proyek)**  
> Dokumen ini adalah acuan arsitektur, aturan teknis, dan roadmap eksekusi untuk membangun **`dev-suite-sdk`** sebagai SDK editor kode (pengganti `sora-editor`) dan terminal emulator terintegrasi berbasis **Rust-first** untuk Android.

---

## 1. Prinsip Arsitektur Utama (Non-Negotiable)

1. **Rust sebagai Single Source of Truth**
   - Seluruh state teks (`Rope`), syntax tree (`Tree-sitter`), kursor, seleksi, *undo/redo*, *line wrapping*, kalkulasi *viewport/scroll*, PTY, dan *terminal grid* hidup **100% di Rust**.
   - **Dilarang menduplikasi state** di Kotlin (Kotlin tidak boleh menyimpan salinan `text: String` atau `List<HighlightSpan>`).

2. **Opsi A: Full Rust GPU Rendering (`SurfaceView` + `ANativeWindow`)**
   - Rendering teks editor dan grid terminal dilakukan **100% di Rust** langsung ke GPU melalui `ANativeWindow` (OpenGL ES / Vulkan / `wgpu` + *font shaping/glyph atlas* seperti `cosmic-text`).
   - Kotlin (`editor-view`, `terminal-view`) hanya berperan sebagai **thin OS shell** untuk:
     - Menyediakan `SurfaceView` (`SurfaceHolder.Callback` → meneruskan `Surface` ke Rust).
     - Meneruskan `MotionEvent` (sentuhan/scroll/fling) ke Rust.
     - Menjembatani `InputConnection` / IME Android (Gboard, *composing text*, backspace, simbol) ke Rust.
   - **Tidak ada `Canvas.onDraw()`** di Kotlin untuk merender teks editor maupun terminal.

3. **Komunikasi Editor ↔ Terminal Langsung di Native Rust**
   - Karena `editor-core` dan `terminal-core` berjalan di proses native yang sama, seluruh komunikasi data/event antar-keduanya (mis. *run file*, *send selection*, *jump to error `file:line:col`*, *working directory sync*, *file reload*) terjadi **langsung di Rust** melalui kontrak `shared-abi` dan channel internal (mis. `crossbeam-channel` / `std::sync::mpsc`).
   - **Dilarang** melewatkan payload teks atau event data editor ↔ terminal melalui JVM/Kotlin. Kotlin hanya menerima sinyal ringan jika ada perubahan UI level OS (mis. pindah tab aktif).

4. **Shared GPU Runtime (`render-core`)**
   - Editor dan terminal berbagi satu modul renderer (`render-core`) dan satu GPU context/glyph atlas agar hemat memori GPU, tidak ada duplikasi shader/font cache, dan *frame pacing* konsisten.

---

## 2. Baseline Saat Ini (Branch `main`)

Status yang sudah berhasil dibangun dan lulus CI (`49331234331`):
- `rust-core/shared-abi`: Kontrak `NativeHandle = *mut c_void`.
- `rust-core/editor-core`:
  - `TextBuffer` berbasis `ropey` (`insert`, `delete`, `undo`, `redo`, `line_column_to_byte_offset`).
  - `SyntaxHighlighter` berbasis `tree-sitter` + `tree-sitter-json` (`set_source`, `replace` incremental, `highlights`).
  - 8 unit tests lulus.
- `rust-core/editor-jni`: Binding JNI dasar (`libeditor.so`) + konversi UTF-8 ↔ UTF-16. 2 unit tests lulus.
- `android-libs/suite-core` & `editor-view`: `EditorNativeHandle.kt` dan `EditorView.kt` prototipe awal (masih memakai `Canvas.onDraw` dan menyimpan salinan `text` di Kotlin).
- `terminal-core`, `terminal-jni`, `terminal-view`, `sample-ide`: Masih berupa folder placeholder (`.gitkeep`).

**Gap Utama yang Harus Diselesaikan:**
1. `TextBuffer` (`ropey`) di `editor-core` belum terhubung ke `editor-jni` (JNI masih membungkus `SyntaxHighlighter` dengan `String` biasa).
2. `EditorView.kt` masih menduplikasi teks dan menggambar via `Canvas` Kotlin.
3. Belum ada `InputConnection` (IME), kursor, seleksi, dan scrolling/fling.
4. Modul terminal dan `sample-ide` belum diimplementasikan.

---

## 3. Target Struktur Workspace

```text
dev-suite-sdk/
├── docs/
│   └── ARCHITECTURE_PLAN.md      # Dokumen ini (Single Source of Truth)
├── rust-core/
│   ├── shared-abi/               # Kontrak ringan: NativeHandle, EventBus, command/event enums, C-ABI types
│   ├── render-core/              # Shared GPU renderer (ANativeWindow + wgpu/GLES + cosmic-text glyph atlas)
│   ├── editor-core/              # EditorDocument (Rope + Tree-sitter + Cursor/Selection + Viewport)
│   ├── terminal-core/            # PTY manager + VT100/ANSI parser + Grid + Scrollback
│   └── suite-jni/                # Pintu masuk JNI terpadu (libdevsuite.so) untuk Surface, Input, & Event
└── android-libs/
    ├── suite-core/               # Thin Kotlin native bridge & lifecycle contracts
    ├── editor-view/              # SurfaceView + InputConnection (IME) + Touch forwarding
    ├── terminal-view/            # SurfaceView + Terminal InputConnection (Ctrl/Alt/Esc/Arrows)
    └── sample-ide/               # Aplikasi Android demo yang menggabungkan Editor + Terminal
```

> **Keputusan Packaging `.so` (Tegas):**  
> Target final SDK adalah **satu shared library (`libdevsuite.so`)** melalui crate `suite-jni`. Pada Phase 4, `editor-jni` yang sudah ada boleh dipakai sementara untuk validasi awal `EditorDocument` di `sample-ide`, lalu pada **Phase 5** digabung/berevolusi menjadi `suite-jni` (`libdevsuite.so`) agar `editor-core`, `terminal-core`, dan `render-core` berbagi satu GPU context & font atlas tanpa overhead marshalling.

---

## 4. Aturan Keselamatan & Performa (Engineering Guardrails)

1. **UTF-8 ↔ UTF-16 Boundary Safety**:
   - Android/IME bekerja dalam UTF-16 (`CharSequence`), sedangkan Rust bekerja dalam UTF-8 (`Rope`/`&str`).
   - Semua konversi offset dan *composing region* wajib memvalidasi *surrogate pair* di sisi Kotlin dan *char boundary* di sisi Rust. Jangan pernah melakukan slice byte tanpa validasi.
2. **`ANativeWindow` & Thread Lifecycle Safety**:
   - Ketika Android memanggil `surfaceDestroyed`, render thread Rust **wajib** berhenti mengakses `ANativeWindow` secara sinkron sebelum `ANativeWindow_release` dipanggil.
   - **Surface Reattach & Session Persistence**: `EditorDocument` dan sesi PTY `terminal-core` harus dapat bertahan melampaui lifecycle `View`/`Activity` (di-hold melalui `ViewModel`/Service) dan bisa di-*reattach* ke `ANativeWindow` baru saat rotasi layar atau pindah tab tanpa memutus shell maupun menghilangkan *undo history*.
   - Tidak boleh ada *panic* menembus batas JNI (`catch_unwind` wajib di setiap entry point JNI).
3. **Zero-Allocation Hot Path**:
   - Render loop dan input handler di Rust tidak boleh mengalokasikan ulang seluruh buffer/dokumen per frame. Gunakan *viewport culling* (hanya *shape* dan render baris yang terlihat di layar).
4. **IME & Keyboard Compatibility**:
   - `EditorView` wajib mengimplementasikan `InputConnection` (`setComposingText`, `commitText`, `deleteSurroundingText`, `getExtractedText`, `sendKeyEvent`) dengan perilaku yang kompatibel dengan Gboard dan keyboard pihak ketiga di Android.
   - Untuk query IME seperti `getTextBeforeCursor()`, `getTextAfterCursor()`, dan `getSelectedText()`, Kotlin **tidak boleh** menyimpan cache teks—melainkan meminta **slice pendek on-demand** (maks. 512–1024 karakter di sekitar kursor) langsung dari Rust via JNI.

5. **Model Threading & Sinkronisasi (Anti-Deadlock & Anti-Tearing)**:
   - **Android UI Thread**: Hanya menangani `MotionEvent`, `InputConnection`, dan lifecycle `SurfaceHolder` (tidak pernah melakukan parsing, *text shaping*, atau rendering).
   - **GPU Render Thread (Rust)**: Dimiliki oleh `render-core`, berjalan dengan mekanisme *dirty-flag / frame request* (hanya render saat ada perubahan teks, scroll, kursor blink, atau output PTY baru) agar hemat baterai.
   - **PTY Reader Thread (Rust)**: Membaca output shell secara non-blocking/async di background, memperbarui grid `terminal-core`, lalu memberi sinyal *dirty* ke Render Thread.
   - **Locking Rule**: Lock state dokumen/grid harus sesingkat mungkin (atau menggunakan *snapshot/double-buffer* render data) agar Render Thread tidak pernah memblokir UI Thread.

6. **Strategi Font Android untuk `cosmic-text`**:
   - Karena NDK/Rust tidak otomatis membaca konfigurasi font Android, `render-core` wajib membundel minimal satu font monospace utama (mis. JetBrains Mono) dan/atau memuat fallback sistem dari `/system/fonts/` (termasuk emoji/CJK) saat inisialisasi.

---

## 4A. Mekanisme Penegakan (*Anti-Violation Enforcement*)

Agar aturan di dokumen ini tidak sekadar menjadi teks tetapi **dipaksa oleh struktur kode & CI**:
1. **Batas Dependency Crate (`Cargo.toml`)**:
   - `shared-abi`: **Zero heavy dependencies** (dilarang `ropey`, `tree-sitter`, `wgpu`, `vte`, `jni`).
   - `editor-core` & `terminal-core`: **Dilarang** bergantung pada `jni` atau API Android (`ndk`). Keduanya harus tetap bisa dikompilasi dan diuji dengan `cargo test` di host Linux/Windows.
   - `render-core`: Hanya menangani abstraksi GPU & `cosmic-text` (tidak boleh berisi logika bisnis editor/terminal).
2. **Batas Layer Kotlin (`android-libs`)**:
   - `editor-view` dan `terminal-view` **dilarang** meng-override `onDraw(canvas: Canvas)` untuk menggambar teks/grid, serta **dilarang** memiliki field penyimpan dokumen (`var text: String`, `List<HighlightSpan>`, dll.).
3. **CI Quality Gates (`.github/workflows/ci.yml`)**:
   - Setiap PR wajib lulus: `cargo test --workspace`, build Android NDK (`arm64-v8a` & `x86_64`), dan build Gradle (`assembleDebug` + unit/instrumentation test).
   - Tambahkan **automated architecture guard step** di CI (script/check otomatis) yang memverifikasi:
     - `shared-abi/Cargo.toml`, `editor-core/Cargo.toml`, dan `terminal-core/Cargo.toml` tidak memiliki dependency `jni` atau `ndk`.
     - Mulai Phase 5 ke atas, `android-libs/editor-view` dan `android-libs/terminal-view` tidak mengandung `onDraw(` maupun field penyimpan salinan dokumen.

---

## 5. Roadmap Eksekusi Bertahap

### Phase 4 — Konsolidasi `editor-core` & Menghidupkan `sample-ide`
**Tujuan:** Menyatukan `TextBuffer` + `SyntaxHighlighter` dan memastikan library native berjalan nyata di Android.
- [ ] Buat `EditorDocument` di `editor-core` yang menyatukan `TextBuffer` (`ropey`), `SyntaxHighlighter` (`tree-sitter`), posisi kursor, dan seleksi teks (hapus penyimpanan `source: String` terpisah di `SyntaxHighlighter` jika memungkinkan atau sinkronkan langsung dari `Rope`).
- [ ] Sambungkan `EditorDocument` ke layer JNI (`undo`, `redo`, edit berbasis UTF-16/line-col).
- [ ] Daftarkan `:sample-ide` di `android-libs/settings.gradle.kts` dan buat `MainActivity` minimal untuk menjalankan editor di emulator/perangkat. *(Catatan: `Canvas` di `EditorView.kt` pada tahap ini hanya sementara untuk smoke-test JNI sebelum dihapus total di Phase 5).*
- [ ] Tambahkan target `x86_64-linux-android` di `.github/workflows/ci.yml` (di samping `arm64-v8a`) agar bisa diuji di emulator x86_64.
- [ ] Tambahkan automated architecture guard step di CI untuk memastikan batas dependency `Cargo.toml` tidak dilanggar.
- **Definition of Done:** `sample-ide` ter-build menjadi APK, `TextBuffer` (`ropey`) + `undo`/`redo` + Tree-sitter berjalan melalui JNI tanpa error.

### Phase 5 — `render-core` (Opsi A: Full Rust GPU Rendering) & `EditorView` Interaktif
**Tujuan:** Menghilangkan rendering `Canvas` Kotlin dan menjadikan editor interaktif setara `sora-editor`.
- [ ] Buat crate `rust-core/render-core`:
  - Integrasi `ANativeWindow` dari Android `Surface`.
  - Setup GPU pipeline (`wgpu` / OpenGL ES) + *text shaping & glyph atlas* (`cosmic-text`).
  - Dukungan DPI scaling, *scrolling* halus, kursor, highlight seleksi, dan *line numbers* (gutter).
- [ ] Evolusikan/gabungkan `editor-jni` menjadi `suite-jni` (`libdevsuite.so`) agar `EditorDocument` + `render-core` berjalan dalam satu runtime native.
- [ ] Refactor `editor-view` (`EditorView.kt`) dari `View.onDraw(Canvas)` menjadi `SurfaceView` tipis yang meneruskan `Surface`, `MotionEvent` (tap, drag, fling), dan `InputConnection` (IME) ke Rust.
- [ ] Hapus seluruh duplikasi `text: String` dan `highlights: List` di `EditorView.kt`, serta aktifkan CI guard anti-`onDraw` untuk `editor-view`.
- **Definition of Done:** Mengetik lewat Gboard (termasuk *composing text*, emoji, backspace, enter), scrolling cepat di file besar, dan syntax highlighting berjalan mulus di GPU lewat Rust.

### Phase 6 — Terminal Terintegrasi (`terminal-core` + `terminal-view`) & Komunikasi Native
**Tujuan:** Membangun terminal emulator berbasis PTY & VT100/ANSI yang berkomunikasi langsung dengan editor di Rust.
- [ ] Implementasikan `rust-core/terminal-core`:
  - Manajemen PTY Linux/Android (`openpty` / `forkpty`, spawning `/system/bin/sh`).
  - Parser VT100/ANSI (`vte` atau pola `alacritty_terminal`) yang memelihara *terminal grid*, warna ANSI 16/256/truecolor, kursor terminal, dan *scrollback buffer*.
- [ ] Hubungkan `terminal-core` ke `render-core` agar grid terminal dirender oleh GPU pipeline dan font atlas yang sama dengan editor.
- [ ] Buat `android-libs/terminal-view` (`SurfaceView` + `InputConnection` + tombol bantu seperti `Ctrl`, `Alt`, `Esc`, `Tab`, panah).
- [ ] Perluas `shared-abi` dengan `SuiteEventBus` / channel native untuk komunikasi langsung `editor-core` ↔ `terminal-core`:
  - Editor → Terminal: `RunCommand`, `SendSelection`, `SyncWorkingDir`.
  - Terminal → Editor: `OpenLocation { path, line, col }` (tap stacktrace/error), `NotifyFileChanged`.
- [ ] Integrasikan `TerminalView` dan `EditorView` dalam satu layout di `sample-ide`.
- **Definition of Done:** Shell interaktif berjalan di `sample-ide`, output berwarna ter-render via GPU Rust, dan klik error di terminal bisa langsung melompat ke baris terkait di editor.

### Phase 7 — Multi-Bahasa Dinamis, Optimasi, Pengujian End-to-End, & Rilis `.aar`
**Tujuan:** Menyiapkan SDK agar siap pakai di produksi dengan arsitektur *dynamic language packs* yang konsisten dan ringan.
- [ ] Abstraksikan bahasa di `editor-core` melalui `LanguageRegistry` dengan pemuatan dinamis *Tree-sitter language packs* (`.so` via `libloading`/`dlopen` + `language.toml` + *Tree-sitter `.scm` highlight queries*) serta *viewport byte-range query culling*, sehingga bahasa apa pun (HTML, CSS, JS/TS, Rust, Python, Java, LaTeX, MATLAB/Octave, R, dll.) dapat dimuat secara *lazy* tanpa membengkakkan `libdevsuite.so`.
- [ ] Optimalkan *frame pacing*, *glyph cache eviction*, dan konsumsi baterai/memori di Android.
- [ ] Tambahkan unit test Kotlin/JVM dan *Android instrumentation test* di `sample-ide` untuk menguji `InputConnection`, JNI safety, dan terminal PTY.
- [ ] Siapkan konfigurasi `maven-publish` dan build multi-ABI (`arm64-v8a`, `armeabi-v7a`, `x86_64`) untuk distribusi `.aar`.
- **Definition of Done:** Seluruh test Rust + Android lulus di CI, artefak `.aar` siap dipublikasikan.

### Phase 8 — Zed-Grade IDE Maturity (LSP, Structural Editing, Workspace, & Themes)
**Tujuan:** Mengangkat kapabilitas editor dan terminal dari level komponen SDK menjadi pengalaman IDE matang setara Zed di desktop—tetap 100% digerakkan oleh Rust.
- [ ] **LSP Client di Rust**:
  - Tambahkan modul/crate LSP client (JSON-RPC async via `stdio`/socket) untuk server bahasa lokal (`rust-analyzer`, `clangd`, `pyright`, dll.).
  - Tampilkan *diagnostics* (underline error/warning), data *autocomplete*, *hover info*, dan *go-to-definition* langsung di `editor-core` + `render-core`.
- [ ] **Tree-sitter Structural Editing & Multi-Cursor**:
  - Implementasikan *code folding*, *bracket matching*, *auto-indent* berbasis AST, *sticky scroll/breadcrumbs*, *multi-cursor*, serta *Find & Replace* cepat (`regex`).
- [ ] **Workspace Indexer, File Watcher, & Fuzzy Finder**:
  - Tambahkan file watcher (`notify`/`inotify`) + crawler `.gitignore`-aware (`ignore`) + fuzzy matcher cepat (`nucleo`) untuk *Quick Open* file, *Search in Project*, dan auto-sync saat terminal mengubah file.
- [ ] **Unified Theme Schema & Command Palette**:
  - Satu skema tema (JSON) untuk token Tree-sitter, UI gutter/selection, dan palet ANSI 16/256/truecolor terminal.
  - *Command Palette* & *Keymap Engine* di Rust untuk mendukung keyboard fisik maupun *quick actions* layar sentuh.
- [ ] **Terminal Maturity**:
  - *Search in scrollback*, seleksi teks & copy/paste di grid terminal, dukungan *OSC 8 hyperlinks*, serta *multi-tab / split pane* dengan *session persistence*.
- **Definition of Done:** Fitur LSP, structural editing, pencarian lintas proyek, tema terpadu, dan terminal multi-tab berjalan stabil dengan arsitektur Rust-first tanpa bottleneck di Kotlin.

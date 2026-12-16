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

Status yang sudah dibangun, di-merge ke `main` (`b5f830a`), dan lulus CI (`49624464902`):
- `rust-core/shared-abi`: Kontrak `NativeHandle`, `SuiteEventBus`, dan tipe C-ABI lintas crate.
- `rust-core/editor-core`:
  - **Zero-grammar core**: `EditorDocument` berbasis `ropey`, `SyntaxHighlighter` berbasis `tree-sitter` dinamis (`tree-sitter-json` hanya di `[dev-dependencies]`, dijaga oleh CI guard), multi-cursor, seleksi, undo/redo, code folding model, auto-indent, find/replace regex, current-line highlight, dan `Theme` JSON.
- `rust-core/render-core`: Shared GPU renderer (`ANativeWindow` + `wgpu` + `cosmic-text` glyph atlas), rendering editor & terminal, blinking cursor, line numbers (gutter), dan scroll clamping.
- `rust-core/terminal-core`: PTY manager (`openpty`/`forkpty`), VT100/ANSI parser, grid, scrollback buffer, dan OSC 8 / search / selection state di Rust.
- `rust-core/lsp-core` & `rust-core/workspace-core`: Fondasi LSP client JSON-RPC, workspace file watcher, crawler `.gitignore`-aware, dan fuzzy matcher (`nucleo`).
- `rust-core/suite-jni`: Entry point JNI terpadu (`libdevsuite.so`) untuk `EditorView` dan `TerminalView`.
- `language-packs/builder`: Tooling builder untuk `.so` *dynamic language packs* + `language.toml` + query `.scm`.
- `android-libs/` (`com.vinarky.devsuite.*`): `suite-core`, `editor-view` (`SurfaceView` + `InputConnection` + hardware keyboard shortcuts), `terminal-view` (`SurfaceView` + `InputConnection`), dan `sample-ide` sebagai *verification harness*.

**Gap & Masalah Aktif yang Harus Diselesaikan (Fokus Inti Editor & Terminal SDK):**
1. **Pewarnaan Sintaks Dinamis Belum Menyala di Perangkat**: Default AGP 8.x `extractNativeLibs="false"` membuat pengecekan file `.so` di `nativeLibraryDir` gagal menemukan language pack, dan query `.scm` yang tidak cocok dengan node grammar membuat `Query::new()` menolak seluruh query tanpa fallback.
2. **Potensi Glitch Lifecycle, IME, Orientasi, & Resize**:
   - `GpuSurfaceState::drop()` memanggil `ANativeWindow_release` sebelum `wgpu::Surface` di-drop.
   - `nativeResizeSurface` belum memanggil `ensure_cursor_visible()` saat IME muncul (`adjustResize`).
   - Kedipan hitam saat inisialisasi frame pertama `SurfaceView`, resize asinkron di kontainer yang bisa diubah ukurannya, serta hilangnya state saat rotasi layar tanpa retention (`ViewModel`/handle reattach).
3. **Performa & Fitur UX Native Sentuh yang Belum Lengkap**:
   - Belum ada *shaped-line cache* di `render-core` (masih re-shape tiap frame).
   - Belum ada 2 handle seleksi + Magnifier + `ActionMode` sentuh penuh di `EditorView` dan `TerminalView`, belum ada `OverScroller` inertial fling di `TerminalView`, visual soft-wrap nyata di `cosmic-text`, bracket matching highlight, tap gutter folding, dan bundled monospace font.
   - `sample-ide` tetap dibatasi sebagai *verification harness* saja (fitur level aplikasi seperti *symbol bar* bukan tanggung jawab SDK).

---

## 3. Target Struktur Workspace

```text
dev-suite-sdk/
├── docs/
│   └── ARCHITECTURE_PLAN.md      # Dokumen ini (Single Source of Truth)
├── language-packs/
│   └── builder/                  # Builder dynamic Tree-sitter .so packs + .scm queries
├── rust-core/
│   ├── shared-abi/               # Kontrak ringan: NativeHandle, EventBus, command/event enums, C-ABI types
│   ├── render-core/              # Shared GPU renderer (ANativeWindow + wgpu + cosmic-text glyph atlas + shaped-line cache)
│   ├── editor-core/              # EditorDocument (Rope + Zero-grammar Tree-sitter + Cursor/Selection + Viewport)
│   ├── terminal-core/            # PTY manager + VT100/ANSI parser + Grid + Scrollback
│   ├── lsp-core/                 # LSP JSON-RPC client (diagnostics, completion, hover, go-to-definition)
│   ├── workspace-core/           # File watcher, .gitignore crawler, fuzzy finder (nucleo)
│   └── suite-jni/                # Pintu masuk JNI terpadu (libdevsuite.so) untuk Surface, Input, & Event
└── android-libs/                 # Namespace: com.vinarky.devsuite.*
    ├── suite-core/               # Thin Kotlin native bridge & lifecycle contracts
    ├── editor-view/              # SurfaceView/TextureView + InputConnection (IME) + Touch & Handles
    ├── terminal-view/            # SurfaceView/TextureView + Terminal InputConnection + Touch Selection
    └── sample-ide/               # Verification harness minimal untuk menguji Editor + Terminal
```

> **Keputusan Packaging `.so` & Zero-Grammar (Tegas):**  
> Target final SDK adalah **satu shared library inti (`libdevsuite.so`)** melalui crate `suite-jni` dengan **`editor-core` nol grammar bawaan**. Seluruh grammar bahasa dikemas sebagai *dynamic language packs* terpisah (`.so` + `language.toml` + `.scm`) agar aplikasi konsumen (Editor LaTeX, Octave, Python, IDE umum, dll.) hanya menyertakan bahasa yang dibutuhkan tanpa membengkakkan ukuran `libdevsuite.so`.

---

## 4. Aturan Keselamatan & Performa (Engineering Guardrails)

1. **UTF-8 ↔ UTF-16 Boundary Safety**:
   - Android/IME bekerja dalam UTF-16 (`CharSequence`), sedangkan Rust bekerja dalam UTF-8 (`Rope`/`&str`).
   - Semua konversi offset dan *composing region* wajib memvalidasi *surrogate pair* di sisi Kotlin dan *char boundary* di sisi Rust. Jangan pernah melakukan slice byte tanpa validasi.
2. **`ANativeWindow` & Thread Lifecycle Safety**:
   - Ketika Android memanggil `surfaceDestroyed`, render thread Rust **wajib** berhenti mengakses `ANativeWindow` secara sinkron dan men-drop `wgpu::Surface` **sebelum** `ANativeWindow_release` dipanggil (`GpuSurfaceState::drop` harus memutus/drop `wgpu::Surface` lebih dulu).
   - **IME & Resize Cursor Safety**: `nativeResizeSurface` wajib memanggil `ensure_cursor_visible()` ketika editor/terminal sedang fokus agar kemunculan keyboard lunak (`adjustResize`) tidak menyembunyikan baris kursor di balik IME.
   - **Anti-Glitch Frame Awal & Resize**: Background awal surface sebelum frame `wgpu` pertama siap harus mengikuti warna tema aktif (tanpa kedipan hitam), dan view harus mendukung sinkronisasi resize / opsi `TextureView` untuk kontainer yang dapat diubah ukurannya atau dianimasikan.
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
- [x] Buat `EditorDocument` di `editor-core` yang menyatukan `TextBuffer` (`ropey`), `SyntaxHighlighter` (`tree-sitter`), posisi kursor, dan seleksi teks.
- [x] Sambungkan `EditorDocument` ke layer JNI (`undo`, `redo`, edit berbasis UTF-16/line-col).
- [x] Daftarkan `:sample-ide` di `android-libs/settings.gradle.kts` dan buat `MainActivity` minimal untuk menjalankan editor di emulator/perangkat.
- [x] Tambahkan target `x86_64-linux-android` di `.github/workflows/ci.yml` (di samping `arm64-v8a`) agar bisa diuji di emulator x86_64.
- [x] Tambahkan automated architecture guard step di CI untuk memastikan batas dependency `Cargo.toml` tidak dilanggar.
- **Definition of Done:** `sample-ide` ter-build menjadi APK, `TextBuffer` (`ropey`) + `undo`/`redo` + Tree-sitter berjalan melalui JNI tanpa error.

### Phase 5 — `render-core` (Opsi A: Full Rust GPU Rendering) & `EditorView` Interaktif
**Tujuan:** Menghilangkan rendering `Canvas` Kotlin dan menjadikan editor interaktif setara `sora-editor`.
- [x] Buat crate `rust-core/render-core`:
  - Integrasi `ANativeWindow` dari Android `Surface`.
  - Setup GPU pipeline (`wgpu`) + *text shaping & glyph atlas* (`cosmic-text`).
  - Dukungan DPI scaling, *scrolling* halus, kursor berkedip, highlight seleksi, sorotan baris aktif, dan *line numbers* (gutter).
- [x] Evolusikan/gabungkan `editor-jni` menjadi `suite-jni` (`libdevsuite.so`) agar `EditorDocument` + `render-core` berjalan dalam satu runtime native.
- [x] Refactor `editor-view` (`EditorView.kt`) dari `View.onDraw(Canvas)` menjadi `SurfaceView` tipis yang meneruskan `Surface`, `MotionEvent`, dan `InputConnection` (IME) ke Rust.
- [x] Hapus seluruh duplikasi `text: String` dan `highlights: List` di `EditorView.kt`, serta aktifkan CI guard anti-`onDraw` untuk `editor-view`.
- **Definition of Done:** Mengetik lewat Gboard (termasuk *composing text*, emoji, backspace, enter), scrolling cepat di file besar, dan GPU rendering berjalan lewat Rust. *(Catatan: optimasi cache dan polish UX sentuh dilanjutkan di Phase 9).*

### Phase 6 — Terminal Terintegrasi (`terminal-core` + `terminal-view`) & Komunikasi Native
**Tujuan:** Membangun terminal emulator berbasis PTY & VT100/ANSI yang berkomunikasi langsung dengan editor di Rust.
- [x] Implementasikan `rust-core/terminal-core`:
  - Manajemen PTY Linux/Android (`openpty` / `forkpty`, spawning `/system/bin/sh`).
  - Parser VT100/ANSI (`vte`) yang memelihara *terminal grid*, warna ANSI 16/256/truecolor, kursor terminal, dan *scrollback buffer*.
- [x] Hubungkan `terminal-core` ke `render-core` agar grid terminal dirender oleh GPU pipeline dan font atlas yang sama dengan editor.
- [x] Buat `android-libs/terminal-view` (`SurfaceView` + `InputConnection` + dukungan tombol `Ctrl`, `Alt`, `Esc`, `Tab`, panah).
- [x] Perluas `shared-abi` dengan `SuiteEventBus` untuk komunikasi langsung `editor-core` ↔ `terminal-core` (`RunCommand`, `SendSelection`, `SyncWorkingDir`, `OpenLocation`, `NotifyFileChanged`).
- [x] Integrasikan `TerminalView` dan `EditorView` di `sample-ide`.
- **Definition of Done:** Shell interaktif berjalan di `sample-ide`, output berwarna ter-render via GPU Rust, dan klik error di terminal bisa melompat ke baris terkait di editor.

### Phase 7 — Multi-Bahasa Dinamis, Optimasi, Pengujian End-to-End, & Rilis `.aar`
**Tujuan:** Menyiapkan SDK agar siap pakai di produksi dengan arsitektur *dynamic language packs* yang konsisten dan ringan.
- [x] Abstraksikan bahasa di `editor-core` (zero-grammar core) melalui `LanguageRegistry` dengan pemuatan dinamis *Tree-sitter language packs* (`.so` via `libloading`/`dlopen` + `language.toml` + `.scm`) serta *viewport byte-range query culling*. *(Perbaikan loading `dlopen` di Android AGP 8.x & validasi `.scm` dituntaskan di Phase 9 Batch 0).*
- [ ] Optimalkan *frame pacing*, *glyph cache eviction*, *shaped-line cache*, dan konsumsi baterai/memori di Android *(dilanjutkan di Phase 9 Batch 1)*.
- [x] Tambahkan unit test Kotlin/JVM dan *Android instrumentation test* di `sample-ide`.
- [x] Siapkan konfigurasi `maven-publish` dan build multi-ABI (`arm64-v8a`, `armeabi-v7a`, `x86_64`) untuk distribusi `.aar`.
- **Definition of Done:** Seluruh test Rust + Android lulus di CI, artefak `.aar` siap dipublikasikan.

### Phase 8 — Zed-Grade IDE Maturity (LSP, Structural Editing, Workspace, & Themes)
**Tujuan:** Mengangkat kapabilitas editor dan terminal dari level komponen SDK menjadi pengalaman IDE matang setara Zed di desktop—tetap 100% digerakkan oleh Rust.
- [x] **LSP Client di Rust (`lsp-core`)**: Fondasi JSON-RPC async client, diagnostics, autocomplete, hover info, dan go-to-definition di `editor-core` + `suite-jni`. *(Hook tooltip/klik UI di `EditorView` dituntaskan di Phase 9 Batch 3).*
- [x] **Tree-sitter Structural Editing & Multi-Cursor (`editor-core`)**: Code folding model, bracket matching model, auto-indent, multi-cursor, serta Find & Replace (`regex`). *(Visualisasi & interaksi sentuh dituntaskan di Phase 9 Batch 1 & 3).*
- [x] **Workspace Indexer, File Watcher, & Fuzzy Finder (`workspace-core`)**: File watcher, crawler `.gitignore`-aware, dan fuzzy matcher (`nucleo`).
- [x] **Unified Theme Schema & Keymap**: Skema tema JSON terpadu untuk token Tree-sitter, UI gutter/selection, dan palet ANSI terminal, serta keymap hardware keyboard.
- [x] **Terminal Maturity (`terminal-core`)**: Search in scrollback, state seleksi teks, dan parser OSC 8 hyperlinks di Rust. *(Interaksi sentuh, fling, & ActionMode di `TerminalView` dituntaskan di Phase 9 Batch 2).*

---

### Phase 9 — Stabilisasi, UX Native Android, & Optimasi SDK (Batch 0–3)
**Tujuan:** Menyelesaikan bug kritis di perangkat nyata (pewarnaan sintaks, lifecycle `Surface`/`ANativeWindow`, IME/resize/orientasi) dan mematangkan UX sentuh & performa `EditorView` serta `TerminalView` agar terasa 100% native di Android, tanpa menambahkan fitur level aplikasi (`sample-ide` hanya sebagai verification harness).

#### Batch 0 — Stabilisasi Segera (Bug Kritis)
- [ ] **Perbaiki Loading `.so` Language Pack di Android (`dlopen`)**: Panggil `dlopen("libtree_sitter_<lang>.so")` langsung (tanpa memblokir diri pada `File(nativeLibraryDir, ...).exists()` saat `extractNativeLibs="false"` pada AGP 8.x), atau pastikan resolusi path `.so` kompatibel baik untuk `extractNativeLibs="false"` maupun `"true"`.
- [ ] **Validasi Query `.scm` Language Packs di CI**: Tambahkan test/validator di `language-packs/builder` & CI untuk memverifikasi setiap `highlights.scm` terhadap grammar `.so`-nya sehingga `tree_sitter::Query::new()` tidak pernah gagal diam-diam akibat node yang tidak ada.
- [ ] **Perbaiki Urutan Drop `GpuSurfaceState` (`render-core`)**: Pastikan `wgpu::Surface` di-drop **lebih dulu** sebelum memanggil `ANativeWindow_release()` agar tidak terjadi *use-after-release* atau crash driver Vulkan/GLES saat rotasi layar / `surfaceDestroyed`.
- [ ] **Sinkronisasi Scroll Kursor saat Resize / IME Muncul (`suite-jni`)**: Panggil `ensure_cursor_visible()` di dalam `nativeResizeSurface` ketika editor atau terminal sedang aktif/fokus, sehingga keyboard lunak (`adjustResize`) tidak pernah menutupi baris kursor yang sedang diketik.

#### Batch 1 — UX Inti Editor, Anti-Glitch Resize, & Performa Visual
- [ ] **Shaped-Line Cache (`render-core`)**: Cache hasil *shaping* `cosmic-text` per baris (di-invalidate hanya saat isi baris, tema, atau lebar wrapping berubah) agar kedipan kursor dan scrolling mencapai 60/120 FPS dengan konsumsi baterai minimal.
- [ ] **Anti-Glitch Resize & Frame Pertama (`editor-view`, `terminal-view`, `render-core`)**:
  - Samakan warna latar awal `SurfaceView`/kontainer dengan warna background tema aktif agar tidak berkedip hitam sebelum frame `wgpu` pertama selesai.
  - Sinkronkan ukuran buffer & trigger render instan pada `surfaceChanged`, serta sediakan opsi mode `TextureView` bagi aplikasi host yang menaruh editor/terminal di dalam kontainer yang dapat diubah ukurannya secara dinamis (*split pane* / animasi resize).
- [ ] **Bracket Pair Highlighting (`editor-core` + `render-core`)**: Sorot pasangan kurung `()`, `{}`, `[]` yang cocok di dekat kursor secara real-time pada GPU renderer.
- [ ] **Code Folding Penuh & Tap Gutter (`editor-core` + `render-core` + `suite-jni` + `editor-view`)**:
  - Saring & sembunyikan baris-baris di dalam rentang `folded_lines` pada `build_render_frame`, lengkapi dengan pemetaan baris visual ↔ baris dokumen (untuk scroll, hit-testing tap, dan kursor) serta indikator lipatan (`...`) di ujung baris header.
  - Ketuk area gutter (`x < gutter_width`) pada baris yang memiliki fold region di `EditorView` untuk langsung memanggil `toggleFoldAtLine` (`v` ↔ `>`).
  - Tambahkan fallback deteksi fold berbasis indentasi / kurung `{}` jika grammar AST belum dimuat, serta API custom fold range (`addFoldRange` / `clearCustomFolds`) untuk aplikasi host.
- [ ] **Visual Soft-Wrap Nyata (`render-core`)**: Hubungkan flag `softWrap` ke *line wrapping* `cosmic-text` serta pemetaan koordinat layar ↔ baris/kolom (hit-testing & posisi kursor) agar teks terbungkus rapi di layar sempit.
- [ ] **Selection Handles & Android Magnifier (`editor-view`)**: Tambahkan 2 handle seleksi yang dapat diseret menggunakan koordinat presisi dari `nativeGetSelectionCoords()`, disertai kaca pembesar native Android (`Magnifier`) saat jari menggeser handle/kursor.
- [ ] **Polish Native `EditorView`**: Tambahkan *haptic feedback* saat long-press memilih kata dan set `IMPORTANT_FOR_AUTOFILL_NO` agar popup autofill Android tidak mengganggu pengetikan kode.

#### Batch 2 — UX Sentuh Terminal & Konsistensi Font
- [ ] **Terminal Touch Selection & Floating `ActionMode` (`terminal-view`)**: Long-press/drag untuk memilih teks di grid terminal dan tampilkan menu native Android (`Copy` / `Paste`) berbasis `extract_text` dan `ClipboardManager`.
- [ ] **Inertial Fling Scroll (`terminal-view`)**: Tambahkan `OverScroller` di `TerminalView` agar gulir *scrollback buffer* terasa halus dan memiliki inersia alami layaknya `RecyclerView`/editor.
- [ ] **Scrollbar Terminal & Tap Hyperlink OSC 8 (`terminal-view` + `render-core`)**: Render indikator scrollbar saat scrollback aktif dan teruskan tap pada hyperlink OSC 8 ke callback Kotlin (`onHyperlinkClick`).
- [ ] **Bundled Monospace Font (`render-core` + `suite-core`)**: Sertakan font monospace standar (mis. JetBrains Mono) dan muat lewat `AssetManager` ke `cosmic-text` `FontSystem` agar rendering box-drawing, glyph kode, dan metrik kolom identik di seluruh perangkat Android.
- [ ] **Polish Native `TerminalView`**: Tambahkan *haptic feedback* pada seleksi/aksi sentuh dan set `IMPORTANT_FOR_AUTOFILL_NO`.

#### Batch 3 — Polish Lanjutan & Ketahanan Lifecycle
- [ ] **Sticky Scroll Header (`editor-core` + `render-core`)**: Tampilkan baris deklarasi blok/fungsi yang sedang membungkus viewport di bagian atas layar secara *pinned*.
- [ ] **Non-Printable Characters Toggle (`editor-core` + `render-core`)**: Opsi untuk menampilkan simbol whitespace (`·` untuk spasi, `→` untuk tab, `↵` untuk newline).
- [ ] **LSP Diagnostics Tooltip & Go-to-Definition Hook (`editor-view` + `lsp-core`)**: Tap/hover pada garis bawah diagnostik menampilkan popup pesan error/warning, dan gestur khusus memicu callback *go-to-definition*.
- [ ] **Dirty Flag & Ketahanan Lifecycle Rotasi (`suite-core`, `editor-view`, `terminal-view`)**: Ekspos `isModified` (`dirty flag`) untuk aplikasi host, dan pastikan handle `EditorDocument` maupun sesi PTY `TerminalSession` dapat di-*retain* (mis. via `ViewModel`) dan di-*reattach* mulus ke `Surface` baru tanpa hilang state saat rotasi layar atau perubahan konfigurasi.
- [ ] **System Light/Dark Theme Hook (`suite-core`)**: Helper sinkronisasi otomatis dengan `UI_MODE_NIGHT_MASK` sistem Android.

- **Definition of Done Phase 9:** Syntax highlighting dinamis menyala untuk semua language pack terpasang, zero crash saat rotasi/`surfaceDestroyed`, kursor selalu terlihat saat IME muncul, zero kedipan hitam pada resize/startup, dan interaksi sentuh (`EditorView` & `TerminalView`) terasa mulus serta responsif setara komponen native Android di perangkat asli.

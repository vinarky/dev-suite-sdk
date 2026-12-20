use core::ffi::c_void;
mod pdf_jni;
use editor_core::{DiagnosticSpan, EditorDocument, EditorManager, LanguageSpec, SuiteTheme};
use std::path::{Path, PathBuf};
use jni::objects::{JByteArray, JObject, JString};
use jni::sys::{jboolean, jfloat, jfloatArray, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use render_core::{hit_test_wrapped_line_byte_col, measure_wrapped_row_count, RenderEngine};
use shared_abi::{SuiteEvent, SuiteEventBus};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;
use std::sync::{Arc, Mutex};
use terminal_core::{emit_location_if_detected, PtySession};

const JNI_VERSION_1_6: i32 = 0x0001_0006;

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn JNI_OnLoad(_vm: *mut c_void, _reserved: *mut c_void) -> i32 {
    JNI_VERSION_1_6
}

struct EditorSession {
    manager: EditorManager,
    renderer: RenderEngine,
    scroll_x: f32,
    scroll_y: f32,
    viewport_width: f32,
    viewport_height: f32,
    density: f32,
    font_scale: f32,
    bottom_padding_px: f32,
    is_focused: bool,
    wrap_prefix_rows: Vec<usize>,
    wrap_cache_key: (u64, u32, u32),
}

impl EditorSession {
    fn new() -> Option<Self> {
        let mut manager = EditorManager::new();
        manager.create_document("", "plaintext").ok()?;
        Some(Self {
            manager,
            renderer: RenderEngine::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 1080.0,
            viewport_height: 1920.0,
            density: 2.0,
            font_scale: 1.0,
            bottom_padding_px: 0.0,
            is_focused: false,
            wrap_prefix_rows: Vec::new(),
            wrap_cache_key: (0, 0, 0),
        })
    }

    fn doc(&self) -> &EditorDocument {
        self.manager
            .active_document()
            .expect("EditorSession always has an active document")
    }

    fn doc_mut(&mut self) -> &mut EditorDocument {
        self.manager
            .active_document_mut()
            .expect("EditorSession always has an active document")
    }

    fn effective_density(&self) -> f32 {
        (self.density * self.font_scale).max(1.0)
    }

    fn estimate_wrapped_rows_for_chars(chars: usize, font_size: f32, wrap_width: f32) -> usize {
        if chars == 0 || wrap_width <= font_size {
            return 1;
        }
        let approx_char_w = (font_size * 0.6).max(1.0);
        let max_cols = (wrap_width / approx_char_w).floor().max(1.0) as usize;
        ((chars + max_cols - 1) / max_cols).max(1)
    }

    fn estimate_wrapped_rows(text: &str, font_size: f32, wrap_width: f32) -> usize {
        Self::estimate_wrapped_rows_for_chars(text.chars().count(), font_size, wrap_width)
    }

    fn ensure_wrap_prefix(&mut self) -> (f32, f32) {
        let eff = self.effective_density();
        let font_size = 14.0 * eff;
        let line_height = font_size * 1.45;
        let doc_lines = self.doc().line_count().max(1);
        let digits = doc_lines.to_string().len().max(2) as f32;
        let gutter_width = (digits + 2.5) * (font_size * 0.62);
        let wrap_width = (self.viewport_width - gutter_width - font_size).max(font_size * 4.0);
        let key = (
            self.doc().doc_revision(),
            wrap_width.to_bits(),
            font_size.to_bits(),
        );
        if self.wrap_cache_key != key || self.wrap_prefix_rows.is_empty() {
            let visible = self.doc().visible_line_indices();
            let mut prefix = Vec::with_capacity(visible.len() + 1);
            prefix.push(0);
            let mut acc = 0usize;
            for doc_line in visible {
                let chars = self.doc().line_char_len(doc_line);
                let rows = Self::estimate_wrapped_rows_for_chars(chars, font_size, wrap_width);
                acc += rows.max(1);
                prefix.push(acc);
            }
            self.wrap_prefix_rows = prefix;
            self.wrap_cache_key = key;
        }
        (font_size, line_height)
    }

    fn max_scroll_y(&mut self) -> f32 {
        let eff = self.effective_density();
        let font_size = 14.0 * eff;
        let line_height = font_size * 1.45;
        let content_h = if self.doc().soft_wrap() {
            self.ensure_wrap_prefix();
            let total_rows = self.wrap_prefix_rows.last().copied().unwrap_or(1).max(1);
            (total_rows as f32) * line_height
        } else {
            let visible_lines = self.doc().visible_line_count().max(1);
            (visible_lines as f32) * line_height
        };
        (content_h + self.bottom_padding_px - self.viewport_height).max(0.0)
    }

    fn render_now(&mut self) {
        let max_scroll_y = self.max_scroll_y();
        let window_override = if self.doc().soft_wrap() {
            let (_, line_height) = self.ensure_wrap_prefix();
            let clamped_y = self.scroll_y.clamp(0.0, max_scroll_y);
            let n = self.wrap_prefix_rows.len().saturating_sub(1).max(1);
            let target_row = (clamped_y / line_height).floor().max(0.0) as usize;
            let first_idx = self
                .wrap_prefix_rows
                .partition_point(|&r| r <= target_row)
                .saturating_sub(1)
                .min(n - 1);
            let end_row =
                (((clamped_y + self.viewport_height) / line_height).ceil().max(1.0) as usize) + 2;
            let last_idx = self
                .wrap_prefix_rows
                .partition_point(|&r| r < end_row)
                .saturating_add(1)
                .min(n);
            let y_offset = (self.wrap_prefix_rows[first_idx] as f32) * line_height - clamped_y;
            Some((first_idx, last_idx, y_offset))
        } else {
            None
        };
        let frame = self.doc().build_render_frame_window(
            self.scroll_x,
            self.scroll_y,
            self.viewport_height,
            self.effective_density(),
            window_override,
            Some(max_scroll_y),
        );
        self.renderer.submit_frame(frame);
    }

    fn ensure_cursor_visible(&mut self) {
        let eff = self.effective_density();
        let font_size = 14.0 * eff;
        let line_height = font_size * 1.45;
        let (cursor_line, cursor_byte_in_line) = self.doc().cursor_line_col();
        let soft_wrap = self.doc().soft_wrap();
        let line_text = self.doc().line_text_at(cursor_line);
        let cursor_byte = cursor_byte_in_line.min(line_text.len());
        let mut cursor_char_byte = cursor_byte;
        while cursor_char_byte > 0 && !line_text.is_char_boundary(cursor_char_byte) {
            cursor_char_byte -= 1;
        }

        let doc_lines = self.doc().line_count().max(1);
        let digits = doc_lines.to_string().len().max(2) as f32;
        let gutter_width = (digits + 2.5) * (font_size * 0.62);

        let visual_row = if soft_wrap {
            self.ensure_wrap_prefix();
            let visible = self.doc().visible_line_indices();
            let base_row = match visible.binary_search(&cursor_line) {
                Ok(idx) => self.wrap_prefix_rows.get(idx).copied().unwrap_or(idx),
                Err(idx) => self.wrap_prefix_rows.get(idx).copied().unwrap_or(idx),
            };
            let wrap_width = (self.viewport_width - gutter_width - font_size).max(font_size * 4.0);
            let prefix_text = &line_text[..cursor_char_byte];
            let wrapped_sub = if prefix_text.is_empty() {
                0
            } else {
                Self::estimate_wrapped_rows(prefix_text, font_size, wrap_width)
                    .saturating_sub(1)
            };
            base_row + wrapped_sub
        } else {
            let text_viewport_w = (self.viewport_width - gutter_width - font_size).max(font_size * 2.0);
            let approx_col_chars = line_text[..cursor_char_byte].chars().count() as f32;
            let cursor_x = approx_col_chars * (font_size * 0.6);
            let margin = font_size * 1.5;
            if cursor_x < self.scroll_x + margin {
                self.scroll_x = (cursor_x - margin).max(0.0);
            } else if cursor_x > self.scroll_x + text_viewport_w - margin {
                self.scroll_x = (cursor_x - text_viewport_w + margin).max(0.0);
            }
            self.doc().doc_line_to_visual_row(cursor_line)
        };

        let cursor_top = (visual_row as f32) * line_height;
        let cursor_bottom = cursor_top + line_height;
        if cursor_top < self.scroll_y {
            self.scroll_y = cursor_top;
        } else if cursor_bottom > self.scroll_y + self.viewport_height {
            self.scroll_y = (cursor_bottom - self.viewport_height).max(0.0);
        }
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let eff = self.effective_density();
        let font_size = 14.0 * eff;
        let doc_lines = self.doc().line_count().max(1);
        let digits = doc_lines.to_string().len().max(2) as f32;
        let gutter_width = (digits + 2.5) * (font_size * 0.62);
        let text_viewport_w = (self.viewport_width - gutter_width - font_size).max(0.0);
        let max_line_w = (self.doc().max_line_chars() as f32) * (font_size * 0.62);
        let max_scroll_x = if self.doc().soft_wrap() {
            0.0
        } else {
            (max_line_w - text_viewport_w).max(0.0)
        };
        let max_scroll_y = self.max_scroll_y();
        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll_x);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll_y);
    }
}

type SessionHandle = Arc<Mutex<EditorSession>>;

fn session_handle(pointer: jlong) -> Option<SessionHandle> {
    if pointer == 0 {
        return None;
    }
    let pointer = pointer as *const Mutex<EditorSession>;
    unsafe {
        Arc::increment_strong_count(pointer);
        Some(Arc::from_raw(pointer))
    }
}

fn with_session<R>(
    pointer: jlong,
    operation: impl FnOnce(&mut EditorSession) -> R,
) -> Option<R> {
    let session = session_handle(pointer)?;
    let mut guard = session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(operation(&mut guard))
}

fn java_string(env: &JNIEnv<'_>, value: &JString<'_>) -> Option<String> {
    if value.as_raw().is_null() {
        return None;
    }
    unsafe {
        let functions = *env.get_raw();
        let functions = functions.as_ref()?;
        let length = (functions.GetStringLength?)(env.get_raw(), value.as_raw());
        let length = usize::try_from(length).ok()?;
        if length == 0 {
            return Some(String::new());
        }
        let release = functions.ReleaseStringChars?;
        let chars =
            (functions.GetStringChars?)(env.get_raw(), value.as_raw(), std::ptr::null_mut());
        if chars.is_null() {
            return None;
        }
        let decoded = String::from_utf16(slice::from_raw_parts(chars, length)).ok();
        release(env.get_raw(), value.as_raw(), chars);
        decoded
    }
}

fn new_jstring(env: &JNIEnv<'_>, value: &str) -> jstring {
    env.new_string(value)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCreate(
    _env: JNIEnv,
    _this: JObject,
) -> jlong {
    catch_unwind(|| {
        EditorSession::new()
            .map(|s| Arc::into_raw(Arc::new(Mutex::new(s))) as jlong)
            .unwrap_or(0)
    })
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeDestroy(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if pointer != 0 {
            unsafe {
                drop(Arc::from_raw(pointer as *const Mutex<EditorSession>));
            }
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeAttachSurface(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    surface: JObject,
    width: jint,
    height: jint,
    density: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(target_os = "android")]
        let window_ptr = unsafe {
            let raw = ndk_sys::ANativeWindow_fromSurface(
                env.get_raw().cast(),
                surface.as_raw().cast(),
            );
            render_core::AndroidWindowPtr::from_raw(raw.cast())
        };
        #[cfg(not(target_os = "android"))]
        let window_ptr: Option<render_core::AndroidWindowPtr> = {
            let _ = (&env, &surface);
            None
        };

        with_session(pointer, |session| {
            session.viewport_width = (width.max(1)) as f32;
            session.viewport_height = (height.max(1)) as f32;
            session.density = density.max(1.0);
            session.clamp_scroll();
            if let Some(window) = window_ptr {
                session
                    .renderer
                    .attach_android_window(window, width.max(1) as u32, height.max(1) as u32);
            }
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeResizeSurface(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    width: jint,
    height: jint,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let w = width.max(1);
            let h = height.max(1);
            session.viewport_width = w as f32;
            session.viewport_height = h as f32;
            if session.is_focused {
                session.ensure_cursor_visible();
            } else {
                session.clamp_scroll();
            }
            session.renderer.resize(w as u32, h as u32);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeDetachSurface(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(session) = session_handle(pointer) {
            let guard = session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.renderer.detach_surface_sync();
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCreateTab(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    text: JString,
    language_name: JString,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let text = java_string(&env, &text).unwrap_or_default();
        let lang = java_string(&env, &language_name).unwrap_or_else(|| "plaintext".to_owned());
        with_session(pointer, |session| {
            let id = session.manager.create_document(&text, &lang).unwrap_or(0);
            session.scroll_x = 0.0;
            session.scroll_y = 0.0;
            session.render_now();
            jint::try_from(id).unwrap_or(0)
        })
        .unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSwitchTab(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    tab_id: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(id) = usize::try_from(tab_id) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.manager.switch_document(id);
            if ok {
                session.scroll_x = 0.0;
                session.scroll_y = 0.0;
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCloseTab(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    tab_id: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(id) = usize::try_from(tab_id) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            if session.manager.document_count() <= 1 {
                return false;
            }
            let ok = session.manager.close_document(id);
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetFontScale(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    scale: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.font_scale = scale.clamp(0.6, 2.5);
            session.clamp_scroll();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetSoftWrap(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    enabled: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.doc_mut().set_soft_wrap(enabled == JNI_TRUE);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeToggleFoldAtLine(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    line: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(line_idx) = usize::try_from(line) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().toggle_fold(line_idx);
            if ok {
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetSelectionCoords(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jfloatArray {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let coords = with_session(pointer, |session| session.renderer.selection_coords())?;
        let values = [
            if coords.active { 1.0 } else { 0.0 },
            coords.start_x,
            coords.start_y,
            coords.end_x,
            coords.end_y,
        ];
        let array = env.new_float_array(5).ok()?;
        env.set_float_array_region(&array, 0, &values).ok()?;
        Some(array.into_raw())
    }))
    .ok()
    .flatten();
    result.unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetCursorScreenRect(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jfloatArray {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let coords = with_session(pointer, |session| session.renderer.selection_coords())?;
        let values = [
            if coords.caret_valid { 1.0 } else { 0.0 },
            coords.caret_x,
            coords.caret_y,
            coords.caret_h,
        ];
        let array = env.new_float_array(4).ok()?;
        env.set_float_array_region(&array, 0, &values).ok()?;
        Some(array.into_raw())
    }))
    .ok()
    .flatten();
    result.unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetCompletions(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    prefix: JString,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let prefix = java_string(&env, &prefix).unwrap_or_default();
        let joined = with_session(pointer, |session| {
            session.doc().completion_candidates(&prefix, 12).join("\n")
        })
        .unwrap_or_default();
        new_jstring(&env, &joined)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetDiagnostic(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    line: jint,
    start_col: jint,
    end_col: jint,
    is_error: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let diag = DiagnosticSpan {
                line: line.max(0) as usize,
                start_col_byte: start_col.max(0) as usize,
                end_col_byte: end_col.max(0) as usize,
                is_error: is_error == JNI_TRUE,
            };
            session.doc_mut().set_diagnostics(vec![diag]);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeClearDiagnostics(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.doc_mut().set_diagnostics(Vec::new());
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_WorkspaceNativeHandle_nativeFuzzyFindFiles(
    env: JNIEnv,
    _this: JObject,
    root_dir: JString,
    query: JString,
    limit: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(root) = java_string(&env, &root_dir) else {
            return std::ptr::null_mut();
        };
        let query = java_string(&env, &query).unwrap_or_default();
        let matches = workspace_core::fuzzy_find_files(
            Path::new(&root),
            &query,
            limit.clamp(1, 200) as usize,
        );
        let joined: Vec<String> = matches
            .into_iter()
            .map(|m| m.path.to_string_lossy().into_owned())
            .collect();
        new_jstring(&env, &joined.join("\n"))
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_WorkspaceNativeHandle_nativeSearchInProject(
    env: JNIEnv,
    _this: JObject,
    root_dir: JString,
    query: JString,
    limit: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(root) = java_string(&env, &root_dir) else {
            return std::ptr::null_mut();
        };
        let query = java_string(&env, &query).unwrap_or_default();
        let hits = workspace_core::search_in_project(
            Path::new(&root),
            &query,
            limit.clamp(1, 200) as usize,
        );
        let joined: Vec<String> = hits
            .into_iter()
            .map(|h| format!("{}:{}:{}", h.path.display(), h.line_number, h.line_text.trim()))
            .collect();
        new_jstring(&env, &joined.join("\n"))
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetFocused(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    focused: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let is_focused = focused == JNI_TRUE;
            session.is_focused = is_focused;
            session.renderer.set_focused(is_focused);
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetTheme(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    theme_name: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(theme_name) = java_string(&env, &theme_name) else {
            return JNI_FALSE;
        };
        let theme = match theme_name.trim().to_lowercase().as_str() {
            "nord" => SuiteTheme::nord(),
            "one_light" | "light" => SuiteTheme::one_light(),
            _ => SuiteTheme::one_dark(),
        };
        with_session(pointer, |session| {
            session.doc_mut().set_theme(theme);
            session.render_now();
            true
        })
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetThemeJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    json: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(json) = java_string(&env, &json) else {
            return JNI_FALSE;
        };
        let Some(theme) = SuiteTheme::from_json_str(&json) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            session.doc_mut().set_theme(theme);
            session.render_now();
            true
        })
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCommitText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    text: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = java_string(&env, &text) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let to_insert = if text == "\n" {
                let indent = session.doc_mut().auto_indent_for_newline();
                if indent.is_empty() {
                    text
                } else {
                    format!("\n{indent}")
                }
            } else {
                text
            };
            let ok = session.doc_mut().insert_or_replace_selection(&to_insert).is_ok();
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeReplaceAll(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    pattern: JString,
    replacement: JString,
    use_regex: jboolean,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pattern) = java_string(&env, &pattern) else {
            return 0;
        };
        let Some(replacement) = java_string(&env, &replacement) else {
            return 0;
        };
        with_session(pointer, |session| {
            let count = session
                .doc_mut()
                .replace_all(&pattern, &replacement, use_regex == JNI_TRUE)
                .unwrap_or(0);
            if count > 0 {
                session.clamp_scroll();
                session.render_now();
            }
            jint::try_from(count).unwrap_or(0)
        })
        .unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetLanguage(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    language_name: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(language_name) = java_string(&env, &language_name) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().set_language(&language_name).is_ok();
            if ok {
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeLoadLanguagePackDir(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    pack_dir: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pack_dir) = java_string(&env, &pack_dir) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().load_language_pack_dir(Path::new(&pack_dir)).is_ok();
            if ok {
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeLoadDynamicLanguage(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    name: JString,
    library_path: JString,
    symbol_name: JString,
    highlights_scm: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(name) = java_string(&env, &name) else {
            return JNI_FALSE;
        };
        let Some(library_path) = java_string(&env, &library_path) else {
            return JNI_FALSE;
        };
        let Some(symbol_name) = java_string(&env, &symbol_name) else {
            return JNI_FALSE;
        };
        let Some(highlights_scm) = java_string(&env, &highlights_scm) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session
                .doc_mut()
                .load_dynamic_language(LanguageSpec {
                    name,
                    so_path: PathBuf::from(library_path),
                    symbol_name,
                    highlights_scm,
                })
                .is_ok();
            if ok {
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    text: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = java_string(&env, &text) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().set_text(&text).is_ok();
            if ok {
                session.scroll_x = 0.0;
                session.scroll_y = 0.0;
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeReplaceUtf16(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    start_utf16: jint,
    end_utf16: jint,
    replacement: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let (Ok(start), Ok(end)) = (usize::try_from(start_utf16), usize::try_from(end_utf16))
        else {
            return JNI_FALSE;
        };
        let Some(replacement) = java_string(&env, &replacement) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().replace_utf16(start, end, &replacement).is_ok();
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeDeleteSurroundingUtf16(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    before_utf16: jint,
    after_utf16: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let (Ok(before), Ok(after)) = (usize::try_from(before_utf16), usize::try_from(after_utf16))
        else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session
                .doc_mut()
                .delete_surrounding_utf16(before, after)
                .unwrap_or(false);
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCanUndo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| session.doc().can_undo())
            .filter(|v| *v)
            .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCanRedo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| session.doc().can_redo())
            .filter(|v| *v)
            .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeUndo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let changed = session.doc_mut().undo().unwrap_or(false);
            if changed {
                session.ensure_cursor_visible();
                session.render_now();
            }
            changed
        })
        .filter(|changed| *changed)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeRedo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let changed = session.doc_mut().redo().unwrap_or(false);
            if changed {
                session.ensure_cursor_visible();
                session.render_now();
            }
            changed
        })
        .filter(|changed| *changed)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetCursorUtf16(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            jint::try_from(session.doc_mut().cursor_utf16()).unwrap_or(0)
        })
        .unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetSelectionUtf16(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    anchor_utf16: jint,
    cursor_utf16: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let (Ok(anchor), Ok(cursor)) = (usize::try_from(anchor_utf16), usize::try_from(cursor_utf16))
        else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().set_selection_utf16(anchor, cursor).is_ok();
            if ok {
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetTextBeforeCursor(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    max_chars: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let max_chars = usize::try_from(max_chars).unwrap_or(0).min(1024);
        let Some(slice) = with_session(pointer, |session| {
            session.doc_mut().slice_around_cursor_utf16(max_chars, 0).0
        }) else {
            return std::ptr::null_mut();
        };
        new_jstring(&env, &slice)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetTextAfterCursor(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    max_chars: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let max_chars = usize::try_from(max_chars).unwrap_or(0).min(1024);
        let Some(slice) = with_session(pointer, |session| {
            session.doc_mut().slice_around_cursor_utf16(0, max_chars).1
        }) else {
            return std::ptr::null_mut();
        };
        new_jstring(&env, &slice)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = with_session(pointer, |session| session.doc_mut().text()) else {
            return std::ptr::null_mut();
        };
        new_jstring(&env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeFindNext(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    pattern: JString,
    use_regex: jboolean,
    forward: jboolean,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pattern) = java_string(&env, &pattern) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session
                .doc_mut()
                .find_next_and_select(&pattern, use_regex == JNI_TRUE, forward == JNI_TRUE)
                .unwrap_or(false);
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCountMatches(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    pattern: JString,
    use_regex: jboolean,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pattern) = java_string(&env, &pattern) else {
            return 0;
        };
        with_session(pointer, |session| {
            session
                .doc()
                .find_all(&pattern, use_regex == JNI_TRUE)
                .map(|m| m.len().min(i32::MAX as usize) as jint)
                .unwrap_or(0)
        })
        .unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetSearchQuery(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    pattern: JString,
    use_regex: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(pattern) = java_string(&env, &pattern) else {
            return;
        };
        with_session(pointer, |session| {
            session
                .doc_mut()
                .set_search_query(&pattern, use_regex == JNI_TRUE);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeClearSearch(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.doc_mut().clear_search_query();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetSearchStatus(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jni::sys::jintArray {
    catch_unwind(AssertUnwindSafe(|| {
        let Some((current, total)) = with_session(pointer, |session| session.doc().search_status())
        else {
            return std::ptr::null_mut();
        };
        let Ok(arr) = env.new_int_array(2) else {
            return std::ptr::null_mut();
        };
        if env
            .set_int_array_region(&arr, 0, &[current as jint, total as jint])
            .is_err()
        {
            return std::ptr::null_mut();
        }
        arr.into_raw()
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeReplaceCurrentMatch(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    replacement: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(replacement) = java_string(&env, &replacement) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session
                .doc_mut()
                .replace_current_match(&replacement)
                .unwrap_or(false);
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetScrollY(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jfloat {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| session.scroll_y).unwrap_or(0.0)
    }))
    .unwrap_or(0.0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetScrollY(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.scroll_y = y.max(0.0);
            session.clamp_scroll();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetBottomPaddingPx(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    bottom_px: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.bottom_padding_px = bottom_px.max(0.0);
            session.clamp_scroll();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetSelectedText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = with_session(pointer, |session| session.doc_mut().selected_text()) else {
            return std::ptr::null_mut();
        };
        new_jstring(&env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeScrollBy(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    dx: jfloat,
    dy: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.scroll_x += dx;
            session.scroll_y += dy;
            session.clamp_scroll();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeLoadFontBytes(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    bytes: JByteArray,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(font_bytes) = env.convert_byte_array(&bytes) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            session.renderer.load_font_bytes(font_bytes);
            session.render_now();
            true
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGoToLine(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    line: jint,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        if line < 0 {
            return JNI_FALSE;
        }
        with_session(pointer, |session| {
            session.doc_mut().go_to_line(line as usize);
            session.ensure_cursor_visible();
            session.render_now();
            true
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetCursorLineCol(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jni::sys::jintArray {
    catch_unwind(AssertUnwindSafe(|| {
        let Some((line, col)) = with_session(pointer, |session| session.doc_mut().cursor_line_col())
        else {
            return std::ptr::null_mut();
        };
        let Ok(arr) = env.new_int_array(2) else {
            return std::ptr::null_mut();
        };
        if env
            .set_int_array_region(&arr, 0, &[line as jint, col as jint])
            .is_err()
        {
            return std::ptr::null_mut();
        }
        arr.into_raw()
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeToggleLineComment(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    prefix: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(prefix) = java_string(&env, &prefix) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().toggle_line_comment(&prefix).is_ok();
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeInsertPairedOrWrap(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    open: JString,
    close: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(open) = java_string(&env, &open) else {
            return JNI_FALSE;
        };
        let Some(close) = java_string(&env, &close) else {
            return JNI_FALSE;
        };
        with_session(pointer, |session| {
            let ok = session.doc_mut().insert_paired_or_wrap(&open, &close).is_ok();
            if ok {
                session.ensure_cursor_visible();
                session.render_now();
            }
            ok
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetOutlineJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(items) = with_session(pointer, |session| session.doc_mut().extract_outline())
        else {
            return std::ptr::null_mut();
        };
        let mut json = String::from("[");
        for (i, (level, title, line)) in items.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            use std::fmt::Write;
            let _ = write!(
                json,
                "{{\"level\":{},\"title\":{},\"line\":{}}}",
                level,
                escape_json_str(title),
                line
            );
        }
        json.push(']');
        new_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetLabelsJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(labels) = with_session(pointer, |session| session.doc_mut().extract_labels())
        else {
            return std::ptr::null_mut();
        };
        let mut json = String::from("[");
        for (i, label) in labels.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            json.push_str(&escape_json_str(label));
        }
        json.push(']');
        new_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

fn screen_coords_to_line_byte_col(session: &EditorSession, x: f32, y: f32) -> (usize, usize) {
    if let Some(pos) = session.renderer.hit_test(x, y) {
        return pos;
    }
    let eff = session.effective_density();
    let font_size = 14.0 * eff;
    let line_height = font_size * 1.45;
    let frame = session.doc().build_render_frame(
        session.scroll_x,
        session.scroll_y,
        session.viewport_height,
        eff,
    );
    let text_origin_x = frame.gutter_width + (font_size * 0.5);
    let visual_row = (((y + session.scroll_y).max(0.0)) / line_height).floor() as usize;
    let target_line = session.doc().visual_row_to_doc_line(visual_row);
    let effective_scroll_x = if frame.soft_wrap { 0.0 } else { session.scroll_x };
    let rel_x = (x + effective_scroll_x - text_origin_x).max(0.0);
    let line_text = frame
        .lines
        .iter()
        .find(|l| l.line_number == target_line + 1)
        .map(|l| l.text.as_str())
        .unwrap_or("");
    let byte_col = hit_test_wrapped_line_byte_col(line_text, font_size, line_height, None, 0, rel_x);
    (target_line, byte_col)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeTapAt(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    x: jfloat,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let (target_line, approx_col) = screen_coords_to_line_byte_col(session, x, y);
            let _ = session
                .doc_mut()
                .move_cursor_to_line_byte_col(target_line, approx_col);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeMoveCursor(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    direction: jint,
    extend_selection: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let extend = extend_selection == JNI_TRUE;
        with_session(pointer, |session| {
            match direction {
                0 => session.doc_mut().move_cursor_horizontal(-1, extend),
                1 => session.doc_mut().move_cursor_horizontal(1, extend),
                2 | 3 => {
                    let delta = if direction == 2 { -1 } else { 1 };
                    if session.doc().soft_wrap() {
                        let eff = session.effective_density();
                        let font_size = 14.0 * eff;
                        let doc_lines = session.doc().line_count().max(1);
                        let digits = doc_lines.to_string().len().max(2) as f32;
                        let gutter_width = (digits + 2.5) * (font_size * 0.62);
                        let wrap_width = (session.viewport_width - gutter_width - font_size)
                            .max(font_size * 4.0);
                        let approx_char_w = (font_size * 0.6).max(1.0);
                        let max_cols = (wrap_width / approx_char_w).floor().max(1.0) as usize;

                        let (cur_line, cur_byte_col) = session.doc().cursor_line_col();
                        let cur_text = session.doc().line_text_at(cur_line);
                        let mut safe_byte = cur_byte_col.min(cur_text.len());
                        while safe_byte > 0 && !cur_text.is_char_boundary(safe_byte) {
                            safe_byte -= 1;
                        }
                        let cur_chars = cur_text.chars().count();
                        let col_chars = cur_text[..safe_byte].chars().count();
                        let sub_row = col_chars / max_cols;
                        let sub_col = col_chars % max_cols;

                        let char_to_byte = |s: &str, ch_idx: usize| -> usize {
                            s.char_indices()
                                .nth(ch_idx)
                                .map(|(b, _)| b)
                                .unwrap_or(s.len())
                        };

                        if delta > 0 {
                            let next_start = (sub_row + 1) * max_cols;
                            if next_start < cur_chars || (next_start == cur_chars && cur_chars > 0 && col_chars < cur_chars) {
                                let target_char = (next_start + sub_col).min(cur_chars);
                                let target_byte = char_to_byte(&cur_text, target_char);
                                let _ = session.doc_mut().move_cursor_to_line_byte_col_extend(cur_line, target_byte, extend);
                            } else if cur_line + 1 < doc_lines {
                                let next_line = cur_line + 1;
                                let next_text = session.doc().line_text_at(next_line);
                                let next_chars = next_text.chars().count();
                                let target_byte = char_to_byte(&next_text, sub_col.min(next_chars));
                                let _ = session.doc_mut().move_cursor_to_line_byte_col_extend(next_line, target_byte, extend);
                            }
                        } else if sub_row > 0 {
                            let target_char = (sub_row - 1) * max_cols + sub_col;
                            let target_byte = char_to_byte(&cur_text, target_char.min(cur_chars));
                            let _ = session.doc_mut().move_cursor_to_line_byte_col_extend(cur_line, target_byte, extend);
                        } else if cur_line > 0 {
                            let prev_line = cur_line - 1;
                            let prev_text = session.doc().line_text_at(prev_line);
                            let prev_chars = prev_text.chars().count();
                            let prev_last_row = prev_chars.saturating_sub(1) / max_cols;
                            let target_char = (prev_last_row * max_cols + sub_col).min(prev_chars);
                            let target_byte = char_to_byte(&prev_text, target_char);
                            let _ = session.doc_mut().move_cursor_to_line_byte_col_extend(prev_line, target_byte, extend);
                        }
                    } else {
                        session.doc_mut().move_cursor_vertical(delta, extend);
                    }
                }
                4 => session.doc_mut().move_cursor_line_boundary(false, extend),
                5 => session.doc_mut().move_cursor_line_boundary(true, extend),
                _ => return,
            }
            session.ensure_cursor_visible();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSelectAll(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.doc_mut().select_all();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSelectWordAt(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    x: jfloat,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let (line, col) = screen_coords_to_line_byte_col(session, x, y);
            session.doc_mut().select_word_at_line_byte_col(line, col);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeExtendSelectionAt(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    x: jfloat,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let (line, col) = screen_coords_to_line_byte_col(session, x, y);
            session.doc_mut().extend_selection_to_line_byte_col(line, col);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeMoveSelectionEndpoint(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    is_start: jboolean,
    x: jfloat,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let (line, col) = screen_coords_to_line_byte_col(session, x, y);
            session.doc_mut().move_selection_endpoint_to_line_byte_col(
                is_start == JNI_TRUE,
                line,
                col,
            );
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeToggleFoldAtPoint(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    x: jfloat,
    y: jfloat,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let eff = session.effective_density();
            let font_size = 14.0 * eff;
            let line_height = font_size * 1.45;
            let doc_lines = session.doc().line_count().max(1);
            let digits = doc_lines.to_string().len().max(2) as f32;
            let gutter_width = (digits + 2.5) * (font_size * 0.62);
            if x > gutter_width {
                return JNI_FALSE;
            }
            let doc_line = session
                .renderer
                .hit_test(x, y)
                .map(|(line, _)| line)
                .unwrap_or_else(|| {
                    let visual_row =
                        (((y + session.scroll_y).max(0.0)) / line_height).floor() as usize;
                    session.doc().visual_row_to_doc_line(visual_row)
                });
            let toggled = session.doc_mut().toggle_fold(doc_line);
            if toggled {
                session.clamp_scroll();
                session.render_now();
                JNI_TRUE
            } else {
                JNI_FALSE
            }
        })
        .unwrap_or(JNI_FALSE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeAddFoldRange(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    start_line: jint,
    end_line: jint,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if start_line >= 0 && end_line > start_line {
            with_session(pointer, |session| {
                session
                    .doc_mut()
                    .add_custom_fold_range(start_line as usize, end_line as usize);
                session.render_now();
            });
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeClearCustomFolds(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.doc_mut().clear_custom_folds();
            session.clamp_scroll();
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetThemeBackgroundArgb(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| session.doc().theme_background_argb())
            .unwrap_or(0xFF282C34u32 as i32)
    }))
    .unwrap_or(0xFF282C34u32 as i32)
}

struct TerminalSession {
    pty: PtySession,
    renderer: Arc<RenderEngine>,
    bus: SuiteEventBus,
    scroll_offset_lines: Arc<Mutex<usize>>,
    pending_scroll_y: f32,
    density: Arc<Mutex<f32>>,
    font_scale: Arc<Mutex<f32>>,
    viewport_width: f32,
    viewport_height: f32,
}

impl TerminalSession {
    fn new(working_dir: Option<&Path>) -> Option<Self> {
        let renderer = Arc::new(RenderEngine::new());
        let scroll_offset_lines = Arc::new(Mutex::new(0usize));
        let density = Arc::new(Mutex::new(2.0f32));
        let font_scale = Arc::new(Mutex::new(1.0f32));
        let bus = SuiteEventBus::new();

        let r_clone = Arc::clone(&renderer);
        let s_clone = Arc::clone(&scroll_offset_lines);
        let d_clone = Arc::clone(&density);
        let fs_clone = Arc::clone(&font_scale);
        let emu_holder: Arc<Mutex<Option<Arc<Mutex<terminal_core::TerminalEmulator>>>>> =
            Arc::new(Mutex::new(None));
        let emu_cb = Arc::clone(&emu_holder);

        let pty = PtySession::spawn_in_dir(
            80,
            24,
            working_dir,
            Arc::new(move || {
                if let Some(emu) = emu_cb
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .as_ref()
                {
                    let scroll = *s_clone
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let dens = (*d_clone
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner))
                        * (*fs_clone
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner));
                    let frame = emu
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .build_render_frame(scroll, dens);
                    r_clone.submit_frame(frame);
                }
            }),
        )
        .ok()?;

        *emu_holder
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(pty.emulator()));

        Some(Self {
            pty,
            renderer,
            bus,
            scroll_offset_lines,
            pending_scroll_y: 0.0,
            density,
            font_scale,
            viewport_width: 1080.0,
            viewport_height: 960.0,
        })
    }

    fn render_now(&self) {
        let scroll = *self
            .scroll_offset_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dens = (*self
            .density
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
            * (*self
                .font_scale
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner));
        let frame = self
            .pty
            .emulator()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .build_render_frame(scroll, dens);
        self.renderer.submit_frame(frame);
    }

    fn update_grid_size(&mut self, width: f32, height: f32) {
        self.viewport_width = width.max(1.0);
        self.viewport_height = height.max(1.0);
        let dens = (*self
            .density
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
            * (*self
                .font_scale
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner));
        let font_size = 13.0 * dens.max(1.0);
        let char_w = font_size * 0.6;
        let line_h = font_size * 1.35;
        let cols = (self.viewport_width / char_w).floor().max(10.0) as usize;
        let rows = (self.viewport_height / line_h).floor().max(4.0) as usize;
        self.pty.resize(cols, rows);
    }
}

type TerminalHandle = Arc<Mutex<TerminalSession>>;

fn terminal_handle(pointer: jlong) -> Option<TerminalHandle> {
    if pointer == 0 {
        return None;
    }
    let pointer = pointer as *const Mutex<TerminalSession>;
    unsafe {
        Arc::increment_strong_count(pointer);
        Some(Arc::from_raw(pointer))
    }
}

fn with_terminal<R>(
    pointer: jlong,
    operation: impl FnOnce(&mut TerminalSession) -> R,
) -> Option<R> {
    let session = terminal_handle(pointer)?;
    let mut guard = session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(operation(&mut guard))
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeSetTheme(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    theme_name: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(theme_name) = java_string(&env, &theme_name) else {
            return JNI_FALSE;
        };
        let theme = match theme_name.trim().to_lowercase().as_str() {
            "nord" => SuiteTheme::nord(),
            "one_light" | "light" => SuiteTheme::one_light(),
            _ => SuiteTheme::one_dark(),
        };
        with_terminal(pointer, |session| {
            session
                .pty
                .emulator()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .set_theme(theme);
            session.render_now();
            true
        })
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeSetThemeJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    json: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(json) = java_string(&env, &json) else {
            return JNI_FALSE;
        };
        let Some(theme) = SuiteTheme::from_json_str(&json) else {
            return JNI_FALSE;
        };
        with_terminal(pointer, |session| {
            session
                .pty
                .emulator()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .set_theme(theme);
            session.render_now();
            true
        })
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeSetFontScale(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    scale: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_terminal(pointer, |session| {
            *session
                .font_scale
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = scale.clamp(0.6, 2.5);
            let w = session.viewport_width;
            let h = session.viewport_height;
            session.update_grid_size(w, h);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeSetFocused(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    focused: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_terminal(pointer, |session| {
            session.renderer.set_focused(focused == JNI_TRUE);
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeCreate(
    _env: JNIEnv,
    _this: JObject,
) -> jlong {
    catch_unwind(|| {
        TerminalSession::new(None)
            .map(|s| Arc::into_raw(Arc::new(Mutex::new(s))) as jlong)
            .unwrap_or(0)
    })
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeCreateInDir(
    env: JNIEnv,
    _this: JObject,
    working_dir: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let dir = java_string(&env, &working_dir).filter(|s| !s.is_empty());
        TerminalSession::new(dir.as_deref().map(Path::new))
            .map(|s| Arc::into_raw(Arc::new(Mutex::new(s))) as jlong)
            .unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeDestroy(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if pointer != 0 {
            unsafe {
                drop(Arc::from_raw(pointer as *const Mutex<TerminalSession>));
            }
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeAttachSurface(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    surface: JObject,
    width: jint,
    height: jint,
    density: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        #[cfg(target_os = "android")]
        let window_ptr = unsafe {
            let raw = ndk_sys::ANativeWindow_fromSurface(
                env.get_raw().cast(),
                surface.as_raw().cast(),
            );
            render_core::AndroidWindowPtr::from_raw(raw.cast())
        };
        #[cfg(not(target_os = "android"))]
        let window_ptr: Option<render_core::AndroidWindowPtr> = {
            let _ = (&env, &surface);
            None
        };

        with_terminal(pointer, |session| {
            *session
                .density
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = density.max(1.0);
            session.update_grid_size(width.max(1) as f32, height.max(1) as f32);
            if let Some(window) = window_ptr {
                session
                    .renderer
                    .attach_android_window(window, width.max(1) as u32, height.max(1) as u32);
            }
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeResizeSurface(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    width: jint,
    height: jint,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_terminal(pointer, |session| {
            let w = width.max(1);
            let h = height.max(1);
            session.update_grid_size(w as f32, h as f32);
            session.renderer.resize(w as u32, h as u32);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeDetachSurface(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(session) = terminal_handle(pointer) {
            let guard = session
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.renderer.detach_surface_sync();
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeWriteBytes(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    data: JByteArray,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(bytes) = env.convert_byte_array(&data) else {
            return JNI_FALSE;
        };
        with_terminal(pointer, |session| {
            let ok = session.pty.write_bytes(&bytes).is_ok();
            if ok {
                *session
                    .scroll_offset_lines
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = 0;
                session.pending_scroll_y = 0.0;
                session.render_now();
            }
            ok
        })
            .filter(|ok| *ok)
            .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeScrollBy(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    dy: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_terminal(pointer, |session| {
            let dens = *session
                .density
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let line_h = 13.0 * dens.max(1.0) * 1.35;
            session.pending_scroll_y += dy;
            let delta_lines = (session.pending_scroll_y / line_h).trunc() as isize;
            if delta_lines == 0 {
                return;
            }
            session.pending_scroll_y -= (delta_lines as f32) * line_h;
            let max_scroll = session
                .pty
                .emulator()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .scrollback_len();
            let mut scroll = session
                .scroll_offset_lines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let updated = (*scroll as isize + delta_lines).clamp(0, max_scroll as isize) as usize;
            *scroll = updated;
            drop(scroll);
            session.render_now();
        });
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeTapAt(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    _x: jfloat,
    y: jfloat,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_terminal(pointer, |session| {
            let dens = *session
                .density
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let line_h = 13.0 * dens.max(1.0) * 1.35;
            let row = (y.max(0.0) / line_h).floor() as usize;
            let line_text = session
                .pty
                .emulator()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .line_text(row);
            line_text.is_some_and(|text| emit_location_if_detected(&text, &session.bus))
        })
        .filter(|matched| *matched)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeDispatchToEditor(
    _env: JNIEnv,
    _this: JObject,
    terminal_ptr: jlong,
    editor_ptr: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let events = with_terminal(terminal_ptr, |term| term.bus.drain()).unwrap_or_default();
        let mut handled = false;
        for event in events {
            if let SuiteEvent::OpenLocation { line, col, .. } = event {
                with_session(editor_ptr, |editor| {
                    let _ = editor
                        .doc_mut()
                        .move_cursor_to_line_byte_col(line.saturating_sub(1), col.saturating_sub(1));
                    editor.render_now();
                    handled = true;
                });
            }
        }
        if handled {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_TerminalNativeHandle_nativeRunEditorSelection(
    _env: JNIEnv,
    _this: JObject,
    editor_ptr: jlong,
    terminal_ptr: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let selection = with_session(editor_ptr, |editor| editor.doc().selected_text())
            .filter(|s| !s.is_empty());
        let Some(cmd) = selection else {
            return JNI_FALSE;
        };
        let payload = format!("{cmd}\n");
        with_terminal(terminal_ptr, |term| {
            term.pty.write_bytes(payload.as_bytes()).is_ok()
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[cfg(test)]
mod tests {
    use super::{EditorSession, TerminalSession};

    #[test]
    fn reports_jni_version_1_6() {
        assert_eq!(
            super::JNI_OnLoad(core::ptr::null_mut(), core::ptr::null_mut()),
            0x0001_0006
        );
    }

    #[test]
    fn session_renders_and_updates_cursor_slices() {
        let mut session = EditorSession::new().unwrap();
        assert!(session.doc_mut().set_text("{\n  \"k\": 1\n}").is_ok());
        assert!(session.doc_mut().set_cursor_utf16(6).is_ok());
        let (before, after) = session.doc_mut().slice_around_cursor_utf16(4, 4);
        assert_eq!(before, "  \"k");
        assert_eq!(after, "\": 1");
        session.render_now();
    }

    #[test]
    fn terminal_session_bridges_open_location_to_editor() {
        let mut editor = EditorSession::new().unwrap();
        editor.doc_mut().set_text("{\n  \"line\": 2\n}").unwrap();
        let term = TerminalSession::new(None).unwrap();
        term.pty
            .emulator()
            .lock()
            .unwrap()
            .feed_bytes(b"error at src/test.json:2:3\r\n");

        let line = term.pty.emulator().lock().unwrap().line_text(0).unwrap();
        assert!(terminal_core::emit_location_if_detected(&line, &term.bus));
        let events = term.bus.drain();
        assert_eq!(events.len(), 1);
    }
}

use core::ffi::c_void;
use editor_core::{EditorDocument, LanguageSpec, SuiteTheme};
use std::path::{Path, PathBuf};
use jni::objects::{JByteArray, JObject, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use render_core::RenderEngine;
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
    doc: EditorDocument,
    renderer: RenderEngine,
    scroll_x: f32,
    scroll_y: f32,
    viewport_width: f32,
    viewport_height: f32,
    density: f32,
}

impl EditorSession {
    fn new() -> Option<Self> {
        Some(Self {
            doc: EditorDocument::new().ok()?,
            renderer: RenderEngine::new(),
            scroll_x: 0.0,
            scroll_y: 0.0,
            viewport_width: 1080.0,
            viewport_height: 1920.0,
            density: 2.0,
        })
    }

    fn render_now(&self) {
        let frame = self.doc.build_render_frame(
            self.scroll_x,
            self.scroll_y,
            self.viewport_height,
            self.density,
        );
        self.renderer.submit_frame(frame);
    }

    fn ensure_cursor_visible(&mut self) {
        let font_size = 14.0 * self.density.max(1.0);
        let line_height = font_size * 1.45;
        let frame = self.doc.build_render_frame(
            self.scroll_x,
            self.scroll_y,
            self.viewport_height,
            self.density,
        );
        if let Some(cursor_line) = frame.cursor_line {
            let cursor_top = (cursor_line as f32) * line_height;
            let cursor_bottom = cursor_top + line_height;
            if cursor_top < self.scroll_y {
                self.scroll_y = cursor_top;
            } else if cursor_bottom > self.scroll_y + self.viewport_height {
                self.scroll_y = (cursor_bottom - self.viewport_height).max(0.0);
            }
        }
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let font_size = 14.0 * self.density.max(1.0);
        let line_height = font_size * 1.45;
        let total_lines = self.doc.line_count().max(1);
        let digits = total_lines.to_string().len().max(2) as f32;
        let gutter_width = (digits + 2.0) * (font_size * 0.62);
        let text_viewport_w = (self.viewport_width - gutter_width - font_size).max(0.0);
        let max_line_w = (self.doc.max_line_chars() as f32) * (font_size * 0.62);
        let max_scroll_x = (max_line_w - text_viewport_w).max(0.0);
        let max_scroll_y = ((total_lines as f32) * line_height - self.viewport_height).max(0.0);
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
            session.clamp_scroll();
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
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeSetFocused(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    focused: jboolean,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            session.renderer.set_focused(focused == JNI_TRUE);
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
            _ => SuiteTheme::one_dark(),
        };
        with_session(pointer, |session| {
            session.doc.set_theme(theme);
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
            session.doc.set_theme(theme);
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
            let ok = session.doc.insert_or_replace_selection(&text).is_ok();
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
                .doc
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
            let ok = session.doc.set_language(&language_name).is_ok();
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
            let ok = session.doc.load_language_pack_dir(Path::new(&pack_dir)).is_ok();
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
                .doc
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
            let ok = session.doc.set_text(&text).is_ok();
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
            let ok = session.doc.replace_utf16(start, end, &replacement).is_ok();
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
                .doc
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
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeUndo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let changed = session.doc.undo().unwrap_or(false);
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
            let changed = session.doc.redo().unwrap_or(false);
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
            jint::try_from(session.doc.cursor_utf16()).unwrap_or(0)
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
            let ok = session.doc.set_selection_utf16(anchor, cursor).is_ok();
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
            session.doc.slice_around_cursor_utf16(max_chars, 0).0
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
            session.doc.slice_around_cursor_utf16(0, max_chars).1
        }) else {
            return std::ptr::null_mut();
        };
        new_jstring(&env, &slice)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetSelectedText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = with_session(pointer, |session| session.doc.selected_text()) else {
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

fn screen_coords_to_line_byte_col(session: &EditorSession, x: f32, y: f32) -> (usize, usize) {
    let font_size = 14.0 * session.density.max(1.0);
    let line_height = font_size * 1.45;
    let char_advance = font_size * 0.6;
    let total_lines = session.doc.line_count().max(1);
    let digits = total_lines.to_string().len().max(2) as f32;
    let gutter_width = (digits + 2.0) * (font_size * 0.62);
    let text_origin_x = gutter_width + (font_size * 0.5);

    let target_line = (((y + session.scroll_y).max(0.0)) / line_height).floor() as usize;
    let approx_col = (((x + session.scroll_x - text_origin_x).max(0.0)) / char_advance)
        .round() as usize;
    (target_line, approx_col)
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
                .doc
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
                0 => session.doc.move_cursor_horizontal(-1, extend),
                1 => session.doc.move_cursor_horizontal(1, extend),
                2 => session.doc.move_cursor_vertical(-1, extend),
                3 => session.doc.move_cursor_vertical(1, extend),
                4 => session.doc.move_cursor_line_boundary(false, extend),
                5 => session.doc.move_cursor_line_boundary(true, extend),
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
            session.doc.select_all();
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
            session.doc.select_word_at_line_byte_col(line, col);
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
            session.doc.extend_selection_to_line_byte_col(line, col);
            session.render_now();
        });
    }));
}

struct TerminalSession {
    pty: PtySession,
    renderer: Arc<RenderEngine>,
    bus: SuiteEventBus,
    scroll_offset_lines: Arc<Mutex<usize>>,
    pending_scroll_y: f32,
    density: Arc<Mutex<f32>>,
    viewport_width: f32,
    viewport_height: f32,
}

impl TerminalSession {
    fn new(working_dir: Option<&Path>) -> Option<Self> {
        let renderer = Arc::new(RenderEngine::new());
        let scroll_offset_lines = Arc::new(Mutex::new(0usize));
        let density = Arc::new(Mutex::new(2.0f32));
        let bus = SuiteEventBus::new();

        let r_clone = Arc::clone(&renderer);
        let s_clone = Arc::clone(&scroll_offset_lines);
        let d_clone = Arc::clone(&density);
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
                    let dens = *d_clone
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            viewport_width: 1080.0,
            viewport_height: 960.0,
        })
    }

    fn render_now(&self) {
        let scroll = *self
            .scroll_offset_lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dens = *self
            .density
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let dens = *self
            .density
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
                        .doc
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
        let selection = with_session(editor_ptr, |editor| editor.doc.selected_text())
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
        assert!(session.doc.set_text("{\n  \"k\": 1\n}").is_ok());
        assert!(session.doc.set_cursor_utf16(6).is_ok());
        let (before, after) = session.doc.slice_around_cursor_utf16(4, 4);
        assert_eq!(before, "  \"k");
        assert_eq!(after, "\": 1");
        session.render_now();
    }

    #[test]
    fn terminal_session_bridges_open_location_to_editor() {
        let mut editor = EditorSession::new().unwrap();
        editor.doc.set_text("{\n  \"line\": 2\n}").unwrap();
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

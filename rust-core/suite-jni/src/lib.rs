use core::ffi::c_void;
use editor_core::EditorDocument;
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jfloat, jint, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use render_core::RenderEngine;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;
use std::sync::{Arc, Mutex};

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

    fn clamp_scroll(&mut self) {
        let font_size = 14.0 * self.density.max(1.0);
        let line_height = font_size * 1.45;
        let max_scroll_y =
            ((self.doc.line_count() as f32) * line_height - self.viewport_height).max(0.0);
        self.scroll_x = self.scroll_x.max(0.0);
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeCreate(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeDestroy(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeAttachSurface(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeResizeSurface(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeDetachSurface(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeSetText(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeReplaceUtf16(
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
                session.clamp_scroll();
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeDeleteSurroundingUtf16(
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
                session.clamp_scroll();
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeUndo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let changed = session.doc.undo().unwrap_or(false);
            if changed {
                session.clamp_scroll();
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeRedo(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
            let changed = session.doc.redo().unwrap_or(false);
            if changed {
                session.clamp_scroll();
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeGetCursorUtf16(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeSetSelectionUtf16(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeGetTextBeforeCursor(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeGetTextAfterCursor(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeGetSelectedText(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeScrollBy(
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeTapAt(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    x: jfloat,
    y: jfloat,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_session(pointer, |session| {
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
            let _ = session
                .doc
                .move_cursor_to_line_byte_col(target_line, approx_col);
            session.render_now();
        });
    }));
}

#[cfg(test)]
mod tests {
    use super::EditorSession;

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
}

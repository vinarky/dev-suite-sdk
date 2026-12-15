use core::ffi::c_void;
use editor_core::EditorDocument;
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jint, jintArray, jlong, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;
use std::sync::{Arc, Mutex};

pub use editor_core::NativeHandle;

const JNI_VERSION_1_6: i32 = 0x0001_0006;

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn JNI_OnLoad(_vm: *mut c_void, _reserved: *mut c_void) -> i32 {
    JNI_VERSION_1_6
}

type EditorHandle = Arc<Mutex<EditorDocument>>;

fn editor_handle(pointer: jlong) -> Option<EditorHandle> {
    if pointer == 0 {
        return None;
    }

    let pointer = pointer as *const Mutex<EditorDocument>;
    unsafe {
        Arc::increment_strong_count(pointer);
        Some(Arc::from_raw(pointer))
    }
}

fn with_editor<R>(
    pointer: jlong,
    operation: impl FnOnce(&mut EditorDocument) -> R,
) -> Option<R> {
    let editor = editor_handle(pointer)?;
    let mut editor = editor
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(operation(&mut editor))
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

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeCreate(
    _env: JNIEnv,
    _this: JObject,
) -> jlong {
    catch_unwind(|| {
        EditorDocument::new()
            .ok()
            .map(|editor| Arc::into_raw(Arc::new(Mutex::new(editor))) as jlong)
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
                drop(Arc::from_raw(pointer as *const Mutex<EditorDocument>));
            }
        }
    }));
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
        with_editor(pointer, |editor| editor.set_text(&text).is_ok())
            .filter(|success| *success)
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
        let (Ok(start_utf16), Ok(end_utf16)) =
            (usize::try_from(start_utf16), usize::try_from(end_utf16))
        else {
            return JNI_FALSE;
        };
        let Some(replacement) = java_string(&env, &replacement) else {
            return JNI_FALSE;
        };
        with_editor(pointer, |editor| {
            editor
                .replace_utf16(start_utf16, end_utf16, &replacement)
                .is_ok()
        })
        .filter(|success| *success)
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
        with_editor(pointer, |editor| editor.undo().unwrap_or(false))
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
        with_editor(pointer, |editor| editor.redo().unwrap_or(false))
            .filter(|changed| *changed)
            .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeGetText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(text) = with_editor(pointer, |editor| editor.text()) else {
            return std::ptr::null_mut();
        };
        env.new_string(text)
            .map(JString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_EditorNativeHandle_nativeHighlights(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jintArray {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let values = with_editor(pointer, |editor| editor.highlight_utf16_triplets())
            .flatten()?;
        let length = jint::try_from(values.len()).ok()?;
        let array = env.new_int_array(length).ok()?;
        env.set_int_array_region(&array, 0, &values).ok()?;
        Some(array.into_raw())
    }))
    .ok()
    .flatten();
    result.unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use editor_core::EditorDocument;

    #[test]
    fn reports_jni_version_1_6() {
        assert_eq!(
            super::JNI_OnLoad(core::ptr::null_mut(), core::ptr::null_mut()),
            0x0001_0006
        );
    }

    #[test]
    fn produces_utf16_highlight_triplets_and_supports_undo_redo() {
        let mut doc = EditorDocument::from_text(r#"{"e":"🦀","n":7}"#).unwrap();
        assert_eq!(
            doc.highlight_utf16_triplets(),
            Some(vec![1, 4, 1, 5, 9, 2, 10, 13, 1, 14, 15, 3])
        );
        doc.replace_utf16(14, 15, "99").unwrap();
        assert_eq!(doc.text(), r#"{"e":"🦀","n":99}"#);
        assert!(doc.undo().unwrap());
        assert_eq!(doc.text(), r#"{"e":"🦀","n":7}"#);
    }
}

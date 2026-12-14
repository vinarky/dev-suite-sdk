use core::ffi::c_void;
use editor_core::{HighlightSpan, SyntaxHighlighter};
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE};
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

type EditorHandle = Arc<Mutex<SyntaxHighlighter>>;

fn editor_handle(pointer: jlong) -> Option<EditorHandle> {
    if pointer == 0 {
        return None;
    }

    let pointer = pointer as *const Mutex<SyntaxHighlighter>;
    unsafe {
        Arc::increment_strong_count(pointer);
        Some(Arc::from_raw(pointer))
    }
}

fn with_editor<R>(
    pointer: jlong,
    operation: impl FnOnce(&mut SyntaxHighlighter) -> R,
) -> Option<R> {
    let editor = editor_handle(pointer)?;
    let mut editor = editor
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(operation(&mut editor))
}

fn span_values(source: &str, spans: &[HighlightSpan]) -> Option<Vec<jint>> {
    spans
        .iter()
        .flat_map(|span| [span.start_byte, span.end_byte])
        .map(|offset| {
            source
                .get(..offset)
                .and_then(|prefix| jint::try_from(prefix.encode_utf16().count()).ok())
        })
        .collect::<Option<Vec<_>>>()
        .and_then(|offsets| {
            let mut values = Vec::with_capacity(spans.len().checked_mul(3)?);
            for (span, pair) in spans.iter().zip(offsets.chunks_exact(2)) {
                values.extend_from_slice(&[pair[0], pair[1], span.kind as jint]);
            }
            Some(values)
        })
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
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeCreate(
    _env: JNIEnv,
    _this: JObject,
) -> jlong {
    catch_unwind(|| {
        SyntaxHighlighter::new()
            .ok()
            .map(|editor| Arc::into_raw(Arc::new(Mutex::new(editor))) as jlong)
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
                drop(Arc::from_raw(pointer as *const Mutex<SyntaxHighlighter>));
            }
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
        with_editor(pointer, |editor| editor.set_source(&text).is_ok())
            .filter(|success| *success)
            .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeReplace(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    start_byte: jlong,
    end_byte: jlong,
    replacement: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let (Ok(start_byte), Ok(end_byte)) =
            (usize::try_from(start_byte), usize::try_from(end_byte))
        else {
            return JNI_FALSE;
        };
        let Some(replacement) = java_string(&env, &replacement) else {
            return JNI_FALSE;
        };
        with_editor(pointer, |editor| {
            editor.replace(start_byte, end_byte, &replacement).is_ok()
        })
        .filter(|success| *success)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_dev_vinarky_devsuite_core_EditorNativeHandle_nativeHighlights(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jni::sys::jintArray {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (source, spans) = with_editor(pointer, |editor| {
            (editor.source().to_owned(), editor.highlights())
        })?;
        let values = span_values(&source, &spans)?;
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
    #[test]
    fn reports_jni_version_1_6() {
        assert_eq!(
            super::JNI_OnLoad(core::ptr::null_mut(), core::ptr::null_mut()),
            0x0001_0006
        );
    }

    #[test]
    fn converts_highlight_offsets_to_utf16_units() {
        let source = r#""🦀" 7"#;
        let spans = [
            editor_core::HighlightSpan {
                start_byte: 0,
                end_byte: 6,
                kind: editor_core::HighlightKind::String,
            },
            editor_core::HighlightSpan {
                start_byte: 7,
                end_byte: 8,
                kind: editor_core::HighlightKind::Number,
            },
        ];

        assert_eq!(
            super::span_values(source, &spans),
            Some(vec![0, 4, 2, 5, 6, 3])
        );
    }
}

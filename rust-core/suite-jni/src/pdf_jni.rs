use jni::objects::{JObject, JString};
use jni::sys::{
    jboolean, jbyteArray, jfloat, jfloatArray, jint, jlong, jstring, JNI_FALSE, JNI_TRUE,
};
use jni::JNIEnv;
use pdf_core::{PdfColorMode, PdfDocument, PdfEngine, PdfLinkTarget, PdfRect};
use std::fmt::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

// PDFium is process-global and not thread-safe across multiple library instances.
// Keep a single PdfEngine alive for the process lifetime and serialize all PDFium calls.
struct SendPdfEngine(Box<PdfEngine>);
// Sound because every access to `GLOBAL_PDFIUM` is strictly serialized by the global Mutex.
unsafe impl Send for SendPdfEngine {}

static GLOBAL_PDFIUM: OnceLock<Mutex<Option<SendPdfEngine>>> = OnceLock::new();

fn global_pdfium_mutex() -> &'static Mutex<Option<SendPdfEngine>> {
    GLOBAL_PDFIUM.get_or_init(|| Mutex::new(None))
}

struct PdfSession {
    doc: Option<PdfDocument<'static>>,
}

unsafe impl Send for PdfSession {}

impl Drop for PdfSession {
    fn drop(&mut self) {
        if let Some(doc) = self.doc.take() {
            let _global = global_pdfium_mutex()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            drop(doc);
        }
    }
}

type PdfSessionHandle = Arc<Mutex<PdfSession>>;

fn pdf_session(pointer: jlong) -> Option<PdfSessionHandle> {
    if pointer == 0 {
        return None;
    }
    let ptr = pointer as *const Mutex<PdfSession>;
    unsafe {
        Arc::increment_strong_count(ptr);
        Some(Arc::from_raw(ptr))
    }
}

fn with_pdf<R>(pointer: jlong, f: impl FnOnce(&mut PdfSession) -> R) -> Option<R> {
    let _global = global_pdfium_mutex()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let handle = pdf_session(pointer)?;
    let mut guard = handle
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Some(f(&mut guard))
}

fn jstr(env: &JNIEnv, s: &JString) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe { env.get_string_unchecked(s) }
        .ok()
        .map(Into::into)
}

fn to_jstring(env: &JNIEnv, s: &str) -> jstring {
    env.new_string(s)
        .map(JString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn esc_json(s: &str) -> String {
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
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn color_mode_from_int(mode: jint) -> PdfColorMode {
    match mode {
        1 => PdfColorMode::Inverted,
        2 => PdfColorMode::Sepia,
        _ => PdfColorMode::Normal,
    }
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeOpen(
    env: JNIEnv,
    _this: JObject,
    pdf_path: JString,
    pdfium_lib_path: JString,
) -> jlong {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(pdf_path) = jstr(&env, &pdf_path) else {
            return 0;
        };
        let lib_path = jstr(&env, &pdfium_lib_path);
        let doc = {
            let mut global = global_pdfium_mutex()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if global.is_none() {
                let Ok(engine) = PdfEngine::load(lib_path.as_deref().map(Path::new)) else {
                    return 0;
                };
                *global = Some(SendPdfEngine(Box::new(engine)));
            }
            let Some(engine_ref) = global.as_ref().map(|e| e.0.as_ref()) else {
                return 0;
            };
            let Ok(doc) = engine_ref.open_file(Path::new(&pdf_path)) else {
                return 0;
            };
            // Sound because the singleton `PdfEngine` inside `GLOBAL_PDFIUM` lives for
            // the entire process lifetime and is never dropped or replaced.
            unsafe { std::mem::transmute::<PdfDocument<'_>, PdfDocument<'static>>(doc) }
        };
        let session = Arc::new(Mutex::new(PdfSession { doc: Some(doc) }));
        Arc::into_raw(session) as jlong
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeClose(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if pointer != 0 {
            let ptr = pointer as *const Mutex<PdfSession>;
            unsafe {
                drop(Arc::from_raw(ptr));
            }
        }
    }));
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeGetPageCount(
    _env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jint {
    catch_unwind(AssertUnwindSafe(|| {
        with_pdf(pointer, |s| s.doc.as_ref().map_or(0, |d| d.page_count() as jint)).unwrap_or(0)
    }))
    .unwrap_or(0)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeGetPageSizePt(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
) -> jfloatArray {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 {
            return std::ptr::null_mut();
        }
        let Some(Some((w, h))) = with_pdf(pointer, |s| {
            s.doc.as_ref().and_then(|d| d.page_size_pt(page_index as usize))
        }) else {
            return std::ptr::null_mut();
        };
        let Ok(arr) = env.new_float_array(2) else {
            return std::ptr::null_mut();
        };
        if env.set_float_array_region(&arr, 0, &[w as jfloat, h as jfloat]).is_err() {
            return std::ptr::null_mut();
        }
        arr.into_raw()
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeRenderPageRgba(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
    width_px: jint,
    height_px: jint,
    color_mode: jint,
) -> jbyteArray {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 || width_px <= 0 || height_px <= 0 {
            return std::ptr::null_mut();
        }
        let mode = color_mode_from_int(color_mode);
        let Some(Ok(rgba)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .ok_or(())
                .and_then(|d| {
                    d.render_page_rgba(page_index as usize, width_px as u32, height_px as u32, mode)
                        .map_err(|_| ())
                })
        }) else {
            return std::ptr::null_mut();
        };
        env.byte_array_from_slice(&rgba)
            .map(|a| a.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeExtractPageText(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 {
            return std::ptr::null_mut();
        }
        let Some(Some(text)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.extract_page_text(page_index as usize).ok())
        }) else {
            return std::ptr::null_mut();
        };
        to_jstring(&env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeExtractTextInRect(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
    x_pt: jfloat,
    y_pt: jfloat,
    w_pt: jfloat,
    h_pt: jfloat,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 {
            return std::ptr::null_mut();
        }
        let rect = PdfRect {
            x_pt,
            y_pt,
            width_pt: w_pt.max(0.0),
            height_pt: h_pt.max(0.0),
        };
        let Some(Some(text)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.extract_text_in_rect(page_index as usize, rect).ok())
        }) else {
            return std::ptr::null_mut();
        };
        to_jstring(&env, &text)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeSearchJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    query: JString,
    case_sensitive: jboolean,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(query) = jstr(&env, &query) else {
            return to_jstring(&env, "[]");
        };
        let Some(Some(matches)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.search(&query, case_sensitive == JNI_TRUE).ok())
        }) else {
            return to_jstring(&env, "[]");
        };
        let mut json = String::from("[");
        for (i, m) in matches.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            let _ = write!(json, "{{\"page\":{},\"rects\":[", m.page);
            for (j, r) in m.rects.iter().enumerate() {
                if j > 0 {
                    json.push(',');
                }
                let _ = write!(
                    json,
                    "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                    r.x_pt, r.y_pt, r.width_pt, r.height_pt
                );
            }
            json.push_str("]}");
        }
        json.push(']');
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeGetPageLinksJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 {
            return to_jstring(&env, "[]");
        }
        let Some(Some(links)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.page_links(page_index as usize).ok())
        }) else {
            return to_jstring(&env, "[]");
        };
        let mut json = String::from("[");
        for (i, link) in links.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            let _ = write!(
                json,
                "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{},",
                link.rect.x_pt, link.rect.y_pt, link.rect.width_pt, link.rect.height_pt
            );
            match &link.target {
                PdfLinkTarget::InternalPage { page, .. } => {
                    let _ = write!(json, "\"type\":\"internal\",\"page\":{page}}}");
                }
                PdfLinkTarget::ExternalUri(uri) => {
                    let _ = write!(json, "\"type\":\"uri\",\"uri\":{}}}", esc_json(uri));
                }
            }
        }
        json.push(']');
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeGetOutlineJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(items) = with_pdf(pointer, |s| s.doc.as_ref().map(|d| d.outline()).unwrap_or_default())
        else {
            return to_jstring(&env, "[]");
        };
        let mut json = String::from("[");
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            let page_val = item.page.map_or(-1i64, |p| p as i64);
            let _ = write!(
                json,
                "{{\"title\":{},\"page\":{},\"level\":{}}}",
                esc_json(&item.title),
                page_val,
                item.level
            );
        }
        json.push(']');
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeSyncTexInverseJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_1based: jint,
    x_pt: jfloat,
    y_pt: jfloat,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if page_1based <= 0 {
            return std::ptr::null_mut();
        }
        let Some(Some(loc)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.synctex_inverse(page_1based as usize, x_pt, y_pt))
        }) else {
            return std::ptr::null_mut();
        };
        let col = loc.column.map_or(-1i64, |c| c as i64);
        let json = format!(
            "{{\"file\":{},\"line\":{},\"column\":{}}}",
            esc_json(&loc.file),
            loc.line,
            col
        );
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeSyncTexForwardJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    file_query: JString,
    line_1based: jint,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(file_query) = jstr(&env, &file_query) else {
            return std::ptr::null_mut();
        };
        if line_1based <= 0 {
            return std::ptr::null_mut();
        }
        let Some(Some(target)) = with_pdf(pointer, |s| {
            s.doc
                .as_ref()
                .and_then(|d| d.synctex_forward(&file_query, line_1based as usize))
        }) else {
            return std::ptr::null_mut();
        };
        let json = format!(
            "{{\"page\":{},\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
            target.page, target.x_pt, target.y_pt, target.width_pt, target.height_pt
        );
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeReloadSyncTex(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    synctex_path: JString,
) -> jboolean {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(path) = jstr(&env, &synctex_path) else {
            return JNI_FALSE;
        };
        with_pdf(pointer, |s| {
            s.doc
                .as_mut()
                .is_some_and(|d| d.reload_synctex(Path::new(&path)).is_ok())
        })
        .filter(|ok| *ok)
        .map_or(JNI_FALSE, |_| JNI_TRUE)
    }))
    .unwrap_or(JNI_FALSE)
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeRenderTileRgba(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
    full_w_px: jint,
    full_h_px: jint,
    tile_x_px: jint,
    tile_y_px: jint,
    tile_w_px: jint,
    tile_h_px: jint,
    color_mode: jint,
) -> jbyteArray {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 || full_w_px <= 0 || full_h_px <= 0 || tile_w_px <= 0 || tile_h_px <= 0 {
            return std::ptr::null_mut();
        }
        let mode = color_mode_from_int(color_mode);
        let Some(Ok(bytes)) = with_pdf(pointer, |s| {
            s.doc.as_ref().ok_or(()).and_then(|d| {
                d.render_tile_rgba(
                    page_index as usize,
                    full_w_px as u32,
                    full_h_px as u32,
                    tile_x_px.max(0) as u32,
                    tile_y_px.max(0) as u32,
                    tile_w_px as u32,
                    tile_h_px as u32,
                    mode,
                )
                .map_err(|_| ())
            })
        }) else {
            return std::ptr::null_mut();
        };
        env.byte_array_from_slice(&bytes)
            .map(|a| a.into_raw())
            .unwrap_or(std::ptr::null_mut())
    }))
    .unwrap_or(std::ptr::null_mut())
}

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn Java_com_vinarky_devsuite_core_PdfNativeHandle_nativeSelectTextRangeJson(
    env: JNIEnv,
    _this: JObject,
    pointer: jlong,
    page_index: jint,
    x1_pt: jfloat,
    y1_pt: jfloat,
    x2_pt: jfloat,
    y2_pt: jfloat,
) -> jstring {
    catch_unwind(AssertUnwindSafe(|| {
        if page_index < 0 {
            return std::ptr::null_mut();
        }
        let Some(Ok((text, rects))) = with_pdf(pointer, |s| {
            s.doc.as_ref().ok_or(()).and_then(|d| {
                d.select_text_range(page_index as usize, x1_pt, y1_pt, x2_pt, y2_pt)
                    .map_err(|_| ())
            })
        }) else {
            return std::ptr::null_mut();
        };
        let mut json = String::with_capacity(text.len() + rects.len() * 48 + 32);
        let _ = write!(json, "{{\"text\":{},\"rects\":[", esc_json(&text));
        for (i, r) in rects.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            let _ = write!(
                json,
                "{{\"x\":{},\"y\":{},\"w\":{},\"h\":{}}}",
                r.x_pt, r.y_pt, r.width_pt, r.height_pt
            );
        }
        json.push_str("]}");
        to_jstring(&env, &json)
    }))
    .unwrap_or(std::ptr::null_mut())
}

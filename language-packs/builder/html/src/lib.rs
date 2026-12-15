use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn tree_sitter_html() -> *const c_void {
    unsafe { (tree_sitter_html::LANGUAGE.into_raw())().cast() }
}

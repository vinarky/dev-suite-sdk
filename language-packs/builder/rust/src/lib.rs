use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn tree_sitter_rust() -> *const c_void {
    unsafe { (tree_sitter_rust::LANGUAGE.into_raw())().cast() }
}

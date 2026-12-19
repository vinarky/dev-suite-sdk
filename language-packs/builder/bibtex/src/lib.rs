use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn tree_sitter_bibtex() -> *const c_void {
    unsafe { (tree_sitter_bibtex::LANGUAGE.into_raw())().cast() }
}

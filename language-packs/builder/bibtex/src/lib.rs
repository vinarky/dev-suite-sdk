use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn devsuite_tree_sitter_bibtex() -> *const c_void {
    unsafe { (tree_sitter_bibtex::LANGUAGE.into_raw())().cast() }
}

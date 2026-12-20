use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn devsuite_tree_sitter_latex() -> *const c_void {
    unsafe { (tree_sitter_latex::LANGUAGE.into_raw())().cast() }
}

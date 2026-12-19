use core::ffi::c_void;

pub fn language_ptr() -> *const c_void {
    unsafe { (tree_sitter_latex::LANGUAGE.into_raw())().cast() }
}

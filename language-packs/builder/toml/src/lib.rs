use core::ffi::c_void;

#[no_mangle]
pub extern "C" fn tree_sitter_toml() -> *const c_void {
    unsafe { (tree_sitter_toml_ng::LANGUAGE.into_raw())().cast() }
}

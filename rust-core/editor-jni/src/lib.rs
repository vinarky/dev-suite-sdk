use core::ffi::c_void;

pub use editor_core::NativeHandle;

const JNI_VERSION_1_6: i32 = 0x0001_0006;

#[allow(non_snake_case)]
#[no_mangle]
pub extern "system" fn JNI_OnLoad(_vm: *mut c_void, _reserved: *mut c_void) -> i32 {
    JNI_VERSION_1_6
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
}

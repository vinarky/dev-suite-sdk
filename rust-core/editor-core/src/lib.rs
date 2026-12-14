pub use shared_abi::NativeHandle;

#[cfg(test)]
mod tests {
    use super::NativeHandle;

    #[test]
    fn native_handle_is_a_nullable_pointer() {
        let handle: NativeHandle = core::ptr::null_mut();

        assert!(handle.is_null());
    }
}

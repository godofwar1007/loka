#[cfg(windows)]
pub fn keep_own_output() {
    use std::os::windows::io::AsRawHandle;
    extern "system" {
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        unsafe { SetHandleInformation(handle, 1, 0) };
    }
}

#[cfg(unix)]
pub fn keep_own_output() {}

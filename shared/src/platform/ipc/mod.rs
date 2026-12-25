#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};
#[cfg(windows)]
pub use windows::{
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};

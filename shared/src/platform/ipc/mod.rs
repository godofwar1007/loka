#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{
    connect_within,
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};
#[cfg(windows)]
pub use windows::{
    connect_within,
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};

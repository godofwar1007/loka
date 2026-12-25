#[cfg(unix)]
mod unix;

#[cfg(unix)]
pub use unix::{
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};

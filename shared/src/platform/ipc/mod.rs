#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as os;
#[cfg(windows)]
use windows as os;

pub use os::{
    connect_within,
    is_same_user,
    IpcListener,
    IpcStream,
    SyncIpcStream,
};

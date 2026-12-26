pub type IpcListener = tokio::net::UnixListener;
pub type IpcStream = tokio::net::UnixStream;
pub type SyncIpcStream = std::os::unix::net::UnixStream;

pub fn connect_within(path: impl AsRef<std::path::Path>, _limit: std::time::Duration) -> std::io::Result<SyncIpcStream> {
    SyncIpcStream::connect(path)
}

pub fn is_same_user(stream: &IpcStream) -> std::io::Result<bool> {
    Ok(stream.peer_cred()?.uid() == unsafe { libc::geteuid() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_connection_from_our_own_process_is_the_same_user() {
        let (ours, theirs) = IpcStream::pair().unwrap();
        assert!(is_same_user(&ours).unwrap());
        assert!(is_same_user(&theirs).unwrap());
    }
}

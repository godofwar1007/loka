use std::io::{self, Read};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use tracing::warn;
use uuid::Uuid;
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, ERROR_SUCCESS,
    GENERIC_READ,
};
use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::{OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX,
    FileDispositionInfoEx, SECURITY_IDENTIFICATION, SetFileInformationByHandle,
};

use crate::platform::windows::{
    LocalAllocGuard, current_user_sid, private_file_sddl, security_descriptor_from_sddl, sid_to_string,
};
use crate::platform::write_private_file;

const PIPE_PREFIX: &str = r"\\.\pipe\loka-";
const PIPE_BUFFER: u32 = 64 * 1024;
const MARKER_LIMIT: u64 = 256;
const BUSY_LIMIT: Duration = Duration::from_secs(5);

fn new_pipe_name() -> String {
    format!("{PIPE_PREFIX}{}-{}", std::process::id(), Uuid::new_v4().simple())
}

fn is_pipe_name(name: &str) -> bool {
    let Some((pid, random)) = name.strip_prefix(PIPE_PREFIX).and_then(|rest| rest.split_once('-')) else {
        return false;
    };
    (1..=10).contains(&pid.len())
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && random.len() == 32
        && random.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn refused(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionRefused, reason)
}

fn read_marker(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MARKER_LIMIT).read_to_end(&mut bytes)?;
    String::from_utf8(bytes)
        .ok()
        .filter(|name| is_pipe_name(name))
        .ok_or_else(|| refused("the socket file does not name a Loka pipe"))
}

fn remove_marker(path: &Path, name: &str) -> io::Result<()> {
    let marker = std::fs::OpenOptions::new().access_mode(GENERIC_READ | DELETE).open(path)?;
    let mut held = Vec::new();
    (&marker).take(MARKER_LIMIT).read_to_end(&mut held)?;
    if held != name.as_bytes() {
        return Ok(());
    }
    let delete = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    let ok = unsafe {
        SetFileInformationByHandle(
            marker.as_raw_handle(),
            FileDispositionInfoEx,
            (&delete as *const FILE_DISPOSITION_INFO_EX).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn pipe_descriptor() -> io::Result<LocalAllocGuard> {
    security_descriptor_from_sddl(&format!("O:{}{}", current_user_sid()?, private_file_sddl()?))
}

fn pipe_attributes(descriptor: &LocalAllocGuard) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    }
}

fn create_instance(name: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = pipe_descriptor()?;
    let mut attributes = pipe_attributes(&descriptor);
    let mut options = ServerOptions::new();
    options
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .in_buffer_size(PIPE_BUFFER)
        .out_buffer_size(PIPE_BUFFER);
    unsafe {
        options.create_with_security_attributes_raw(name, (&mut attributes as *mut SECURITY_ATTRIBUTES).cast())
    }
}

fn pipe_owner(pipe: &impl AsRawHandle) -> io::Result<String> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            pipe.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _descriptor_guard = LocalAllocGuard(descriptor);
    if owner.is_null() {
        return Err(io::Error::other("the pipe has no owner"));
    }
    sid_to_string(owner)
}

fn is_our_pipe(pipe: &impl AsRawHandle) -> bool {
    match (pipe_owner(pipe), current_user_sid()) {
        (Ok(owner), Ok(us)) => owner == us,
        _ => false,
    }
}

fn opened<P: AsRawHandle>(attempt: io::Result<P>) -> io::Result<Option<P>> {
    match attempt {
        Ok(pipe) if is_our_pipe(&pipe) => Ok(Some(pipe)),
        Ok(_) => Err(refused("the pipe belongs to another user")),
        Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => Ok(None),
        Err(error) if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) => Err(refused("nothing is listening")),
        Err(error) => Err(error),
    }
}

fn busy_wait(since: Instant) -> io::Result<Duration> {
    if since.elapsed() >= BUSY_LIMIT {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "the pipe stayed busy"));
    }
    Ok(Duration::from_millis(1 + u64::from(Uuid::new_v4().as_bytes()[0] % 10)))
}

fn is_closed(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(|code| code as u32),
        Some(ERROR_BROKEN_PIPE | ERROR_NO_DATA | ERROR_PIPE_NOT_CONNECTED)
    )
}

fn write_result<T>(result: io::Result<T>) -> io::Result<T> {
    result.map_err(|error| if is_closed(&error) { io::ErrorKind::BrokenPipe.into() } else { error })
}

#[derive(Debug)]
pub struct IpcListener {
    name: String,
    marker: PathBuf,
    waiting: tokio::sync::Mutex<Option<NamedPipeServer>>,
}

impl IpcListener {
    pub fn bind(path: impl AsRef<Path>) -> io::Result<Self> {
        let name = new_pipe_name();
        let first = create_instance(&name, true)?;
        write_private_file(path.as_ref(), name.as_bytes())?;
        Ok(Self { name, marker: path.as_ref().to_path_buf(), waiting: tokio::sync::Mutex::new(Some(first)) })
    }

    pub async fn accept(&self) -> io::Result<(IpcStream, ())> {
        let mut waiting = self.waiting.lock().await;
        let server = match waiting.take() {
            Some(server) => server,
            None => create_instance(&self.name, false)?,
        };
        let connected = waiting.insert(server).connect().await;
        let next = create_instance(&self.name, false)
            .map_err(|error| warn!(%error, "Could not open the next pipe instance, trying again on the next connection"))
            .ok();
        let server = std::mem::replace(&mut *waiting, next);
        connected?;
        let server = server.ok_or(io::ErrorKind::NotConnected)?;
        Ok((IpcStream { pipe: Pipe::Server(server) }, ()))
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        let _ = remove_marker(&self.marker, &self.name);
    }
}

#[derive(Debug)]
enum Pipe {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

#[derive(Debug)]
pub struct IpcStream {
    pipe: Pipe,
}

impl IpcStream {
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let name = read_marker(path.as_ref())?;
        let started = Instant::now();
        loop {
            let attempt = ClientOptions::new().security_qos_flags(SECURITY_IDENTIFICATION).open(&name);
            if let Some(client) = opened(attempt)? {
                return Ok(Self { pipe: Pipe::Client(client) });
            }
            tokio::time::sleep(busy_wait(started)?).await;
        }
    }

    pub fn split(&mut self) -> (ReadHalf<&mut Self>, WriteHalf<&mut Self>) {
        tokio::io::split(self)
    }

    pub fn into_split(self) -> (ReadHalf<Self>, WriteHalf<Self>) {
        tokio::io::split(self)
    }
}

impl AsyncRead for IpcStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let read = match &mut self.pipe {
            Pipe::Server(pipe) => Pin::new(pipe).poll_read(cx, buf),
            Pipe::Client(pipe) => Pin::new(pipe).poll_read(cx, buf),
        };
        read.map(|done| match done {
            Err(error) if is_closed(&error) => Ok(()),
            done => done,
        })
    }
}

impl AsyncWrite for IpcStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        match &mut self.pipe {
            Pipe::Server(pipe) => Pin::new(pipe).poll_write(cx, buf),
            Pipe::Client(pipe) => Pin::new(pipe).poll_write(cx, buf),
        }
        .map(write_result)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.pipe {
            Pipe::Server(pipe) => Pin::new(pipe).poll_flush(cx),
            Pipe::Client(pipe) => Pin::new(pipe).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}

#[cfg(test)]
mod tests;

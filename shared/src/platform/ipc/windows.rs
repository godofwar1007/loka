use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use tracing::warn;
use uuid::Uuid;
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY,
    ERROR_PIPE_NOT_CONNECTED, ERROR_SHARING_VIOLATION, GENERIC_READ, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::SE_KERNEL_OBJECT;
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO_EX,
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FileDispositionInfoEx, PIPE_ACCESS_DUPLEX, ReadFile,
    SECURITY_IDENTIFICATION, SetFileInformationByHandle, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};

use crate::platform::windows::{
    LocalAllocGuard, RENAME_MAX_ATTEMPTS, current_user_sid, owner_sid, private_file_sddl, process_user_sid, rename_backoff,
    security_descriptor_from_sddl,
};
use crate::platform::write_private_file;

const PIPE_PREFIX: &str = r"\\.\pipe\loka-";
const PIPE_BUFFER: u32 = 64 * 1024;
const MARKER_LIMIT: u64 = 256;
const BUSY_LIMIT: Duration = Duration::from_secs(5);
const STOPPED: u32 = WAIT_OBJECT_0 + 1;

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

fn try_read_marker(path: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(MARKER_LIMIT).read_to_end(&mut bytes)?;
    String::from_utf8(bytes)
        .ok()
        .filter(|name| is_pipe_name(name))
        .ok_or_else(|| refused("the socket file does not name a Loka pipe"))
}

fn marker_wait(error: io::Error, attempt: usize) -> io::Result<Duration> {
    if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) && attempt + 1 < RENAME_MAX_ATTEMPTS {
        return Ok(rename_backoff(attempt));
    }
    Err(error)
}

async fn read_marker(path: &Path) -> io::Result<String> {
    let mut attempt = 0;
    loop {
        match try_read_marker(path) {
            Ok(name) => return Ok(name),
            Err(error) => tokio::time::sleep(marker_wait(error, attempt)?).await,
        }
        attempt += 1;
    }
}

fn read_marker_blocking(path: &Path) -> io::Result<String> {
    let mut attempt = 0;
    loop {
        match try_read_marker(path) {
            Ok(name) => return Ok(name),
            Err(error) => std::thread::sleep(marker_wait(error, attempt)?),
        }
        attempt += 1;
    }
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
    owner_sid(pipe, SE_KERNEL_OBJECT)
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

fn busy_wait(since: Instant, limit: Duration) -> io::Result<Duration> {
    if since.elapsed() >= limit {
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
        let peer = PeerCred { pid: client_pid(&server) };
        Ok((IpcStream { pipe: Pipe::Server(server), peer }, ()))
    }
}

impl Drop for IpcListener {
    fn drop(&mut self) {
        let _ = remove_marker(&self.marker, &self.name);
        if let Some(waiting) = self.waiting.get_mut() {
            let _ = waiting.disconnect();
        }
    }
}

#[derive(Debug)]
enum Pipe {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

#[derive(Debug, Clone, Copy)]
pub struct PeerCred {
    pid: Option<i32>,
}

impl PeerCred {
    pub fn pid(&self) -> Option<i32> {
        self.pid
    }
}

fn client_pid(server: &NamedPipeServer) -> Option<i32> {
    let mut pid = 0;
    let ok = unsafe { GetNamedPipeClientProcessId(server.as_raw_handle(), &mut pid) };
    if ok == 0 {
        return None;
    }
    i32::try_from(pid).ok().filter(|pid| *pid != 0)
}

pub fn is_same_user(stream: &IpcStream) -> io::Result<bool> {
    let us = current_user_sid()?;
    let peer = stream.peer.pid.and_then(|pid| process_user_sid(pid as u32).ok());
    Ok(peer.is_some_and(|peer| peer == us))
}

#[derive(Debug)]
pub struct IpcStream {
    pipe: Pipe,
    peer: PeerCred,
}

impl IpcStream {
    pub async fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        let name = read_marker(path.as_ref()).await?;
        let started = Instant::now();
        loop {
            let attempt = ClientOptions::new().security_qos_flags(SECURITY_IDENTIFICATION).open(&name);
            if let Some(client) = opened(attempt)? {
                return Ok(Self { pipe: Pipe::Client(client), peer: PeerCred { pid: None } });
            }
            tokio::time::sleep(busy_wait(started, BUSY_LIMIT)?).await;
        }
    }

    pub fn peer_cred(&self) -> io::Result<PeerCred> {
        Ok(self.peer)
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
        match &mut self.pipe {
            Pipe::Server(pipe) => Pin::new(pipe).poll_read(cx, buf),
            Pipe::Client(pipe) => Pin::new(pipe).poll_read(cx, buf),
        }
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

fn new_event() -> io::Result<OwnedHandle> {
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

fn open_blocking(name: &str) -> io::Result<OwnedHandle> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)
        .map(OwnedHandle::from)
}

fn create_blocking_instance(name: &str) -> io::Result<OwnedHandle> {
    let descriptor = pipe_descriptor()?;
    let attributes = pipe_attributes(&descriptor);
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let pipe = unsafe {
        CreateNamedPipeW(
            wide.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            PIPE_BUFFER,
            PIPE_BUFFER,
            0,
            &attributes,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(pipe) })
}

fn timeout_millis(timeout: Option<Duration>) -> io::Result<u32> {
    match timeout {
        None => Ok(INFINITE),
        Some(Duration::ZERO) => Err(io::Error::new(io::ErrorKind::InvalidInput, "cannot set a 0 duration timeout")),
        Some(limit) => Ok(limit.as_nanos().div_ceil(1_000_000).min(u128::from(INFINITE - 1)) as u32),
    }
}

#[derive(Debug)]
struct Shared {
    pipe: Mutex<Option<Arc<OwnedHandle>>>,
    stopped: OwnedHandle,
    read_timeout: AtomicU32,
    write_timeout: AtomicU32,
}

impl Shared {
    fn transfer(&self, timeout: &AtomicU32, start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> i32) -> io::Result<Option<usize>> {
        let Some(pipe) = self.pipe.lock().unwrap().clone() else {
            return Ok(None);
        };
        let done = new_event()?;
        let handle = pipe.as_raw_handle();
        let events = [done.as_raw_handle(), self.stopped.as_raw_handle()];
        let mut operation = OVERLAPPED { hEvent: done.as_raw_handle(), ..Default::default() };
        let operation: *mut OVERLAPPED = &mut operation;
        if start(handle, operation) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        let mut moved = 0;
        let (waited, finished) = unsafe {
            let waited = WaitForMultipleObjects(2, events.as_ptr(), 0, timeout.load(Ordering::Relaxed));
            if waited != WAIT_OBJECT_0 {
                CancelIoEx(handle, operation);
            }
            (waited, GetOverlappedResult(handle, operation, &mut moved, 1) != 0)
        };
        if finished {
            return Ok(Some(moved as usize));
        }
        let error = io::Error::last_os_error();
        match (error.raw_os_error().map(|code| code as u32), waited) {
            (Some(ERROR_OPERATION_ABORTED), WAIT_TIMEOUT) => Err(io::ErrorKind::TimedOut.into()),
            (Some(ERROR_OPERATION_ABORTED), STOPPED) => Ok(None),
            _ => Err(error),
        }
    }

    fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let read = self.transfer(&self.read_timeout, |pipe, operation| unsafe {
            ReadFile(pipe, buf.as_mut_ptr(), len, std::ptr::null_mut(), operation)
        });
        match read {
            Ok(read) => Ok(read.unwrap_or(0)),
            Err(error) if is_closed(&error) => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn write(&self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let written = self.transfer(&self.write_timeout, |pipe, operation| unsafe {
            WriteFile(pipe, buf.as_ptr(), len, std::ptr::null_mut(), operation)
        });
        write_result(written)?.ok_or_else(|| io::ErrorKind::BrokenPipe.into())
    }
}

#[derive(Debug)]
pub struct SyncIpcStream(Arc<Shared>);

pub fn connect_within(path: impl AsRef<Path>, limit: Duration) -> io::Result<SyncIpcStream> {
    let name = read_marker_blocking(path.as_ref())?;
    let started = Instant::now();
    loop {
        if let Some(pipe) = opened(open_blocking(&name))? {
            return SyncIpcStream::new(pipe);
        }
        std::thread::sleep(busy_wait(started, limit)?);
    }
}

impl SyncIpcStream {
    fn new(pipe: OwnedHandle) -> io::Result<Self> {
        Ok(Self(Arc::new(Shared {
            pipe: Mutex::new(Some(Arc::new(pipe))),
            stopped: new_event()?,
            read_timeout: AtomicU32::new(INFINITE),
            write_timeout: AtomicU32::new(INFINITE),
        })))
    }

    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        connect_within(path, BUSY_LIMIT)
    }

    pub fn pair() -> io::Result<(Self, Self)> {
        let name = new_pipe_name();
        let server = create_blocking_instance(&name)?;
        let client = open_blocking(&name)?;
        Ok((Self::new(server)?, Self::new(client)?))
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self(self.0.clone()))
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.read_timeout.store(timeout_millis(timeout)?, Ordering::Relaxed);
        Ok(())
    }

    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.write_timeout.store(timeout_millis(timeout)?, Ordering::Relaxed);
        Ok(())
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        if how != Shutdown::Both {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "a pipe cannot close only one direction"));
        }
        self.0.pipe.lock().unwrap().take();
        if unsafe { SetEvent(self.0.stopped.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Read for &SyncIpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Read for SyncIpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for &SyncIpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Write for SyncIpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
